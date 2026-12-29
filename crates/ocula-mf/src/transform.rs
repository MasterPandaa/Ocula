use std::collections::VecDeque;
use std::mem::ManuallyDrop;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Mutex;

use ocula_core::{CompressedVideoPacket, Nv12Frame, VideoCodec, MAX_BUFFER_BYTES, MAX_DIMENSION};
use ocula_decoders_video::{PacketReceiveStatus, VideoPacketDecoder};
use windows::core::{implement, Error, Ref};
use windows::Win32::Foundation::{E_FAIL, E_NOTIMPL, E_OUTOFMEMORY, E_POINTER};
use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaEvent, IMFMediaType, IMFSample, IMFTransform, IMFTransform_Impl,
    MFCreateAttributes, MFMediaType_Video, MFVideoFormat_NV12, MFT_INPUT_STATUS_ACCEPT_DATA,
    MFT_INPUT_STREAM_INFO, MFT_INPUT_STREAM_WHOLE_SAMPLES, MFT_MESSAGE_COMMAND_DRAIN,
    MFT_MESSAGE_COMMAND_FLUSH, MFT_MESSAGE_SET_D3D_MANAGER, MFT_MESSAGE_TYPE,
    MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_DATA_BUFFER_INCOMPLETE, MFT_OUTPUT_STATUS_SAMPLE_READY,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_INFO,
    MFT_OUTPUT_STREAM_SINGLE_SAMPLE_PER_BUFFER, MFT_OUTPUT_STREAM_WHOLE_SAMPLES,
    MFT_SET_TYPE_TEST_ONLY, MF_E_BUFFERTOOSMALL, MF_E_INVALIDMEDIATYPE, MF_E_INVALIDSTREAMNUMBER,
    MF_E_NOTACCEPTING, MF_E_NO_MORE_TYPES, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_TYPE_NOT_SET, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_MAJOR_TYPE,
    MF_MT_SUBTYPE, MF_MT_USER_DATA, MF_SA_D3D11_AWARE,
};

use crate::media_type::{
    build_compressed_media_type, build_nv12_media_type, codec_from_subtype, create_nv12_sample,
    nv12_sample_size, supported_input_subtypes, unpack_attribute_ratio,
};
use crate::{debug_log, decrement_active_objects, increment_active_objects, SendSyncCom};

const MAX_QUEUED_FRAMES: usize = 8;

struct TransformState {
    input_type: Option<SendSyncCom<IMFMediaType>>,
    input_codec: Option<VideoCodec>,
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    extradata: Vec<u8>,
    output_type: Option<SendSyncCom<IMFMediaType>>,
    decoder: Option<VideoPacketDecoder>,
    output_queue: VecDeque<Nv12Frame>,
    draining: bool,
    d3d_manager_set: bool,
}

#[implement(IMFTransform)]
pub struct OculaVideoTransform {
    state: Mutex<TransformState>,
    attributes: SendSyncCom<IMFAttributes>,
}

impl OculaVideoTransform {
    pub fn new() -> windows::core::Result<Self> {
        let mut attrs: Option<IMFAttributes> = None;
        // SAFETY: Creates an MF attribute store and advertises D3D11 awareness (with software fallback).
        unsafe {
            MFCreateAttributes(&mut attrs, 1)?;
        }
        let attributes = attrs.ok_or_else(|| Error::from(E_FAIL))?;
        // SAFETY: Sets `MF_SA_D3D11_AWARE = 1` on the valid attribute store.
        unsafe {
            attributes.SetUINT32(&MF_SA_D3D11_AWARE, 1)?;
        }

        increment_active_objects();
        Ok(Self {
            state: Mutex::new(TransformState {
                input_type: None,
                input_codec: None,
                width: 0,
                height: 0,
                fps_num: 30,
                fps_den: 1,
                extradata: Vec::new(),
                output_type: None,
                decoder: None,
                output_queue: VecDeque::new(),
                draining: false,
                d3d_manager_set: false,
            }),
            attributes: SendSyncCom(attributes),
        })
    }
}

impl Drop for OculaVideoTransform {
    fn drop(&mut self) {
        decrement_active_objects();
    }
}

fn read_input_sample_bytes(sample: &IMFSample) -> windows::core::Result<Vec<u8>> {
    // SAFETY: Converts sample buffers into a single contiguous `IMFMediaBuffer`.
    let buffer = unsafe { sample.ConvertToContiguousBuffer()? };
    let mut ptr: *mut u8 = std::ptr::null_mut();
    let mut cur_len: u32 = 0;
    // SAFETY: `buffer` is valid and output pointers are valid stack locations.
    unsafe { buffer.Lock(&mut ptr, None, Some(&mut cur_len))? };

    let len = cur_len as usize;
    let copy_res = if len == 0 || ptr.is_null() {
        Err(Error::from(E_FAIL))
    } else if len > MAX_BUFFER_BYTES {
        Err(Error::from(E_OUTOFMEMORY))
    } else {
        ocula_core::try_alloc_buffer(len)
            .map_err(|_| Error::from(E_OUTOFMEMORY))
            .map(|mut owned| {
                // SAFETY: `ptr` is locked and readable for `cur_len == len` bytes.
                let src = unsafe { std::slice::from_raw_parts(ptr, len) };
                owned.copy_from_slice(src);
                owned
            })
    };

    // SAFETY: Matches the successful `Lock` call above.
    unsafe {
        let _ = buffer.Unlock();
    }
    copy_res
}

fn drain_available_frames(decoder: &mut VideoPacketDecoder, queue: &mut VecDeque<Nv12Frame>) {
    while let Ok(PacketReceiveStatus::Frame(frame)) = decoder.receive_nv12_frame() {
        queue.push_back(frame);
        if queue.len() >= MAX_QUEUED_FRAMES * 2 {
            break;
        }
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IMFTransform_Impl for OculaVideoTransform_Impl {
    fn GetStreamLimits(
        &self,
        pdwinputminimum: *mut u32,
        pdwinputmaximum: *mut u32,
        pdwoutputminimum: *mut u32,
        pdwoutputmaximum: *mut u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if pdwinputminimum.is_null()
                || pdwinputmaximum.is_null()
                || pdwoutputminimum.is_null()
                || pdwoutputmaximum.is_null()
            {
                return Err(Error::from(E_POINTER));
            }
            // SAFETY: All four output pointers were validated non-null above.
            unsafe {
                *pdwinputminimum = 1;
                *pdwinputmaximum = 1;
                *pdwoutputminimum = 1;
                *pdwoutputmaximum = 1;
            }
            Ok(())
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaVideoTransform::GetStreamLimits");
            Err(Error::from(E_FAIL))
        })
    }

    fn GetStreamCount(
        &self,
        pcinputstreams: *mut u32,
        pcoutputstreams: *mut u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if pcinputstreams.is_null() || pcoutputstreams.is_null() {
                return Err(Error::from(E_POINTER));
            }
            // SAFETY: Both output pointers were validated non-null above.
            unsafe {
                *pcinputstreams = 1;
                *pcoutputstreams = 1;
            }
            Ok(())
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaVideoTransform::GetStreamCount");
            Err(Error::from(E_FAIL))
        })
    }

    fn GetStreamIDs(
        &self,
        _dwinputidarraysize: u32,
        _pdwinputids: *mut u32,
        _dwoutputidarraysize: u32,
        _pdwoutputids: *mut u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| Err(Error::from(E_NOTIMPL))));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaVideoTransform::GetStreamIDs");
            Err(Error::from(E_FAIL))
        })
    }

    fn GetInputStreamInfo(
        &self,
        dwinputstreamid: u32,
        pstreaminfo: *mut MFT_INPUT_STREAM_INFO,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if dwinputstreamid != 0 {
                return Err(Error::from(MF_E_INVALIDSTREAMNUMBER));
            }
            if pstreaminfo.is_null() {
                return Err(Error::from(E_POINTER));
            }
            // SAFETY: `pstreaminfo` was validated non-null above.
            unsafe {
                *pstreaminfo = MFT_INPUT_STREAM_INFO {
                    hnsMaxLatency: 0,
                    dwFlags: MFT_INPUT_STREAM_WHOLE_SAMPLES.0 as u32,
                    cbSize: 0,
                    cbMaxLookahead: 0,
                    cbAlignment: 0,
                };
            }
            Ok(())
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaVideoTransform::GetInputStreamInfo");
            Err(Error::from(E_FAIL))
        })
    }

    fn GetOutputStreamInfo(
        &self,
        dwoutputstreamid: u32,
    ) -> windows::core::Result<MFT_OUTPUT_STREAM_INFO> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if dwoutputstreamid != 0 {
                return Err(Error::from(MF_E_INVALIDSTREAMNUMBER));
            }
            let guard = self.state.lock().map_err(|_| Error::from(E_FAIL))?;
            let cb_size = if guard.width > 0 && guard.height > 0 {
                nv12_sample_size(guard.width, guard.height).unwrap_or(0)
            } else {
                0
            };
            Ok(MFT_OUTPUT_STREAM_INFO {
                dwFlags: (MFT_OUTPUT_STREAM_WHOLE_SAMPLES.0
                    | MFT_OUTPUT_STREAM_SINGLE_SAMPLE_PER_BUFFER.0
                    | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32,
                cbSize: cb_size,
                cbAlignment: 0,
            })
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaVideoTransform::GetOutputStreamInfo");
            Err(Error::from(E_FAIL))
        })
    }

    fn GetAttributes(&self) -> windows::core::Result<IMFAttributes> {
        let outcome = catch_unwind(AssertUnwindSafe(|| Ok(self.attributes.0.clone())));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaVideoTransform::GetAttributes");
            Err(Error::from(E_FAIL))
        })
    }

    fn GetInputStreamAttributes(
        &self,
        _dwinputstreamid: u32,
    ) -> windows::core::Result<IMFAttributes> {
        let outcome = catch_unwind(AssertUnwindSafe(|| Err(Error::from(E_NOTIMPL))));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetOutputStreamAttributes(
        &self,
        _dwoutputstreamid: u32,
    ) -> windows::core::Result<IMFAttributes> {
        let outcome = catch_unwind(AssertUnwindSafe(|| Err(Error::from(E_NOTIMPL))));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn DeleteInputStream(&self, _dwstreamid: u32) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| Err(Error::from(E_NOTIMPL))));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn AddInputStreams(
        &self,
        _cstreams: u32,
        _adwstreamids: *const u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| Err(Error::from(E_NOTIMPL))));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetInputAvailableType(
        &self,
        dwinputstreamid: u32,
        dwtypeindex: u32,
    ) -> windows::core::Result<IMFMediaType> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if dwinputstreamid != 0 {
                return Err(Error::from(MF_E_INVALIDSTREAMNUMBER));
            }
            let subtype = supported_input_subtypes()
                .get(dwtypeindex as usize)
                .copied()
                .ok_or_else(|| Error::from(MF_E_NO_MORE_TYPES))?;
            build_compressed_media_type(subtype, 0, 0, 0, 0, &[])
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaVideoTransform::GetInputAvailableType");
            Err(Error::from(E_FAIL))
        })
    }

    fn GetOutputAvailableType(
        &self,
        dwoutputstreamid: u32,
        dwtypeindex: u32,
    ) -> windows::core::Result<IMFMediaType> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if dwoutputstreamid != 0 {
                return Err(Error::from(MF_E_INVALIDSTREAMNUMBER));
            }
            let guard = self.state.lock().map_err(|_| Error::from(E_FAIL))?;
            if guard.input_type.is_none() {
                return Err(Error::from(MF_E_TRANSFORM_TYPE_NOT_SET));
            }
            if dwtypeindex != 0 {
                return Err(Error::from(MF_E_NO_MORE_TYPES));
            }
            build_nv12_media_type(guard.width, guard.height, guard.fps_num, guard.fps_den)
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaVideoTransform::GetOutputAvailableType");
            Err(Error::from(E_FAIL))
        })
    }

    fn SetInputType(
        &self,
        dwinputstreamid: u32,
        ptype: Ref<IMFMediaType>,
        dwflags: u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if dwinputstreamid != 0 {
                return Err(Error::from(MF_E_INVALIDSTREAMNUMBER));
            }
            let test_only = (dwflags & MFT_SET_TYPE_TEST_ONLY.0 as u32) != 0;
            let Some(mt) = ptype.as_ref() else {
                if !test_only {
                    let mut guard = self.state.lock().map_err(|_| Error::from(E_FAIL))?;
                    guard.input_type = None;
                    guard.input_codec = None;
                    guard.output_type = None;
                    guard.decoder = None;
                    guard.extradata.clear();
                    guard.output_queue.clear();
                }
                return Ok(());
            };

            // SAFETY: Reads standard MF media type GUIDs and optional frame geometry from `mt`.
            let (major, subtype, frame_size_opt, frame_rate_opt, blob_size) = unsafe {
                let maj = mt
                    .GetGUID(&MF_MT_MAJOR_TYPE)
                    .map_err(|_| Error::from(MF_E_INVALIDMEDIATYPE))?;
                let sub = mt
                    .GetGUID(&MF_MT_SUBTYPE)
                    .map_err(|_| Error::from(MF_E_INVALIDMEDIATYPE))?;
                let fs = mt.GetUINT64(&MF_MT_FRAME_SIZE).ok();
                let fr = mt.GetUINT64(&MF_MT_FRAME_RATE).ok();
                let bs = mt.GetBlobSize(&MF_MT_USER_DATA).ok();
                (maj, sub, fs, fr, bs)
            };
            let extradata = match blob_size {
                Some(sz) if sz > 0 && (sz as usize) <= MAX_BUFFER_BYTES => {
                    let mut buf = ocula_core::try_alloc_buffer(sz as usize)
                        .map_err(|_| Error::from(E_OUTOFMEMORY))?;
                    // SAFETY: `buf` is fallibly allocated with exact size `sz` from `GetBlobSize`.
                    if unsafe { mt.GetBlob(&MF_MT_USER_DATA, &mut buf, None) }.is_ok() {
                        buf
                    } else {
                        Vec::new()
                    }
                }
                _ => Vec::new(),
            };

            if major != MFMediaType_Video {
                return Err(Error::from(MF_E_INVALIDMEDIATYPE));
            }
            let codec =
                codec_from_subtype(subtype).ok_or_else(|| Error::from(MF_E_INVALIDMEDIATYPE))?;

            let (width, height) = frame_size_opt
                .map(unpack_attribute_ratio)
                .unwrap_or((64, 64));
            if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
                return Err(Error::from(MF_E_INVALIDMEDIATYPE));
            }
            let (fps_num, fps_den) = frame_rate_opt
                .map(unpack_attribute_ratio)
                .filter(|&(n, d)| n > 0 && d > 0)
                .unwrap_or((30, 1));

            if !test_only {
                let mut guard = self.state.lock().map_err(|_| Error::from(E_FAIL))?;
                guard.input_type = Some(SendSyncCom(mt.clone()));
                guard.input_codec = Some(codec);
                guard.width = width;
                guard.height = height;
                guard.fps_num = fps_num;
                guard.fps_den = fps_den;
                guard.extradata = extradata;
                guard.decoder = None;
                guard.output_queue.clear();
                guard.draining = false;
            }
            Ok(())
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaVideoTransform::SetInputType");
            Err(Error::from(E_FAIL))
        })
    }

    fn SetOutputType(
        &self,
        dwoutputstreamid: u32,
        ptype: Ref<IMFMediaType>,
        dwflags: u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if dwoutputstreamid != 0 {
                return Err(Error::from(MF_E_INVALIDSTREAMNUMBER));
            }
            let test_only = (dwflags & MFT_SET_TYPE_TEST_ONLY.0 as u32) != 0;
            let Some(mt) = ptype.as_ref() else {
                if !test_only {
                    let mut guard = self.state.lock().map_err(|_| Error::from(E_FAIL))?;
                    guard.output_type = None;
                    guard.decoder = None;
                    guard.output_queue.clear();
                }
                return Ok(());
            };

            // SAFETY: Reads standard major/subtype GUIDs from caller-provided `IMFMediaType`.
            let (major, subtype) = unsafe {
                let maj = mt
                    .GetGUID(&MF_MT_MAJOR_TYPE)
                    .map_err(|_| Error::from(MF_E_INVALIDMEDIATYPE))?;
                let sub = mt
                    .GetGUID(&MF_MT_SUBTYPE)
                    .map_err(|_| Error::from(MF_E_INVALIDMEDIATYPE))?;
                (maj, sub)
            };
            if major != MFMediaType_Video || subtype != MFVideoFormat_NV12 {
                return Err(Error::from(MF_E_INVALIDMEDIATYPE));
            }

            let mut guard = self.state.lock().map_err(|_| Error::from(E_FAIL))?;
            let codec = guard
                .input_codec
                .ok_or_else(|| Error::from(MF_E_TRANSFORM_TYPE_NOT_SET))?;

            if !test_only {
                let decoder = VideoPacketDecoder::open(
                    codec,
                    guard.width,
                    guard.height,
                    &guard.extradata,
                    true,
                )
                .map_err(|err| {
                    debug_log(&format!("OculaVideoTransform decoder open failed: {err}"));
                    Error::from(MF_E_INVALIDMEDIATYPE)
                })?;
                debug_log(&format!(
                    "OculaVideoTransform opened {} ({}x{}, hw={})",
                    codec.name(),
                    guard.width,
                    guard.height,
                    decoder.hw_accelerated()
                ));
                guard.output_type = Some(SendSyncCom(mt.clone()));
                guard.decoder = Some(decoder);
                guard.output_queue.clear();
                guard.draining = false;
            }
            Ok(())
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaVideoTransform::SetOutputType");
            Err(Error::from(E_FAIL))
        })
    }

    fn GetInputCurrentType(&self, dwinputstreamid: u32) -> windows::core::Result<IMFMediaType> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if dwinputstreamid != 0 {
                return Err(Error::from(MF_E_INVALIDSTREAMNUMBER));
            }
            let guard = self.state.lock().map_err(|_| Error::from(E_FAIL))?;
            guard
                .input_type
                .as_ref()
                .map(|t| t.0.clone())
                .ok_or_else(|| Error::from(MF_E_TRANSFORM_TYPE_NOT_SET))
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetOutputCurrentType(&self, dwoutputstreamid: u32) -> windows::core::Result<IMFMediaType> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if dwoutputstreamid != 0 {
                return Err(Error::from(MF_E_INVALIDSTREAMNUMBER));
            }
            let guard = self.state.lock().map_err(|_| Error::from(E_FAIL))?;
            guard
                .output_type
                .as_ref()
                .map(|t| t.0.clone())
                .ok_or_else(|| Error::from(MF_E_TRANSFORM_TYPE_NOT_SET))
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetInputStatus(&self, dwinputstreamid: u32) -> windows::core::Result<u32> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if dwinputstreamid != 0 {
                return Err(Error::from(MF_E_INVALIDSTREAMNUMBER));
            }
            let guard = self.state.lock().map_err(|_| Error::from(E_FAIL))?;
            if guard.decoder.is_some()
                && !guard.draining
                && guard.output_queue.len() < MAX_QUEUED_FRAMES
            {
                Ok(MFT_INPUT_STATUS_ACCEPT_DATA.0 as u32)
            } else {
                Ok(0)
            }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn GetOutputStatus(&self) -> windows::core::Result<u32> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let guard = self.state.lock().map_err(|_| Error::from(E_FAIL))?;
            if !guard.output_queue.is_empty() {
                Ok(MFT_OUTPUT_STATUS_SAMPLE_READY.0 as u32)
            } else {
                Ok(0)
            }
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn SetOutputBounds(
        &self,
        _hnslowerbound: i64,
        _hnsupperbound: i64,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| Err(Error::from(E_NOTIMPL))));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn ProcessEvent(
        &self,
        dwinputstreamid: u32,
        _pevent: Ref<IMFMediaEvent>,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if dwinputstreamid != 0 {
                return Err(Error::from(MF_E_INVALIDSTREAMNUMBER));
            }
            Ok(())
        }));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn ProcessMessage(
        &self,
        emessage: MFT_MESSAGE_TYPE,
        ulparam: usize,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let mut guard = self.state.lock().map_err(|_| Error::from(E_FAIL))?;
            if emessage == MFT_MESSAGE_COMMAND_FLUSH {
                if let Some(dec) = guard.decoder.as_mut() {
                    dec.flush();
                }
                guard.output_queue.clear();
                guard.draining = false;
                Ok(())
            } else if emessage == MFT_MESSAGE_COMMAND_DRAIN {
                guard.draining = true;
                let mut drained = VecDeque::new();
                if let Some(dec) = guard.decoder.as_mut() {
                    let _ = dec.send_drain();
                    drain_available_frames(dec, &mut drained);
                }
                guard.output_queue.extend(drained);
                Ok(())
            } else if emessage == MFT_MESSAGE_SET_D3D_MANAGER {
                guard.d3d_manager_set = ulparam != 0;
                Ok(())
            } else {
                // Streaming notifications (BEGIN/END_STREAMING, START/END_OF_STREAM) are no-ops.
                Ok(())
            }
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaVideoTransform::ProcessMessage");
            Err(Error::from(E_FAIL))
        })
    }

    fn ProcessInput(
        &self,
        dwinputstreamid: u32,
        psample: Ref<IMFSample>,
        _dwflags: u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if dwinputstreamid != 0 {
                return Err(Error::from(MF_E_INVALIDSTREAMNUMBER));
            }
            let sample = psample.as_ref().ok_or_else(|| Error::from(E_POINTER))?;
            let payload = read_input_sample_bytes(sample)?;
            // SAFETY: Reads optional sample timing attributes.
            let (pts_100ns, dur_100ns) = unsafe {
                (
                    sample.GetSampleTime().unwrap_or(0),
                    sample.GetSampleDuration().unwrap_or(333_333),
                )
            };

            let mut guard = self.state.lock().map_err(|_| Error::from(E_FAIL))?;
            if guard.output_queue.len() >= MAX_QUEUED_FRAMES {
                return Err(Error::from(MF_E_NOTACCEPTING));
            }
            if guard.decoder.is_none() {
                return Err(Error::from(MF_E_TRANSFORM_TYPE_NOT_SET));
            }

            let pkt = CompressedVideoPacket {
                data: payload,
                pts_100ns,
                duration_100ns: dur_100ns,
                is_keyframe: false,
            };

            let mut produced = VecDeque::new();
            let send_res = if let Some(dec) = guard.decoder.as_mut() {
                let res = dec.send_packet(&pkt);
                drain_available_frames(dec, &mut produced);
                res
            } else {
                return Err(Error::from(MF_E_TRANSFORM_TYPE_NOT_SET));
            };
            guard.output_queue.extend(produced);
            guard.draining = false;

            if let Err(err) = send_res {
                debug_log(&format!("OculaVideoTransform send_packet warning: {err}"));
            }
            Ok(())
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaVideoTransform::ProcessInput");
            Err(Error::from(E_FAIL))
        })
    }

    fn ProcessOutput(
        &self,
        _dwflags: u32,
        coutputbuffercount: u32,
        poutputsamples: *mut MFT_OUTPUT_DATA_BUFFER,
        pdwstatus: *mut u32,
    ) -> windows::core::Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if poutputsamples.is_null() || pdwstatus.is_null() {
                return Err(Error::from(E_POINTER));
            }
            if coutputbuffercount == 0 {
                return Err(Error::from(MF_E_INVALIDSTREAMNUMBER));
            }
            // SAFETY: `pdwstatus` was validated non-null above.
            unsafe {
                *pdwstatus = 0;
            }

            let (frame, has_more) = {
                let mut guard = self.state.lock().map_err(|_| Error::from(E_FAIL))?;
                let Some(f) = guard.output_queue.pop_front() else {
                    return Err(Error::from(MF_E_TRANSFORM_NEED_MORE_INPUT));
                };
                (f, !guard.output_queue.is_empty())
            };

            let status_flag = if has_more {
                MFT_OUTPUT_DATA_BUFFER_INCOMPLETE.0 as u32
            } else {
                0
            };
            // SAFETY: `poutputsamples` points to at least `coutputbuffercount >= 1` writable descriptors.
            let caller_sample = unsafe {
                let out_buf = &mut *poutputsamples;
                out_buf.dwStatus = status_flag;
                (*out_buf.pSample).as_ref().cloned()
            };

            if let Some(caller_sample) = caller_sample {
                // SAFETY: Acquires output buffer 0 from caller-provided `IMFSample`.
                let buffer = unsafe { caller_sample.GetBufferByIndex(0)? };
                let mut ptr: *mut u8 = std::ptr::null_mut();
                let mut max_len: u32 = 0;
                // SAFETY: `buffer` is valid and output pointers are valid stack slots.
                unsafe { buffer.Lock(&mut ptr, Some(&mut max_len), None)? };
                if ptr.is_null() || (max_len as usize) < frame.byte_len() {
                    // SAFETY: Matches successful `Lock` above.
                    unsafe {
                        let _ = buffer.Unlock();
                    }
                    return Err(Error::from(MF_E_BUFFERTOOSMALL));
                }
                // SAFETY: `ptr` is locked and writable for `max_len >= frame.byte_len()` bytes.
                unsafe {
                    std::slice::from_raw_parts_mut(ptr, frame.byte_len())
                        .copy_from_slice(frame.as_bytes());
                    buffer.Unlock()?;
                    buffer.SetCurrentLength(frame.byte_len() as u32)?;
                    caller_sample.SetSampleTime(frame.pts_100ns())?;
                    caller_sample.SetSampleDuration(frame.duration_100ns())?;
                }
            } else {
                let sample = create_nv12_sample(&frame)?;
                // SAFETY: Stores newly created `IMFSample` into caller's output descriptor.
                unsafe {
                    (*poutputsamples).pSample = ManuallyDrop::new(Some(sample));
                }
            }
            Ok(())
        }));
        outcome.unwrap_or_else(|_| {
            debug_log("caught panic in OculaVideoTransform::ProcessOutput");
            Err(Error::from(E_FAIL))
        })
    }
}
