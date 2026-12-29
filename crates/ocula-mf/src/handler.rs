use std::io::SeekFrom;
use std::panic::{catch_unwind, AssertUnwindSafe};

use ocula_decoders_video::VideoStreamSource;
use windows::core::{implement, Error, IUnknown, OutRef, Ref, PCWSTR};
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, E_POINTER, S_OK};
use windows::Win32::Media::MediaFoundation::{
    IMFAsyncCallback, IMFAsyncResult, IMFByteStream, IMFByteStreamHandler,
    IMFByteStreamHandler_Impl, MFCreateAsyncResult, MFInvokeCallback,
    MF_E_UNSUPPORTED_BYTESTREAM_TYPE, MF_OBJECT_MEDIASOURCE, MF_OBJECT_TYPE,
    MF_RESOLUTION_MEDIASOURCE,
};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;

use crate::source::OculaMediaSource;
use crate::{debug_log, decrement_active_objects, increment_active_objects, SendSyncCom};

const MAX_RESOLUTION_BYTES: u64 = 65_536;

/// Streaming adapter exposing a Media Foundation `IMFByteStream` directly to FFmpeg's
/// 256 KiB `AVIOContext` without buffering the whole container into memory.
pub(crate) struct MfByteStreamSource(SendSyncCom<IMFByteStream>);

impl MfByteStreamSource {
    pub(crate) fn new(stream: IMFByteStream) -> Self {
        Self(SendSyncCom(stream))
    }
}

impl VideoStreamSource for MfByteStreamSource {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let to_read = buf.len().min(u32::MAX as usize);
        let slice = buf
            .get_mut(..to_read)
            .ok_or_else(|| std::io::Error::other("buffer slice error"))?;
        let mut bytes_read: u32 = 0;
        // SAFETY: `slice` is a valid writable byte slice and `bytes_read` is a valid stack output slot.
        unsafe { self.0 .0.Read(slice, &mut bytes_read) }
            .map_err(|err| std::io::Error::other(format!("IMFByteStream::Read failed: {err}")))?;
        Ok((bytes_read as usize).min(slice.len()))
    }

    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let target: u64 = match pos {
            SeekFrom::Start(offset) => offset,
            SeekFrom::Current(delta) => {
                // SAFETY: Queries current stream offset on valid `IMFByteStream`.
                let cur = unsafe { self.0 .0.GetCurrentPosition() }.map_err(|err| {
                    std::io::Error::other(format!(
                        "IMFByteStream::GetCurrentPosition failed: {err}"
                    ))
                })?;
                let next = i128::from(cur)
                    .checked_add(i128::from(delta))
                    .ok_or_else(|| {
                        std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek overflow")
                    })?;
                u64::try_from(next).map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, "negative seek target")
                })?
            }
            SeekFrom::End(delta) => {
                // SAFETY: Queries stream length on valid `IMFByteStream`.
                let len = unsafe { self.0 .0.GetLength() }.map_err(|err| {
                    std::io::Error::other(format!("IMFByteStream::GetLength failed: {err}"))
                })?;
                let next = i128::from(len)
                    .checked_add(i128::from(delta))
                    .ok_or_else(|| {
                        std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek overflow")
                    })?;
                u64::try_from(next).map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, "negative seek target")
                })?
            }
        };

        // SAFETY: Updates position on valid seekable `IMFByteStream`.
        unsafe { self.0 .0.SetCurrentPosition(target) }.map_err(|err| {
            std::io::Error::other(format!("IMFByteStream::SetCurrentPosition failed: {err}"))
        })?;
        Ok(target)
    }

    fn byte_len(&mut self) -> Option<u64> {
        // SAFETY: Queries stream length on valid `IMFByteStream`.
        unsafe { self.0 .0.GetLength() }.ok()
    }
}

#[implement(IMFByteStreamHandler)]
pub struct OculaByteStreamHandler;

impl OculaByteStreamHandler {
    pub fn new() -> Self {
        increment_active_objects();
        Self
    }
}

impl Default for OculaByteStreamHandler {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for OculaByteStreamHandler {
    fn drop(&mut self) {
        decrement_active_objects();
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IMFByteStreamHandler_Impl for OculaByteStreamHandler_Impl {
    fn BeginCreateObject(
        &self,
        pbytestream: Ref<IMFByteStream>,
        _pwszurl: &PCWSTR,
        dwflags: u32,
        _pprops: Ref<IPropertyStore>,
        ppiunknowncancelcookie: OutRef<IUnknown>,
        pcallback: Ref<IMFAsyncCallback>,
        punkstate: Ref<IUnknown>,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if !ppiunknowncancelcookie.is_null() {
                let _ = ppiunknowncancelcookie.write(None);
            }
            let stream = pbytestream.as_ref().ok_or_else(|| Error::from(E_POINTER))?;
            let callback = pcallback.as_ref().ok_or_else(|| Error::from(E_POINTER))?;

            if dwflags != 0 && (dwflags & MF_RESOLUTION_MEDIASOURCE.0 as u32) == 0 {
                return Err(Error::from(MF_E_UNSUPPORTED_BYTESTREAM_TYPE));
            }

            // SAFETY: Best-effort rewind before opening FFmpeg streaming AVIOContext.
            unsafe {
                let _ = stream.SetCurrentPosition(0);
            }
            let source = OculaMediaSource::from_byte_stream(stream.clone())?;

            // SAFETY: Wraps the created media source inside an MF async result and dispatches the callback.
            unsafe {
                let result = MFCreateAsyncResult(&source, callback, punkstate.as_ref())?;
                result.SetStatus(S_OK)?;
                if MFInvokeCallback(&result).is_err() {
                    callback.Invoke(&result)?;
                }
            }
            Ok(())
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaByteStreamHandler::BeginCreateObject");
            Err(Error::from(E_FAIL))
        })
    }

    fn EndCreateObject(
        &self,
        presult: Ref<IMFAsyncResult>,
        pobjecttype: *mut MF_OBJECT_TYPE,
        ppobject: OutRef<IUnknown>,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if pobjecttype.is_null() || ppobject.is_null() {
                return Err(Error::from(E_POINTER));
            }
            let result = presult.as_ref().ok_or_else(|| Error::from(E_POINTER))?;
            // SAFETY: Validates async result status and extracts the created `IMFMediaSource`.
            unsafe {
                result.GetStatus()?;
                let obj = result.GetObject()?;
                *pobjecttype = MF_OBJECT_MEDIASOURCE;
                ppobject.write(Some(obj))
            }
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaByteStreamHandler::EndCreateObject");
            Err(Error::from(E_FAIL))
        })
    }

    fn CancelObjectCreation(
        &self,
        _piunknowncancelcookie: Ref<IUnknown>,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| Err(Error::from(E_NOTIMPL))));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaByteStreamHandler::CancelObjectCreation");
            Err(Error::from(E_FAIL))
        })
    }

    fn GetMaxNumberOfBytesRequiredForResolution(&self) -> windows::core::Result<u64> {
        let outcome = catch_unwind(AssertUnwindSafe(|| Ok(MAX_RESOLUTION_BYTES)));
        outcome.unwrap_or_else(|_| {
            debug_log(
                "caught panic in OculaByteStreamHandler::GetMaxNumberOfBytesRequiredForResolution",
            );
            Err(Error::from(E_FAIL))
        })
    }
}
