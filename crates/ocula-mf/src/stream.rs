use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex};

use ocula_decoders_video::VideoPlaybackSession;
use windows::core::{implement, Error, IUnknown, Ref, GUID, HRESULT};
use windows::Win32::Foundation::{E_FAIL, S_OK};
use windows::Win32::Media::MediaFoundation::{
    IMFAsyncCallback, IMFAsyncResult, IMFMediaEvent, IMFMediaEventGenerator,
    IMFMediaEventGenerator_Impl, IMFMediaEventQueue, IMFMediaSource, IMFMediaStream,
    IMFMediaStream_Impl, IMFStreamDescriptor, MEEndOfPresentation, MEEndOfStream, MEError,
    MEMediaSample, MFSampleExtension_Token, MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS,
    MF_E_END_OF_STREAM, MF_E_INVALIDREQUEST, MF_E_SHUTDOWN,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;

use crate::media_type::create_nv12_sample;
use crate::{debug_log, decrement_active_objects, increment_active_objects, SendSyncCom};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SourceState {
    Stopped,
    Started,
    Paused,
    Shutdown,
}

pub(crate) struct SourceSharedState {
    pub(crate) session: Option<VideoPlaybackSession>,
    pub(crate) state: SourceState,
    pub(crate) stream_announced: bool,
    pub(crate) end_of_stream_sent: bool,
    pub(crate) stream_event_queue: Option<SendSyncCom<IMFMediaEventQueue>>,
}

#[implement(IMFMediaStream, IMFMediaEventGenerator)]
pub struct OculaMediaStream {
    shared: Arc<Mutex<SourceSharedState>>,
    event_queue: SendSyncCom<IMFMediaEventQueue>,
    stream_descriptor: SendSyncCom<IMFStreamDescriptor>,
    parent_source: Mutex<Option<SendSyncCom<IMFMediaSource>>>,
}

impl OculaMediaStream {
    pub(crate) fn new(
        shared: Arc<Mutex<SourceSharedState>>,
        event_queue: IMFMediaEventQueue,
        stream_descriptor: IMFStreamDescriptor,
    ) -> Self {
        increment_active_objects();
        Self {
            shared,
            event_queue: SendSyncCom(event_queue),
            stream_descriptor: SendSyncCom(stream_descriptor),
            parent_source: Mutex::new(None),
        }
    }

    pub(crate) fn set_parent_source(&self, source: IMFMediaSource) {
        if let Ok(mut guard) = self.parent_source.lock() {
            *guard = Some(SendSyncCom(source));
        }
    }

    pub(crate) fn clear_parent_source(&self) {
        if let Ok(mut guard) = self.parent_source.lock() {
            *guard = None;
        }
    }

    fn is_shutdown(&self) -> bool {
        self.shared
            .lock()
            .map(|g| g.state == SourceState::Shutdown)
            .unwrap_or(true)
    }
}

impl Drop for OculaMediaStream {
    fn drop(&mut self) {
        decrement_active_objects();
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IMFMediaEventGenerator_Impl for OculaMediaStream_Impl {
    fn GetEvent(
        &self,
        dwflags: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS,
    ) -> windows::core::Result<IMFMediaEvent> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if self.is_shutdown() {
                return Err(Error::from(MF_E_SHUTDOWN));
            }
            // SAFETY: `self.event_queue` is a valid MF event queue owned by this stream.
            unsafe { self.event_queue.0.GetEvent(dwflags.0) }
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaStream::GetEvent");
            Err(Error::from(E_FAIL))
        })
    }

    fn BeginGetEvent(
        &self,
        pcallback: Ref<IMFAsyncCallback>,
        punkstate: Ref<IUnknown>,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if self.is_shutdown() {
                return Err(Error::from(MF_E_SHUTDOWN));
            }
            // SAFETY: `self.event_queue` is valid; `Ref` pointers follow COM ABI guarantees.
            unsafe {
                self.event_queue
                    .0
                    .BeginGetEvent(pcallback.as_ref(), punkstate.as_ref())
            }
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaStream::BeginGetEvent");
            Err(Error::from(E_FAIL))
        })
    }

    fn EndGetEvent(&self, presult: Ref<IMFAsyncResult>) -> windows::core::Result<IMFMediaEvent> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if self.is_shutdown() {
                return Err(Error::from(MF_E_SHUTDOWN));
            }
            // SAFETY: `self.event_queue` is valid and `presult` is borrowed from COM caller.
            unsafe { self.event_queue.0.EndGetEvent(presult.as_ref()) }
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaStream::EndGetEvent");
            Err(Error::from(E_FAIL))
        })
    }

    fn QueueEvent(
        &self,
        met: u32,
        guidextendedtype: *const GUID,
        hrstatus: HRESULT,
        pvvalue: *const PROPVARIANT,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if self.is_shutdown() {
                return Err(Error::from(MF_E_SHUTDOWN));
            }
            let ext = if guidextendedtype.is_null() {
                &GUID::zeroed()
            } else {
                guidextendedtype
            };
            // SAFETY: `self.event_queue` is valid and `ext`/`pvvalue` match the MF `QueueEventParamVar` contract.
            unsafe {
                self.event_queue
                    .0
                    .QueueEventParamVar(met, ext, hrstatus, pvvalue)
            }
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaStream::QueueEvent");
            Err(Error::from(E_FAIL))
        })
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IMFMediaStream_Impl for OculaMediaStream_Impl {
    fn GetMediaSource(&self) -> windows::core::Result<IMFMediaSource> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if self.is_shutdown() {
                return Err(Error::from(MF_E_SHUTDOWN));
            }
            self.parent_source
                .lock()
                .map_err(|_| Error::from(E_FAIL))?
                .as_ref()
                .map(|s| s.0.clone())
                .ok_or_else(|| Error::from(MF_E_SHUTDOWN))
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaStream::GetMediaSource");
            Err(Error::from(E_FAIL))
        })
    }

    fn GetStreamDescriptor(&self) -> windows::core::Result<IMFStreamDescriptor> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if self.is_shutdown() {
                return Err(Error::from(MF_E_SHUTDOWN));
            }
            Ok(self.stream_descriptor.0.clone())
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaStream::GetStreamDescriptor");
            Err(Error::from(E_FAIL))
        })
    }

    fn RequestSample(&self, ptoken: Ref<IUnknown>) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let decode_result = {
                let mut guard = self.shared.lock().map_err(|_| Error::from(E_FAIL))?;
                match guard.state {
                    SourceState::Shutdown => return Err(Error::from(MF_E_SHUTDOWN)),
                    SourceState::Started => {}
                    SourceState::Stopped | SourceState::Paused => {
                        return Err(Error::from(MF_E_INVALIDREQUEST));
                    }
                }
                if guard.end_of_stream_sent {
                    return Err(Error::from(MF_E_END_OF_STREAM));
                }
                let session = guard
                    .session
                    .as_mut()
                    .ok_or_else(|| Error::from(MF_E_SHUTDOWN))?;
                let next = session.next_nv12_frame();
                if matches!(next, Ok(None)) {
                    guard.end_of_stream_sent = true;
                }
                next
            };

            match decode_result {
                Ok(Some(frame)) => {
                    let sample = create_nv12_sample(&frame)?;
                    if let Some(tok) = ptoken.as_ref() {
                        // SAFETY: `sample` is a valid newly created `IMFSample` and `tok` is live.
                        unsafe {
                            let _ = sample.SetUnknown(&MFSampleExtension_Token, tok);
                        }
                    }
                    // SAFETY: Queues the decoded sample onto this stream's MF event queue.
                    unsafe {
                        self.event_queue.0.QueueEventParamUnk(
                            MEMediaSample.0 as u32,
                            &GUID::zeroed(),
                            S_OK,
                            &sample,
                        )
                    }
                }
                Ok(None) => {
                    // SAFETY: Queues end-of-stream on this stream.
                    unsafe {
                        self.event_queue.0.QueueEventParamVar(
                            MEEndOfStream.0 as u32,
                            &GUID::zeroed(),
                            S_OK,
                            std::ptr::null(),
                        )?;
                    }
                    if let Ok(guard) = self.parent_source.lock() {
                        if let Some(source) = guard.as_ref() {
                            // SAFETY: Queues end-of-presentation on the owning media source.
                            unsafe {
                                let _ = source.0.QueueEvent(
                                    MEEndOfPresentation.0 as u32,
                                    &GUID::zeroed(),
                                    S_OK,
                                    std::ptr::null(),
                                );
                            }
                        }
                    }
                    Ok(())
                }
                Err(err) => {
                    debug_log(&format!("OculaMediaStream decode error: {err}"));
                    // SAFETY: Reports decode failure via `MEError` event on the stream queue.
                    unsafe {
                        let _ = self.event_queue.0.QueueEventParamVar(
                            MEError.0 as u32,
                            &GUID::zeroed(),
                            E_FAIL,
                            std::ptr::null(),
                        );
                    }
                    Err(Error::from(E_FAIL))
                }
            }
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaStream::RequestSample");
            Err(Error::from(E_FAIL))
        })
    }
}
