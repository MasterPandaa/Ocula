#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

pub mod bridge;
pub mod clsid;
pub mod decoder;
pub mod error;
pub mod frame;
pub mod stream;

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};

use ocula_core::ImageFormat;
use windows::core::{implement, Error, IUnknown, Interface, BOOL, GUID, HRESULT};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_POINTER, S_FALSE, S_OK,
};
use windows::Win32::Graphics::Imaging::IWICBitmapDecoder;
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};

pub use clsid::{
    container_guid_for_format, format_for_clsid, CLSID_OCULA_WIC_AI, CLSID_OCULA_WIC_AVIF,
    CLSID_OCULA_WIC_DECODER, CLSID_OCULA_WIC_EPS, CLSID_OCULA_WIC_HEIF, CLSID_OCULA_WIC_JXL,
    CLSID_OCULA_WIC_PSD, CLSID_OCULA_WIC_RAW, CLSID_OCULA_WIC_SVG, CLSID_OCULA_WIC_WEBP,
};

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
struct OculaWicClassFactory {
    expected_format: Option<ImageFormat>,
}

impl OculaWicClassFactory {
    fn new(expected_format: Option<ImageFormat>) -> Self {
        increment_active_objects();
        Self { expected_format }
    }
}

impl Drop for OculaWicClassFactory {
    fn drop(&mut self) {
        decrement_active_objects();
    }
}

impl IClassFactory_Impl for OculaWicClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: windows_core::Ref<IUnknown>,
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

            let decoder: IWICBitmapDecoder =
                decoder::OculaWicDecoder::new(self.expected_format).into();
            // SAFETY: `riid` and `ppvobject` were validated non-null above, and `query` adheres to COM refcounting.
            unsafe { decoder.query(riid, ppvobject) }.ok()
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaWicClassFactory::CreateInstance");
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
                debug_log("caught panic in OculaWicClassFactory::LockServer");
                Err(Error::from(E_FAIL))
            }
        }
    }
}

/// Standard COM DLL entry point returning an `IClassFactory` for supported Ocula WIC CLSIDs.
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
            let Some(expected_format) = format_for_clsid(*rclsid) else {
                return CLASS_E_CLASSNOTAVAILABLE;
            };
            let factory: IClassFactory = OculaWicClassFactory::new(expected_format).into();
            factory.query(riid, ppv)
        }
    }));

    outcome.unwrap_or_else(|_| {
        debug_log("caught panic in ocula-wic DllGetClassObject");
        E_FAIL
    })
}

/// Standard COM DLL entry point indicating whether `ocula_wic.dll` has zero active objects and locks.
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
