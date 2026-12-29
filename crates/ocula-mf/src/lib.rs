#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

pub mod clsid;
pub mod handler;
pub mod media_type;
pub mod source;
pub mod stream;
pub mod transform;
pub mod winrt;

use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::core::{implement, Error, IUnknown, Interface, BOOL, GUID, HRESULT};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, E_POINTER, S_FALSE, S_OK,
};
use windows::Win32::Media::MediaFoundation::{IMFByteStreamHandler, IMFTransform};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};

pub use clsid::{
    class_for_clsid, MfClassKind, CLSID_OCULA_MF_BYTESTREAM_HANDLER, CLSID_OCULA_MF_VIDEO_TRANSFORM,
};

static ACTIVE_OBJECTS: AtomicUsize = AtomicUsize::new(0);
static SERVER_LOCKS: AtomicUsize = AtomicUsize::new(0);

/// Wrapper asserting `Send + Sync` for free-threaded Media Foundation COM interfaces
/// (`IMFMediaEventQueue`, descriptors, `IMFAttributes`, `IMFMediaType`, etc.) stored in
/// `#[implement]` structs whose access is serialized by `Mutex` or thread-safe MF contracts.
#[derive(Clone)]
pub(crate) struct SendSyncCom<T>(pub(crate) T);

// SAFETY: Media Foundation objects wrapped here (`IMFMediaEventQueue`, `IMFAttributes`,
// `IMFMediaType`, descriptors, and Ocula's own free-threaded source/stream) are MTA-safe and
// guarded by `Mutex` where mutable state is shared.
unsafe impl<T> Send for SendSyncCom<T> {}
// SAFETY: See `Send` invariant above.
unsafe impl<T> Sync for SendSyncCom<T> {}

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
struct OculaMfClassFactory {
    kind: MfClassKind,
}

impl OculaMfClassFactory {
    fn new(kind: MfClassKind) -> Self {
        increment_active_objects();
        Self { kind }
    }
}

impl Drop for OculaMfClassFactory {
    fn drop(&mut self) {
        decrement_active_objects();
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IClassFactory_Impl for OculaMfClassFactory_Impl {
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

            match self.kind {
                MfClassKind::ByteStreamHandler => {
                    let obj: IMFByteStreamHandler = handler::OculaByteStreamHandler::new().into();
                    // SAFETY: `riid` and `ppvobject` were validated non-null above.
                    unsafe { obj.query(riid, ppvobject) }.ok()
                }
                MfClassKind::VideoTransform => {
                    let obj: IMFTransform = transform::OculaVideoTransform::new()?.into();
                    // SAFETY: `riid` and `ppvobject` were validated non-null above.
                    unsafe { obj.query(riid, ppvobject) }.ok()
                }
            }
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaMfClassFactory::CreateInstance");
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
                debug_log("caught panic in OculaMfClassFactory::LockServer");
                Err(Error::from(E_FAIL))
            }
        }
    }
}

/// Standard COM DLL entry point returning an `IClassFactory` for supported Ocula MF CLSIDs.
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
            let Some(kind) = class_for_clsid(*rclsid) else {
                return CLASS_E_CLASSNOTAVAILABLE;
            };
            let factory: IClassFactory = OculaMfClassFactory::new(kind).into();
            factory.query(riid, ppv)
        }
    }));

    outcome.unwrap_or_else(|_| {
        debug_log("caught panic in ocula-mf DllGetClassObject");
        E_FAIL
    })
}

/// Standard WinRT DLL entry point returning an `IActivationFactory` for `Ocula.VideoDecoder`.
///
/// # Safety
/// Caller must pass a borrowed WinRT `HSTRING` handle (or null) and a valid writable output pointer.
#[no_mangle]
pub unsafe extern "system" fn DllGetActivationFactory(
    activatable_class_id: *mut c_void,
    factory: *mut *mut c_void,
) -> HRESULT {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: Forwards the caller-owned borrowed `HSTRING` and output pointer to `winrt`.
        unsafe { winrt::get_activation_factory(activatable_class_id, factory) }
    }));

    outcome.unwrap_or_else(|_| {
        debug_log("caught panic in ocula-mf DllGetActivationFactory");
        E_FAIL
    })
}

/// Standard COM DLL entry point indicating whether `ocula_mf.dll` has zero active objects and locks.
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

#[cfg(test)]
pub(crate) static TEST_COM_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use ocula_core::VideoCodec;

    #[test]
    fn resolves_registered_mf_clsids() {
        assert_eq!(
            class_for_clsid(CLSID_OCULA_MF_BYTESTREAM_HANDLER),
            Some(MfClassKind::ByteStreamHandler)
        );
        assert_eq!(
            class_for_clsid(CLSID_OCULA_MF_VIDEO_TRANSFORM),
            Some(MfClassKind::VideoTransform)
        );
        assert_eq!(class_for_clsid(GUID::zeroed()), None);
    }

    #[test]
    fn maps_all_supported_video_subtypes() {
        for &sub in media_type::supported_input_subtypes() {
            assert!(
                media_type::codec_from_subtype(sub).is_some(),
                "unmapped subtype {sub:?}"
            );
        }
        assert_eq!(
            media_type::codec_from_subtype(media_type::subtype_for_codec(VideoCodec::Hevc)),
            Some(VideoCodec::Hevc)
        );
        assert_eq!(
            media_type::codec_from_subtype(media_type::subtype_for_codec(VideoCodec::Theora)),
            Some(VideoCodec::Theora)
        );
        assert_eq!(media_type::nv12_sample_size(64, 64), Some(64 * 64 * 3 / 2));
    }

    #[test]
    fn dll_can_unload_when_idle() {
        let _guard = TEST_COM_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // SAFETY: Safe to query unload readiness with no active objects created under `TEST_COM_LOCK`.
        let hr = unsafe { DllCanUnloadNow() };
        assert_eq!(hr, S_OK);
    }
}
