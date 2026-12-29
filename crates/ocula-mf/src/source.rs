use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::{Arc, Mutex};

use ocula_core::{OculaError, DEFAULT_VIDEO_OPEN_TIMEOUT};
use ocula_decoders_video::VideoPlaybackSession;
use windows::core::{implement, Error, IUnknown, Ref, GUID, HRESULT};
use windows::Win32::Foundation::{E_FAIL, E_INVALIDARG, S_OK};
use windows::Win32::Media::MediaFoundation::{
    IMFAsyncCallback, IMFAsyncResult, IMFByteStream, IMFMediaEvent, IMFMediaEventGenerator,
    IMFMediaEventGenerator_Impl, IMFMediaEventQueue, IMFMediaSource, IMFMediaSource_Impl,
    IMFMediaStream, IMFPresentationDescriptor, MENewStream, MESourcePaused, MESourceSeeked,
    MESourceStarted, MESourceStopped, MEStreamPaused, MEStreamSeeked, MEStreamStarted,
    MEStreamStopped, MFCreateEventQueue, MFCreatePresentationDescriptor, MFCreateStreamDescriptor,
    MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS, MFMEDIASOURCE_CAN_PAUSE, MFMEDIASOURCE_CAN_SEEK,
    MF_E_INVALID_STATE_TRANSITION, MF_E_SHUTDOWN, MF_E_UNSUPPORTED_BYTESTREAM_TYPE,
    MF_E_UNSUPPORTED_TIME_FORMAT, MF_PD_DURATION,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Variant::{VT_EMPTY, VT_I8};

use crate::handler::MfByteStreamSource;
use crate::media_type::build_nv12_media_type;
use crate::stream::{OculaMediaStream, SourceSharedState, SourceState};
use crate::{debug_log, decrement_active_objects, increment_active_objects, SendSyncCom};

const HR_ERROR_TIMEOUT: HRESULT = HRESULT(0x8007_05B4u32 as i32);

fn map_video_open_err(err: OculaError) -> Error {
    debug_log(&format!("OculaMediaSource open failed: {err}"));
    match err {
        OculaError::Timeout { .. } => Error::from(HR_ERROR_TIMEOUT),
        _ => Error::from(MF_E_UNSUPPORTED_BYTESTREAM_TYPE),
    }
}

enum StartPosition {
    Current,
    Seek100ns(i64),
}

fn parse_start_position(
    pguidtimeformat: *const GUID,
    pvarstartposition: *const PROPVARIANT,
) -> windows::core::Result<StartPosition> {
    if !pguidtimeformat.is_null() {
        // SAFETY: Caller passed a non-null `pguidtimeformat` pointer.
        let fmt = unsafe { *pguidtimeformat };
        if fmt != GUID::zeroed() {
            return Err(Error::from(MF_E_UNSUPPORTED_TIME_FORMAT));
        }
    }

    if pvarstartposition.is_null() {
        return Ok(StartPosition::Current);
    }

    // SAFETY: Caller passed a non-null `pvarstartposition`; reading `vt` and `hVal` matches the active union tag.
    let (vt, hval) = unsafe {
        let inner = &(*pvarstartposition).Anonymous.Anonymous;
        (inner.vt, inner.Anonymous.hVal)
    };

    if vt == VT_EMPTY {
        Ok(StartPosition::Current)
    } else if vt == VT_I8 {
        Ok(StartPosition::Seek100ns(hval.max(0)))
    } else {
        Err(Error::from(E_INVALIDARG))
    }
}

fn make_i64_propvariant(val: i64) -> PROPVARIANT {
    let mut pv = PROPVARIANT::default();
    // SAFETY: Initializing a freshly zeroed `PROPVARIANT` as `VT_I8` with `hVal`.
    unsafe {
        let inner = &mut (*pv.Anonymous.Anonymous);
        inner.vt = VT_I8;
        inner.Anonymous.hVal = val;
    }
    pv
}

#[implement(IMFMediaSource, IMFMediaEventGenerator)]
pub struct OculaMediaSource {
    shared: Arc<Mutex<SourceSharedState>>,
    event_queue: SendSyncCom<IMFMediaEventQueue>,
    presentation_descriptor: SendSyncCom<IMFPresentationDescriptor>,
    stream: Mutex<Option<SendSyncCom<IMFMediaStream>>>,
}

impl OculaMediaSource {
    /// Creates an `IMFMediaSource` streaming directly from `IMFByteStream` via FFmpeg's
    /// 256 KiB `AVIOContext` without buffering the whole container in RAM.
    pub fn from_byte_stream(stream: IMFByteStream) -> windows::core::Result<IMFMediaSource> {
        let session = VideoPlaybackSession::open_stream(
            Box::new(MfByteStreamSource::new(stream)),
            true,
            DEFAULT_VIDEO_OPEN_TIMEOUT,
        )
        .map_err(map_video_open_err)?;
        Self::from_session(session)
    }

    /// Creates an `IMFMediaSource` backed by FFmpeg LGPL (D3D11VA with automatic software fallback).
    pub fn from_bytes(data: &[u8]) -> windows::core::Result<IMFMediaSource> {
        let session = VideoPlaybackSession::open(data, true).map_err(map_video_open_err)?;
        Self::from_session(session)
    }

    fn from_session(session: VideoPlaybackSession) -> windows::core::Result<IMFMediaSource> {
        let meta = session.metadata().clone();
        let media_type = build_nv12_media_type(
            meta.width,
            meta.height,
            meta.frame_rate_num,
            meta.frame_rate_den,
        )?;

        // SAFETY: Standard Media Foundation descriptor and event queue creation calls.
        let (stream_desc, pres_desc, source_eq, stream_eq) = unsafe {
            let sd = MFCreateStreamDescriptor(0, &[Some(media_type.clone())])?;
            let handler = sd.GetMediaTypeHandler()?;
            handler.SetCurrentMediaType(&media_type)?;

            let pd = MFCreatePresentationDescriptor(Some(&[Some(sd.clone())]))?;
            pd.SelectStream(0)?;
            if let Some(dur_100ns) = meta.duration_100ns() {
                pd.SetUINT64(&MF_PD_DURATION, dur_100ns)?;
            }

            let src_eq = MFCreateEventQueue()?;
            let stm_eq = MFCreateEventQueue()?;
            (sd, pd, src_eq, stm_eq)
        };

        let shared = Arc::new(Mutex::new(SourceSharedState {
            session: Some(session),
            state: SourceState::Stopped,
            stream_announced: false,
            end_of_stream_sent: false,
            stream_event_queue: Some(SendSyncCom(stream_eq.clone())),
        }));

        increment_active_objects();
        let stream_impl = OculaMediaStream::new(shared.clone(), stream_eq, stream_desc);
        let stream_com: windows_core::ComObject<OculaMediaStream> = stream_impl.into();
        let stream_iface: IMFMediaStream = stream_com.to_interface();

        let source_obj = Self {
            shared,
            event_queue: SendSyncCom(source_eq),
            presentation_descriptor: SendSyncCom(pres_desc),
            stream: Mutex::new(Some(SendSyncCom(stream_iface))),
        };
        let source_iface: IMFMediaSource = source_obj.into();
        stream_com.set_parent_source(source_iface.clone());

        debug_log(&format!(
            "OculaMediaSource opened {} ({}x{}, hw={})",
            meta.codec.name(),
            meta.width,
            meta.height,
            meta.duration_us.unwrap_or(0)
        ));
        Ok(source_iface)
    }

    fn is_shutdown(&self) -> bool {
        self.shared
            .lock()
            .map(|g| g.state == SourceState::Shutdown)
            .unwrap_or(true)
    }
}

impl Drop for OculaMediaSource {
    fn drop(&mut self) {
        decrement_active_objects();
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IMFMediaEventGenerator_Impl for OculaMediaSource_Impl {
    fn GetEvent(
        &self,
        dwflags: MEDIA_EVENT_GENERATOR_GET_EVENT_FLAGS,
    ) -> windows::core::Result<IMFMediaEvent> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if self.is_shutdown() {
                return Err(Error::from(MF_E_SHUTDOWN));
            }
            // SAFETY: `self.event_queue` is valid while source is active.
            unsafe { self.event_queue.0.GetEvent(dwflags.0) }
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaSource::GetEvent");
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
            // SAFETY: `self.event_queue` is valid while source is active.
            unsafe {
                self.event_queue
                    .0
                    .BeginGetEvent(pcallback.as_ref(), punkstate.as_ref())
            }
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaSource::BeginGetEvent");
            Err(Error::from(E_FAIL))
        })
    }

    fn EndGetEvent(&self, presult: Ref<IMFAsyncResult>) -> windows::core::Result<IMFMediaEvent> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if self.is_shutdown() {
                return Err(Error::from(MF_E_SHUTDOWN));
            }
            // SAFETY: `self.event_queue` is valid while source is active.
            unsafe { self.event_queue.0.EndGetEvent(presult.as_ref()) }
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaSource::EndGetEvent");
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
            // SAFETY: `self.event_queue` is valid and parameters match MF `QueueEventParamVar`.
            unsafe {
                self.event_queue
                    .0
                    .QueueEventParamVar(met, ext, hrstatus, pvvalue)
            }
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaSource::QueueEvent");
            Err(Error::from(E_FAIL))
        })
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IMFMediaSource_Impl for OculaMediaSource_Impl {
    fn GetCharacteristics(&self) -> windows::core::Result<u32> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if self.is_shutdown() {
                return Err(Error::from(MF_E_SHUTDOWN));
            }
            Ok((MFMEDIASOURCE_CAN_SEEK.0 | MFMEDIASOURCE_CAN_PAUSE.0) as u32)
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaSource::GetCharacteristics");
            Err(Error::from(E_FAIL))
        })
    }

    fn CreatePresentationDescriptor(&self) -> windows::core::Result<IMFPresentationDescriptor> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if self.is_shutdown() {
                return Err(Error::from(MF_E_SHUTDOWN));
            }
            // SAFETY: Returns a cloned presentation descriptor as required by MF.
            unsafe { self.presentation_descriptor.0.Clone() }
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaSource::CreatePresentationDescriptor");
            Err(Error::from(E_FAIL))
        })
    }

    fn Start(
        &self,
        _ppresentationdescriptor: Ref<IMFPresentationDescriptor>,
        pguidtimeformat: *const GUID,
        pvarstartposition: *const PROPVARIANT,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let start_pos = parse_start_position(pguidtimeformat, pvarstartposition)?;
            let (announce_stream, is_seek, stream_eq, seek_pos_val) = {
                let mut guard = self.shared.lock().map_err(|_| Error::from(E_FAIL))?;
                if guard.state == SourceState::Shutdown {
                    return Err(Error::from(MF_E_SHUTDOWN));
                }
                let was_running_or_paused =
                    matches!(guard.state, SourceState::Started | SourceState::Paused);
                let mut did_seek = false;
                let mut pos_val = 0i64;
                if let StartPosition::Seek100ns(target) = start_pos {
                    pos_val = target;
                    let session = guard
                        .session
                        .as_mut()
                        .ok_or_else(|| Error::from(MF_E_SHUTDOWN))?;
                    session.seek(target).map_err(|err| {
                        debug_log(&format!("OculaMediaSource seek failed: {err}"));
                        Error::from(E_FAIL)
                    })?;
                    did_seek = was_running_or_paused;
                }
                let need_announce = !guard.stream_announced;
                guard.stream_announced = true;
                guard.state = SourceState::Started;
                guard.end_of_stream_sent = false;
                (
                    need_announce,
                    did_seek,
                    guard.stream_event_queue.clone(),
                    pos_val,
                )
            };

            if announce_stream {
                if let Ok(stream_guard) = self.stream.lock() {
                    if let Some(stream) = stream_guard.as_ref() {
                        // SAFETY: Queues `MENewStream` with the active `IMFMediaStream`.
                        unsafe {
                            self.event_queue.0.QueueEventParamUnk(
                                MENewStream.0 as u32,
                                &GUID::zeroed(),
                                S_OK,
                                &stream.0,
                            )?;
                        }
                    }
                }
            }

            let pv = match start_pos {
                StartPosition::Current => PROPVARIANT::default(),
                StartPosition::Seek100ns(_) => make_i64_propvariant(seek_pos_val),
            };
            let (src_ev, stm_ev) = if is_seek {
                (MESourceSeeked, MEStreamSeeked)
            } else {
                (MESourceStarted, MEStreamStarted)
            };

            // SAFETY: Queues matching start/seek events on both the source and stream event queues.
            unsafe {
                self.event_queue.0.QueueEventParamVar(
                    src_ev.0 as u32,
                    &GUID::zeroed(),
                    S_OK,
                    &pv,
                )?;
                if let Some(eq) = stream_eq {
                    eq.0.QueueEventParamVar(stm_ev.0 as u32, &GUID::zeroed(), S_OK, &pv)?;
                }
            }
            Ok(())
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaSource::Start");
            Err(Error::from(E_FAIL))
        })
    }

    fn Stop(&self) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let stream_eq = {
                let mut guard = self.shared.lock().map_err(|_| Error::from(E_FAIL))?;
                if guard.state == SourceState::Shutdown {
                    return Err(Error::from(MF_E_SHUTDOWN));
                }
                guard.state = SourceState::Stopped;
                guard.end_of_stream_sent = false;
                if let Some(session) = guard.session.as_mut() {
                    let _ = session.seek(0);
                }
                guard.stream_event_queue.clone()
            };

            // SAFETY: Queues stop events on source and stream queues.
            unsafe {
                self.event_queue.0.QueueEventParamVar(
                    MESourceStopped.0 as u32,
                    &GUID::zeroed(),
                    S_OK,
                    std::ptr::null(),
                )?;
                if let Some(eq) = stream_eq {
                    eq.0.QueueEventParamVar(
                        MEStreamStopped.0 as u32,
                        &GUID::zeroed(),
                        S_OK,
                        std::ptr::null(),
                    )?;
                }
            }
            Ok(())
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaSource::Stop");
            Err(Error::from(E_FAIL))
        })
    }

    fn Pause(&self) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let stream_eq = {
                let mut guard = self.shared.lock().map_err(|_| Error::from(E_FAIL))?;
                match guard.state {
                    SourceState::Shutdown => return Err(Error::from(MF_E_SHUTDOWN)),
                    SourceState::Started => {}
                    SourceState::Stopped | SourceState::Paused => {
                        return Err(Error::from(MF_E_INVALID_STATE_TRANSITION));
                    }
                }
                guard.state = SourceState::Paused;
                guard.stream_event_queue.clone()
            };

            // SAFETY: Queues pause events on source and stream queues.
            unsafe {
                self.event_queue.0.QueueEventParamVar(
                    MESourcePaused.0 as u32,
                    &GUID::zeroed(),
                    S_OK,
                    std::ptr::null(),
                )?;
                if let Some(eq) = stream_eq {
                    eq.0.QueueEventParamVar(
                        MEStreamPaused.0 as u32,
                        &GUID::zeroed(),
                        S_OK,
                        std::ptr::null(),
                    )?;
                }
            }
            Ok(())
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaSource::Pause");
            Err(Error::from(E_FAIL))
        })
    }

    fn Shutdown(&self) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let stream_eq = {
                let mut guard = self.shared.lock().map_err(|_| Error::from(E_FAIL))?;
                if guard.state == SourceState::Shutdown {
                    return Ok(());
                }
                guard.state = SourceState::Shutdown;
                guard.session = None;
                guard.stream_event_queue.take()
            };

            // Break the COM reference cycle between `OculaMediaSource` and `OculaMediaStream`.
            if let Ok(mut stream_guard) = self.stream.lock() {
                if let Some(stream_iface) = stream_guard.take() {
                    if let Some(stream_obj) = stream_iface.0.as_impl_ref() {
                        stream_obj.clear_parent_source();
                    }
                }
            }
            if let Some(eq) = stream_eq {
                // SAFETY: Shuts down the stream's event queue once.
                unsafe {
                    let _ = eq.0.Shutdown();
                }
            }
            // SAFETY: Shuts down the source's event queue once.
            unsafe {
                let _ = self.event_queue.0.Shutdown();
            }
            Ok(())
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaMediaSource::Shutdown");
            Err(Error::from(E_FAIL))
        })
    }
}

trait StreamAsImpl {
    fn as_impl_ref(&self) -> Option<&OculaMediaStream>;
}

impl StreamAsImpl for IMFMediaStream {
    fn as_impl_ref(&self) -> Option<&OculaMediaStream> {
        // SAFETY: `self.stream` inside `OculaMediaSource` only ever holds an `OculaMediaStream` instance.
        unsafe { Some(windows_core::AsImpl::as_impl(self)) }
    }
}
