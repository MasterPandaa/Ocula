use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::panic::{catch_unwind, AssertUnwindSafe};

use windows::core::{implement, Error, IInspectable, Interface, Ref, HRESULT, HSTRING};
use windows::Foundation::Collections::IPropertySet;
use windows::Media::{IMediaExtension, IMediaExtension_Impl};
use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, E_FAIL, E_NOTIMPL, E_POINTER};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaEvent, IMFMediaType, IMFSample, IMFTransform, IMFTransform_Impl,
    MFT_INPUT_STREAM_INFO, MFT_MESSAGE_TYPE, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_INFO,
};
use windows::Win32::System::WinRT::{
    IActivationFactory, IActivationFactory_Impl, WindowsGetStringRawBuffer,
};

use crate::transform::OculaVideoTransform;
use crate::{debug_log, decrement_active_objects, increment_active_objects, SendSyncCom};

/// WinRT activatable class ID registered under `windows.mediaCodec` in `AppxManifest.xml`.
pub const ACTIVATABLE_CLASS_ID: &str = "Ocula.VideoDecoder";

/// WinRT media extension wrapper exposing Ocula's `IMFTransform` video decoder alongside
/// `Windows.Media.IMediaExtension` for Media Foundation / AppContainer codec discovery.
#[implement(IMediaExtension, IMFTransform)]
pub struct OculaVideoDecoderExtension {
    inner: SendSyncCom<IMFTransform>,
}

impl OculaVideoDecoderExtension {
    pub fn new() -> windows::core::Result<Self> {
        let inner: IMFTransform = OculaVideoTransform::new()?.into();
        Ok(Self {
            inner: SendSyncCom(inner),
        })
    }
}

impl IMediaExtension_Impl for OculaVideoDecoderExtension_Impl {
    fn SetProperties(&self, _configuration: Ref<IPropertySet>) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| Ok(())));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaVideoDecoderExtension::SetProperties");
            Err(Error::from(E_FAIL))
        })
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IMFTransform_Impl for OculaVideoDecoderExtension_Impl {
    fn GetStreamLimits(
        &self,
        pdwinputminimum: *mut u32,
        pdwinputmaximum: *mut u32,
        pdwoutputminimum: *mut u32,
        pdwoutputmaximum: *mut u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards validated COM pointers directly to `OculaVideoTransform`.
            unsafe {
                self.inner.0.GetStreamLimits(
                    pdwinputminimum,
                    pdwinputmaximum,
                    pdwoutputminimum,
                    pdwoutputmaximum,
                )
            }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetStreamCount(
        &self,
        pcinputstreams: *mut u32,
        pcoutputstreams: *mut u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards COM pointers directly to `OculaVideoTransform`.
            unsafe { self.inner.0.GetStreamCount(pcinputstreams, pcoutputstreams) }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetStreamIDs(
        &self,
        _dwinputidarraysize: u32,
        _pdwinputids: *mut u32,
        _dwoutputidarraysize: u32,
        _pdwoutputids: *mut u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| Err(Error::from(E_NOTIMPL))));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetInputStreamInfo(
        &self,
        dwinputstreamid: u32,
        pstreaminfo: *mut MFT_INPUT_STREAM_INFO,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards COM parameters directly to `OculaVideoTransform`.
            unsafe {
                self.inner
                    .0
                    .GetInputStreamInfo(dwinputstreamid, pstreaminfo)
            }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetOutputStreamInfo(
        &self,
        dwoutputstreamid: u32,
    ) -> windows::core::Result<MFT_OUTPUT_STREAM_INFO> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards call directly to `OculaVideoTransform`.
            unsafe { self.inner.0.GetOutputStreamInfo(dwoutputstreamid) }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetAttributes(&self) -> windows::core::Result<IMFAttributes> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards call directly to `OculaVideoTransform`.
            unsafe { self.inner.0.GetAttributes() }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetInputStreamAttributes(
        &self,
        dwinputstreamid: u32,
    ) -> windows::core::Result<IMFAttributes> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards call directly to `OculaVideoTransform`.
            unsafe { self.inner.0.GetInputStreamAttributes(dwinputstreamid) }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetOutputStreamAttributes(
        &self,
        dwoutputstreamid: u32,
    ) -> windows::core::Result<IMFAttributes> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards call directly to `OculaVideoTransform`.
            unsafe { self.inner.0.GetOutputStreamAttributes(dwoutputstreamid) }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn DeleteInputStream(&self, dwstreamid: u32) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards call directly to `OculaVideoTransform`.
            unsafe { self.inner.0.DeleteInputStream(dwstreamid) }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn AddInputStreams(
        &self,
        cstreams: u32,
        adwstreamids: *const u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards call directly to `OculaVideoTransform`.
            unsafe { self.inner.0.AddInputStreams(cstreams, adwstreamids) }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetInputAvailableType(
        &self,
        dwinputstreamid: u32,
        dwtypeindex: u32,
    ) -> windows::core::Result<IMFMediaType> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards call directly to `OculaVideoTransform`.
            unsafe {
                self.inner
                    .0
                    .GetInputAvailableType(dwinputstreamid, dwtypeindex)
            }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetOutputAvailableType(
        &self,
        dwoutputstreamid: u32,
        dwtypeindex: u32,
    ) -> windows::core::Result<IMFMediaType> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards call directly to `OculaVideoTransform`.
            unsafe {
                self.inner
                    .0
                    .GetOutputAvailableType(dwoutputstreamid, dwtypeindex)
            }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn SetInputType(
        &self,
        dwinputstreamid: u32,
        ptype: Ref<IMFMediaType>,
        dwflags: u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards borrowed `IMFMediaType` reference directly to `OculaVideoTransform`.
            unsafe {
                self.inner
                    .0
                    .SetInputType(dwinputstreamid, ptype.as_ref(), dwflags)
            }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn SetOutputType(
        &self,
        dwoutputstreamid: u32,
        ptype: Ref<IMFMediaType>,
        dwflags: u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards borrowed `IMFMediaType` reference directly to `OculaVideoTransform`.
            unsafe {
                self.inner
                    .0
                    .SetOutputType(dwoutputstreamid, ptype.as_ref(), dwflags)
            }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetInputCurrentType(&self, dwinputstreamid: u32) -> windows::core::Result<IMFMediaType> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards call directly to `OculaVideoTransform`.
            unsafe { self.inner.0.GetInputCurrentType(dwinputstreamid) }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetOutputCurrentType(&self, dwoutputstreamid: u32) -> windows::core::Result<IMFMediaType> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards call directly to `OculaVideoTransform`.
            unsafe { self.inner.0.GetOutputCurrentType(dwoutputstreamid) }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetInputStatus(&self, dwinputstreamid: u32) -> windows::core::Result<u32> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards call directly to `OculaVideoTransform`.
            unsafe { self.inner.0.GetInputStatus(dwinputstreamid) }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetOutputStatus(&self) -> windows::core::Result<u32> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards call directly to `OculaVideoTransform`.
            unsafe { self.inner.0.GetOutputStatus() }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn SetOutputBounds(&self, hnslowerbound: i64, hnsupperbound: i64) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards call directly to `OculaVideoTransform`.
            unsafe { self.inner.0.SetOutputBounds(hnslowerbound, hnsupperbound) }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn ProcessEvent(
        &self,
        dwinputstreamid: u32,
        pevent: Ref<IMFMediaEvent>,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards borrowed `IMFMediaEvent` reference directly to `OculaVideoTransform`.
            unsafe { self.inner.0.ProcessEvent(dwinputstreamid, pevent.as_ref()) }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn ProcessMessage(
        &self,
        emessage: MFT_MESSAGE_TYPE,
        ulparam: usize,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards call directly to `OculaVideoTransform`.
            unsafe { self.inner.0.ProcessMessage(emessage, ulparam) }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn ProcessInput(
        &self,
        dwinputstreamid: u32,
        psample: Ref<IMFSample>,
        dwflags: u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: Forwards borrowed `IMFSample` reference directly to `OculaVideoTransform`.
            unsafe {
                self.inner
                    .0
                    .ProcessInput(dwinputstreamid, psample.as_ref(), dwflags)
            }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn ProcessOutput(
        &self,
        dwflags: u32,
        coutputbuffercount: u32,
        poutputsamples: *mut MFT_OUTPUT_DATA_BUFFER,
        pdwstatus: *mut u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if poutputsamples.is_null() {
                return Err(Error::from(E_POINTER));
            }
            // SAFETY: Caller supplies a mutable array of `coutputbuffercount` descriptors and output status slot.
            let slice = unsafe {
                std::slice::from_raw_parts_mut(poutputsamples, coutputbuffercount as usize)
            };
            // SAFETY: Forwards output descriptor slice and status pointer directly to `OculaVideoTransform`.
            unsafe { self.inner.0.ProcessOutput(dwflags, slice, pdwstatus) }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }
}

/// WinRT `IActivationFactory` creating `OculaVideoDecoderExtension` instances.
#[implement(IActivationFactory)]
pub struct OculaVideoDecoderFactory;

impl OculaVideoDecoderFactory {
    pub fn new() -> Self {
        increment_active_objects();
        Self
    }
}

impl Default for OculaVideoDecoderFactory {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for OculaVideoDecoderFactory {
    fn drop(&mut self) {
        decrement_active_objects();
    }
}

impl IActivationFactory_Impl for OculaVideoDecoderFactory_Impl {
    fn ActivateInstance(&self) -> windows::core::Result<IInspectable> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let ext: IMediaExtension = OculaVideoDecoderExtension::new()?.into();
            ext.cast::<IInspectable>()
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaVideoDecoderFactory::ActivateInstance");
            Err(Error::from(E_FAIL))
        })
    }
}

/// Resolves a borrowed WinRT `HSTRING` class ID into an `IActivationFactory` pointer.
///
/// # Safety
/// `activatable_class_id` must be null or a valid borrowed WinRT `HSTRING` handle.
/// `factory_out` must be a valid writable pointer.
pub unsafe fn get_activation_factory(
    activatable_class_id: *mut c_void,
    factory_out: *mut *mut c_void,
) -> HRESULT {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if factory_out.is_null() {
            return E_POINTER;
        }
        // SAFETY: `factory_out` was validated non-null above.
        unsafe {
            *factory_out = std::ptr::null_mut();
        }
        if activatable_class_id.is_null() {
            return CLASS_E_CLASSNOTAVAILABLE;
        }

        // SAFETY: `DllGetActivationFactory` borrows the caller's `HSTRING`; `ManuallyDrop`
        // ensures we never free or decrement the caller-owned string handle.
        let borrowed: ManuallyDrop<HSTRING> =
            unsafe { ManuallyDrop::new(std::mem::transmute_copy(&activatable_class_id)) };
        let mut wide_len: u32 = 0;
        // SAFETY: Reads raw UTF-16 buffer pointer and length from the borrowed valid `HSTRING`.
        let raw_ptr = unsafe { WindowsGetStringRawBuffer(&borrowed, Some(&mut wide_len)) };
        let wide_slice = if raw_ptr.is_null() || wide_len == 0 {
            &[]
        } else {
            // SAFETY: `WindowsGetStringRawBuffer` guarantees `raw_ptr` is valid for `wide_len` `u16` units.
            unsafe { std::slice::from_raw_parts(raw_ptr.0, wide_len as usize) }
        };
        let matches = wide_slice
            .iter()
            .copied()
            .eq(ACTIVATABLE_CLASS_ID.encode_utf16());

        if !matches {
            return CLASS_E_CLASSNOTAVAILABLE;
        }

        let factory: IActivationFactory = OculaVideoDecoderFactory::new().into();
        // SAFETY: `factory_out` was validated non-null above and `query` adheres to COM refcounting.
        unsafe { factory.query(&IActivationFactory::IID, factory_out) }
    }));

    outcome.unwrap_or_else(|_| {
        debug_log("caught panic in ocula-mf get_activation_factory");
        E_FAIL
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::S_OK;
    use windows::Win32::Media::MediaFoundation::MF_SA_D3D11_AWARE;

    #[test]
    fn winrt_activation_factory_creates_extension_and_releases_cleanly() {
        let _guard = crate::TEST_COM_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let unknown = HSTRING::from("Ocula.Unknown");
        let mut out_ptr: *mut c_void = std::ptr::null_mut();
        // SAFETY: `unknown` is a valid HSTRING handle borrowed for the duration of the call.
        let hr_unknown = unsafe {
            let raw: *mut c_void = std::mem::transmute_copy(&unknown);
            get_activation_factory(raw, &mut out_ptr)
        };
        assert_eq!(hr_unknown, CLASS_E_CLASSNOTAVAILABLE);
        assert!(out_ptr.is_null());

        let class_id = HSTRING::from(ACTIVATABLE_CLASS_ID);
        // SAFETY: `class_id` is a valid HSTRING handle borrowed for the duration of the call.
        let hr = unsafe {
            let raw: *mut c_void = std::mem::transmute_copy(&class_id);
            get_activation_factory(raw, &mut out_ptr)
        };
        assert_eq!(hr, S_OK);
        assert!(!out_ptr.is_null());

        // SAFETY: `out_ptr` holds an AddRef'd `IActivationFactory` returned above.
        let factory = unsafe { IActivationFactory::from_raw(out_ptr) };
        // SAFETY: Activates an instance of `Ocula.VideoDecoder`.
        let instance = unsafe { factory.ActivateInstance() }.expect("ActivateInstance failed");
        let _media_ext: IMediaExtension = instance.cast().expect("missing IMediaExtension");
        let mft: IMFTransform = instance.cast().expect("missing IMFTransform");
        // SAFETY: Queries attributes and stream counts on the activated MFT.
        unsafe {
            let attrs = mft.GetAttributes().expect("GetAttributes failed");
            assert_eq!(attrs.GetUINT32(&MF_SA_D3D11_AWARE).expect("D3D11 aware"), 1);
            let mut in_count = 0u32;
            let mut out_count = 0u32;
            mft.GetStreamCount(&mut in_count, &mut out_count)
                .expect("GetStreamCount failed");
            assert_eq!((in_count, out_count), (1, 1));
        }

        drop(mft);
        drop(_media_ext);
        drop(instance);
        drop(factory);
        // SAFETY: Safe to query unload readiness after dropping all WinRT/COM objects.
        assert_eq!(unsafe { crate::DllCanUnloadNow() }, S_OK);
    }
}
