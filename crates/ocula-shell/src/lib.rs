#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

pub mod bitmap;
pub mod clsid;
mod image_bridge;
pub mod properties;
pub mod stream;
pub mod thumbnail;

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::core::{implement, Error, IUnknown, Interface, BOOL, GUID, HRESULT};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_OUTOFMEMORY, E_POINTER, S_FALSE,
    S_OK,
};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::UI::Shell::IThumbnailProvider;
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;

pub use clsid::{CLSID_OCULA_PROPERTY_STORE, CLSID_OCULA_THUMBNAIL_PROVIDER};

const HR_ERROR_TIMEOUT: HRESULT = HRESULT(0x8007_05B4u32 as i32);

/// Wrapper asserting `Send + Sync` for COM interfaces (e.g., `IStream`) held behind a `Mutex`
/// inside `#[implement]` shell handlers between `Initialize` and `GetThumbnail`.
#[derive(Clone)]
pub(crate) struct SendSyncCom<T>(pub(crate) T);

// SAFETY: Access to wrapped COM pointers is serialized by `Mutex` in `OculaThumbnailProvider`.
unsafe impl<T> Send for SendSyncCom<T> {}
// SAFETY: See `Send` invariant above.
unsafe impl<T> Sync for SendSyncCom<T> {}

pub(crate) fn ocula_err_to_shell_hr(err: &ocula_core::OculaError) -> Error {
    match err {
        ocula_core::OculaError::Timeout { .. } => Error::from(HR_ERROR_TIMEOUT),
        ocula_core::OculaError::MemoryLimitExceeded { .. }
        | ocula_core::OculaError::AllocationFailed { .. } => Error::from(E_OUTOFMEMORY),
        _ => Error::from(E_FAIL),
    }
}

static ACTIVE_OBJECTS: AtomicUsize = AtomicUsize::new(0);
static SERVER_LOCKS: AtomicUsize = AtomicUsize::new(0);

pub(crate) fn increment_active_objects() {
    ACTIVE_OBJECTS.fetch_add(1, Ordering::AcqRel);
}

pub(crate) fn decrement_active_objects() {
    ACTIVE_OBJECTS.fetch_sub(1, Ordering::AcqRel);
}

pub(crate) fn debug_log(message: &str) {
    #[cfg(feature = "debug-log")]
    {
        let mut wide: Vec<u16> = message.encode_utf16().collect();
        wide.push(b'\n' as u16);
        wide.push(0);
        // SAFETY: `wide` is a valid NUL-terminated UTF-16 buffer for the duration of this call.
        unsafe {
            windows::Win32::System::Diagnostics::Debug::OutputDebugStringW(windows::core::PCWSTR(
                wide.as_ptr(),
            ));
        }
    }
    let _ = message;
}

#[implement(IClassFactory)]
struct OculaClassFactory {
    clsid: GUID,
}

impl OculaClassFactory {
    fn new(clsid: GUID) -> Self {
        increment_active_objects();
        Self { clsid }
    }
}

impl Drop for OculaClassFactory {
    fn drop(&mut self) {
        decrement_active_objects();
    }
}

impl IClassFactory_Impl for OculaClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: windows::core::Ref<IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut c_void,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if ppvobject.is_null() || riid.is_null() {
                return Err(Error::from(E_POINTER));
            }
            // SAFETY: `ppvobject` was validated non-null above.
            unsafe {
                *ppvobject = std::ptr::null_mut();
            }
            if punkouter.as_ref().is_some() {
                return Err(Error::from(CLASS_E_NOAGGREGATION));
            }

            // SAFETY: `riid` and `ppvobject` were validated non-null above, and `query` adheres to COM refcounting.
            let hr = unsafe {
                if self.clsid == CLSID_OCULA_THUMBNAIL_PROVIDER {
                    let obj: IThumbnailProvider =
                        thumbnail::OculaThumbnailProvider::default().into();
                    obj.query(riid, ppvobject)
                } else if self.clsid == CLSID_OCULA_PROPERTY_STORE {
                    let obj: IPropertyStore = properties::OculaPropertyStore::default().into();
                    obj.query(riid, ppvobject)
                } else {
                    CLASS_E_CLASSNOTAVAILABLE
                }
            };
            hr.ok()
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaClassFactory::CreateInstance");
                Err(Error::from(E_FAIL))
            }
        }
    }

    fn LockServer(&self, flock: BOOL) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if flock.as_bool() {
                SERVER_LOCKS.fetch_add(1, Ordering::AcqRel);
            } else {
                let mut current = SERVER_LOCKS.load(Ordering::Acquire);
                while current > 0 {
                    match SERVER_LOCKS.compare_exchange_weak(
                        current,
                        current - 1,
                        Ordering::AcqRel,
                        Ordering::Acquire,
                    ) {
                        Ok(_) => break,
                        Err(next) => current = next,
                    }
                }
            }
            Ok(())
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaClassFactory::LockServer");
                Err(Error::from(E_FAIL))
            }
        }
    }
}

/// Standard COM DLL entry point returning an `IClassFactory` for supported Ocula CLSIDs.
///
/// # Safety
/// Caller must pass valid pointers matching the Windows `DllGetClassObject` contract.
#[no_mangle]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if rclsid.is_null() || riid.is_null() || ppv.is_null() {
            return E_POINTER;
        }
        // SAFETY: `ppv`, `rclsid`, and `riid` were validated non-null above.
        unsafe {
            *ppv = std::ptr::null_mut();
            let clsid = *rclsid;
            if clsid != CLSID_OCULA_THUMBNAIL_PROVIDER && clsid != CLSID_OCULA_PROPERTY_STORE {
                return CLASS_E_CLASSNOTAVAILABLE;
            }
            let factory: IClassFactory = OculaClassFactory::new(clsid).into();
            factory.query(riid, ppv)
        }
    }));

    outcome.unwrap_or_else(|_| {
        debug_log("caught panic in DllGetClassObject");
        E_FAIL
    })
}

/// Standard COM DLL entry point indicating whether the DLL has zero active objects and locks.
///
/// # Safety
/// Safe to call with no preconditions from any COM host thread.
#[no_mangle]
pub unsafe extern "system" fn DllCanUnloadNow() -> HRESULT {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let active = ACTIVE_OBJECTS.load(Ordering::Acquire);
        let locks = SERVER_LOCKS.load(Ordering::Acquire);
        let workers = ocula_core::active_decode_workers();
        if active == 0 && locks == 0 && workers == 0 {
            S_OK
        } else {
            S_FALSE
        }
    }));

    outcome.unwrap_or(S_FALSE)
}
