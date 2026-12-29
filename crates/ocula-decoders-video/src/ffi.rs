use std::ffi::{c_char, c_void, CStr};
use std::io::SeekFrom;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::Duration;

use ocula_core::{
    catch_panic, CompressedVideoPacket, DecodedFrame, DemuxedVideoStream, Nv12Frame, OculaError,
    Result, VideoCodec, VideoMetadata, VideoThumbnailOptions, DEFAULT_VIDEO_OPEN_TIMEOUT,
    DEFAULT_VIDEO_THUMBNAIL_TIMEOUT, MAX_BUFFER_BYTES, MAX_DIMENSION,
};

const OCULA_FF_OK: i32 = 0;
const OCULA_FF_ERR_UNSUPPORTED_CODEC: i32 = 4;
const OCULA_FF_ERR_ZERO_DIM: i32 = 6;
const OCULA_FF_ERR_DIM_EXCEEDED: i32 = 7;
const OCULA_FF_ERR_MEMORY_LIMIT: i32 = 8;
const OCULA_FF_ERR_ALLOC_FAILED: i32 = 9;
const OCULA_FF_EOF: i32 = 10;
const OCULA_FF_AGAIN: i32 = 11;
const OCULA_FF_ERR_TIMEOUT: i32 = 12;

const OCULA_SEEK_SET: i32 = 0;
const OCULA_SEEK_CUR: i32 = 1;
const OCULA_SEEK_END: i32 = 2;
const OCULA_SEEK_SIZE: i32 = 3;

type OculaStreamReadFn = unsafe extern "C" fn(*mut c_void, *mut u8, i32) -> i32;
type OculaStreamSeekFn = unsafe extern "C" fn(*mut c_void, i64, i32) -> i64;
type OculaStreamDropFn = unsafe extern "C" fn(*mut c_void);

/// Abstract seekable byte stream consumed incrementally by FFmpeg's 256 KiB `AVIOContext`.
pub trait VideoStreamSource {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize>;
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64>;
    fn byte_len(&mut self) -> Option<u64> {
        None
    }
}

struct OwnedStreamBox(Box<dyn VideoStreamSource + Send>);

fn duration_to_timeout_ms(timeout: Duration) -> u32 {
    if timeout.is_zero() {
        return 1;
    }
    let ms = timeout.as_millis();
    ms.clamp(1, u32::MAX as u128) as u32
}

unsafe extern "C" fn stream_read_trampoline<S: VideoStreamSource>(
    opaque: *mut c_void,
    buf: *mut u8,
    buf_size: i32,
) -> i32 {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if opaque.is_null() || buf.is_null() || buf_size <= 0 {
            return -1;
        }
        // SAFETY: `opaque` points to a live `S` for the entire duration of the FFmpeg call.
        let source = unsafe { &mut *opaque.cast::<S>() };
        // SAFETY: FFmpeg passes a writable buffer of `buf_size` bytes.
        let slice = unsafe { std::slice::from_raw_parts_mut(buf, buf_size as usize) };
        match source.read(slice) {
            Ok(n) => i32::try_from(n.min(buf_size as usize)).unwrap_or(-1),
            Err(_) => -1,
        }
    }));
    outcome.unwrap_or(-1)
}

unsafe extern "C" fn stream_seek_trampoline<S: VideoStreamSource>(
    opaque: *mut c_void,
    offset: i64,
    whence: i32,
) -> i64 {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if opaque.is_null() {
            return -1;
        }
        // SAFETY: `opaque` points to a live `S` for the entire duration of the FFmpeg call.
        let source = unsafe { &mut *opaque.cast::<S>() };
        if whence == OCULA_SEEK_SIZE {
            return source
                .byte_len()
                .and_then(|len| i64::try_from(len).ok())
                .unwrap_or(-1);
        }
        let seek_pos = match whence {
            OCULA_SEEK_SET => {
                let Ok(pos) = u64::try_from(offset) else {
                    return -1;
                };
                SeekFrom::Start(pos)
            }
            OCULA_SEEK_CUR => SeekFrom::Current(offset),
            OCULA_SEEK_END => SeekFrom::End(offset),
            _ => return -1,
        };
        match source.seek(seek_pos) {
            Ok(pos) => i64::try_from(pos).unwrap_or(-1),
            Err(_) => -1,
        }
    }));
    outcome.unwrap_or(-1)
}

unsafe extern "C" fn owned_stream_read(opaque: *mut c_void, buf: *mut u8, buf_size: i32) -> i32 {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if opaque.is_null() || buf.is_null() || buf_size <= 0 {
            return -1;
        }
        // SAFETY: `opaque` points to a live `OwnedStreamBox` owned by `OculaVideoSession`.
        let holder = unsafe { &mut *opaque.cast::<OwnedStreamBox>() };
        // SAFETY: FFmpeg passes a writable buffer of `buf_size` bytes.
        let slice = unsafe { std::slice::from_raw_parts_mut(buf, buf_size as usize) };
        match holder.0.read(slice) {
            Ok(n) => i32::try_from(n.min(buf_size as usize)).unwrap_or(-1),
            Err(_) => -1,
        }
    }));
    outcome.unwrap_or(-1)
}

unsafe extern "C" fn owned_stream_seek(opaque: *mut c_void, offset: i64, whence: i32) -> i64 {
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        if opaque.is_null() {
            return -1;
        }
        // SAFETY: `opaque` points to a live `OwnedStreamBox` owned by `OculaVideoSession`.
        let holder = unsafe { &mut *opaque.cast::<OwnedStreamBox>() };
        if whence == OCULA_SEEK_SIZE {
            return holder
                .0
                .byte_len()
                .and_then(|len| i64::try_from(len).ok())
                .unwrap_or(-1);
        }
        let seek_pos = match whence {
            OCULA_SEEK_SET => {
                let Ok(pos) = u64::try_from(offset) else {
                    return -1;
                };
                SeekFrom::Start(pos)
            }
            OCULA_SEEK_CUR => SeekFrom::Current(offset),
            OCULA_SEEK_END => SeekFrom::End(offset),
            _ => return -1,
        };
        match holder.0.seek(seek_pos) {
            Ok(pos) => i64::try_from(pos).unwrap_or(-1),
            Err(_) => -1,
        }
    }));
    outcome.unwrap_or(-1)
}

unsafe extern "C" fn owned_stream_drop(opaque: *mut c_void) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if !opaque.is_null() {
            // SAFETY: `opaque` was created via `Box::into_raw` in `VideoPlaybackSession::open_stream`
            // and is freed exactly once after FFmpeg closes its `AVIOContext`.
            unsafe {
                drop(Box::from_raw(opaque.cast::<OwnedStreamBox>()));
            }
        }
    }));
}

#[repr(C)]
struct OculaVideoProbe {
    width: u32,
    height: u32,
    duration_us: i64,
    fps_num: u32,
    fps_den: u32,
    bit_rate: i64,
    codec_id: u32,
    codec_name: [c_char; 64],
    container_name: [c_char; 64],
}

#[repr(C)]
struct OculaBgraFrame {
    width: u32,
    height: u32,
    data: *mut u8,
    data_len: usize,
}

#[repr(C)]
struct OculaNv12Frame {
    width: u32,
    height: u32,
    pts_100ns: i64,
    duration_100ns: i64,
    is_keyframe: u32,
    hw_accelerated: u32,
    data: *mut u8,
    data_len: usize,
}

#[repr(C)]
struct OculaDemuxPacket {
    data: *mut u8,
    data_len: usize,
    pts_100ns: i64,
    duration_100ns: i64,
    is_keyframe: u32,
}

#[repr(C)]
struct OculaVideoSession {
    _private: [u8; 0],
}

#[repr(C)]
struct OculaPacketDecoder {
    _private: [u8; 0],
}

impl Default for OculaNv12Frame {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            pts_100ns: 0,
            duration_100ns: 0,
            is_keyframe: 0,
            hw_accelerated: 0,
            data: std::ptr::null_mut(),
            data_len: 0,
        }
    }
}

impl Default for OculaVideoProbe {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            duration_us: -1,
            fps_num: 0,
            fps_den: 0,
            bit_rate: -1,
            codec_id: 0,
            codec_name: [0; 64],
            container_name: [0; 64],
        }
    }
}

impl Default for OculaBgraFrame {
    fn default() -> Self {
        Self {
            width: 0,
            height: 0,
            data: std::ptr::null_mut(),
            data_len: 0,
        }
    }
}

extern "C" {
    fn ocula_ff_avcodec_license() -> *const c_char;
    fn ocula_ff_avformat_license() -> *const c_char;
    fn ocula_ff_avutil_license() -> *const c_char;
    fn ocula_ff_swscale_license() -> *const c_char;
    fn ocula_ff_avcodec_configuration() -> *const c_char;
    fn ocula_ff_free_frame(ptr: *mut u8);
    fn ocula_ff_probe_memory(
        data: *const u8,
        len: usize,
        out_info: *mut OculaVideoProbe,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> i32;
    fn ocula_ff_probe_stream(
        io_opaque: *mut c_void,
        read_fn: OculaStreamReadFn,
        seek_fn: OculaStreamSeekFn,
        timeout_ms: u32,
        out_info: *mut OculaVideoProbe,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> i32;
    fn ocula_ff_decode_thumbnail_memory(
        data: *const u8,
        len: usize,
        max_edge: u32,
        seek_percent: u32,
        allowed_codec_mask: u32,
        max_dim_limit: u32,
        max_buf_bytes: u64,
        out_frame: *mut OculaBgraFrame,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> i32;
    fn ocula_ff_decode_thumbnail_stream(
        io_opaque: *mut c_void,
        read_fn: OculaStreamReadFn,
        seek_fn: OculaStreamSeekFn,
        max_edge: u32,
        seek_percent: u32,
        allowed_codec_mask: u32,
        max_dim_limit: u32,
        max_buf_bytes: u64,
        timeout_ms: u32,
        out_frame: *mut OculaBgraFrame,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> i32;
    fn ocula_ff_session_open(
        data: *const u8,
        len: usize,
        allowed_codec_mask: u32,
        max_dim_limit: u32,
        max_buf_bytes: u64,
        enable_hw: i32,
        out_session: *mut *mut OculaVideoSession,
        out_info: *mut OculaVideoProbe,
        out_hw_enabled: *mut u32,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> i32;
    fn ocula_ff_session_open_stream(
        io_opaque: *mut c_void,
        read_fn: OculaStreamReadFn,
        seek_fn: OculaStreamSeekFn,
        drop_fn: OculaStreamDropFn,
        allowed_codec_mask: u32,
        max_dim_limit: u32,
        max_buf_bytes: u64,
        enable_hw: i32,
        open_timeout_ms: u32,
        out_session: *mut *mut OculaVideoSession,
        out_info: *mut OculaVideoProbe,
        out_hw_enabled: *mut u32,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> i32;
    fn ocula_ff_session_seek(
        session: *mut OculaVideoSession,
        target_100ns: i64,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> i32;
    fn ocula_ff_session_read_nv12(
        session: *mut OculaVideoSession,
        out_frame: *mut OculaNv12Frame,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> i32;
    fn ocula_ff_session_close(session: *mut OculaVideoSession);
    fn ocula_ff_pktdec_open(
        codec_kind: u32,
        width: u32,
        height: u32,
        extradata: *const u8,
        extradata_len: usize,
        allowed_codec_mask: u32,
        max_dim_limit: u32,
        max_buf_bytes: u64,
        enable_hw: i32,
        out_dec: *mut *mut OculaPacketDecoder,
        out_hw_enabled: *mut u32,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> i32;
    fn ocula_ff_pktdec_send(
        dec: *mut OculaPacketDecoder,
        data: *const u8,
        len: usize,
        pts_100ns: i64,
        duration_100ns: i64,
        is_keyframe: u32,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> i32;
    fn ocula_ff_pktdec_receive_nv12(
        dec: *mut OculaPacketDecoder,
        out_frame: *mut OculaNv12Frame,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> i32;
    fn ocula_ff_pktdec_flush(dec: *mut OculaPacketDecoder);
    fn ocula_ff_pktdec_close(dec: *mut OculaPacketDecoder);
    fn ocula_ff_demux_packets_memory(
        data: *const u8,
        len: usize,
        max_packets: u32,
        allowed_codec_mask: u32,
        max_dim_limit: u32,
        max_buf_bytes: u64,
        out_info: *mut OculaVideoProbe,
        out_extradata: *mut *mut u8,
        out_extradata_len: *mut usize,
        out_packets: *mut *mut OculaDemuxPacket,
        out_packet_count: *mut usize,
        err_buf: *mut c_char,
        err_cap: usize,
    ) -> i32;
    fn ocula_ff_free_demux(extradata: *mut u8, packets: *mut OculaDemuxPacket, packet_count: usize);
}

fn c_buf_to_string(buf: &[c_char]) -> String {
    let ptr = buf.as_ptr();
    let nul_pos = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    // SAFETY: `buf` is a valid fixed-size stack array passed from Rust and `nul_pos <= buf.len()`.
    let slice = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), nul_pos) };
    String::from_utf8_lossy(slice).into_owned()
}

fn map_codec(id: u32) -> VideoCodec {
    match id {
        1 => VideoCodec::Hevc,
        2 => VideoCodec::Av1,
        3 => VideoCodec::Vp9,
        4 => VideoCodec::Mpeg2,
        5 => VideoCodec::H264,
        6 => VideoCodec::Flv1,
        7 => VideoCodec::Vp6,
        8 => VideoCodec::ProRes,
        9 => VideoCodec::Dnxhd,
        10 | 12 => VideoCodec::RealVideo,
        11 => VideoCodec::Theora,
        _ => VideoCodec::Other,
    }
}

fn codec_to_kind(codec: VideoCodec) -> Option<u32> {
    match codec {
        VideoCodec::Hevc => Some(1),
        VideoCodec::Av1 => Some(2),
        VideoCodec::Vp9 => Some(3),
        VideoCodec::Mpeg2 => Some(4),
        VideoCodec::H264 => Some(5),
        VideoCodec::Flv1 => Some(6),
        VideoCodec::Vp6 => Some(7),
        VideoCodec::ProRes => Some(8),
        VideoCodec::Dnxhd => Some(9),
        VideoCodec::RealVideo => Some(10),
        VideoCodec::Theora => Some(11),
        VideoCodec::Other => None,
    }
}

fn map_ff_error(code: i32, msg: String, width: u32, height: u32, timeout_ms: u64) -> OculaError {
    match code {
        OCULA_FF_ERR_UNSUPPORTED_CODEC => OculaError::UnsupportedFormat,
        OCULA_FF_ERR_ZERO_DIM => OculaError::ZeroDimensions { width, height },
        OCULA_FF_ERR_DIM_EXCEEDED => OculaError::DimensionsExceeded {
            width,
            height,
            max_dimension: MAX_DIMENSION,
        },
        OCULA_FF_ERR_MEMORY_LIMIT => OculaError::MemoryLimitExceeded {
            requested_bytes: (MAX_BUFFER_BYTES as u64).saturating_add(1),
            max_bytes: MAX_BUFFER_BYTES as u64,
        },
        OCULA_FF_ERR_ALLOC_FAILED => OculaError::AllocationFailed {
            requested_bytes: MAX_BUFFER_BYTES,
        },
        OCULA_FF_ERR_TIMEOUT => OculaError::Timeout { timeout_ms },
        _ => OculaError::DecodeFailed {
            format: "Video",
            message: if msg.is_empty() {
                format!("FFmpeg error code {code}")
            } else {
                msg
            },
        },
    }
}

pub fn allowed_codec_mask() -> u32 {
    #[allow(unused_mut)]
    let mut mask = 0u32;
    #[cfg(feature = "codec-hevc")]
    {
        mask |= 1 << 0;
    }
    #[cfg(feature = "codec-av1")]
    {
        mask |= 1 << 1;
    }
    #[cfg(feature = "codec-vp9")]
    {
        mask |= 1 << 2;
    }
    #[cfg(feature = "codec-mpeg2")]
    {
        mask |= 1 << 3;
    }
    #[cfg(feature = "codec-flv")]
    {
        mask |= 1 << 4;
    }
    #[cfg(feature = "codec-prores")]
    {
        mask |= 1 << 5;
    }
    #[cfg(feature = "codec-dnxhd")]
    {
        mask |= 1 << 6;
    }
    #[cfg(feature = "codec-realvideo")]
    {
        mask |= 1 << 7;
    }
    #[cfg(feature = "codec-theora")]
    {
        mask |= 1 << 8;
    }
    mask
}

fn static_cstr(ptr: *const c_char) -> String {
    if ptr.is_null() {
        return String::new();
    }
    // SAFETY: Caller only passes static NUL-terminated strings returned by FFmpeg metadata functions.
    unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned()
}

/// Returns FFmpeg license strings for all linked libraries and verifies LGPL-only compliance.
pub fn verify_lgpl_license() -> Result<String> {
    // SAFETY: FFmpeg `*_license()` and `avcodec_configuration()` return static NUL-terminated C strings.
    let (avcodec_lic, avformat_lic, avutil_lic, swscale_lic, avcodec_cfg) = unsafe {
        (
            static_cstr(ocula_ff_avcodec_license()),
            static_cstr(ocula_ff_avformat_license()),
            static_cstr(ocula_ff_avutil_license()),
            static_cstr(ocula_ff_swscale_license()),
            static_cstr(ocula_ff_avcodec_configuration()),
        )
    };

    for (name, lic) in [
        ("avcodec", &avcodec_lic),
        ("avformat", &avformat_lic),
        ("avutil", &avutil_lic),
        ("swscale", &swscale_lic),
    ] {
        if !lic.starts_with("LGPL") || lic.contains("nonfree") {
            return Err(OculaError::DecodeFailed {
                format: "Video",
                message: format!("non-LGPL FFmpeg library detected in {name}: {lic}"),
            });
        }
    }

    if avcodec_cfg.contains("--enable-gpl") || avcodec_cfg.contains("--enable-nonfree") {
        return Err(OculaError::DecodeFailed {
            format: "Video",
            message: "FFmpeg build configuration enables GPL or nonfree components".to_string(),
        });
    }

    Ok(format!(
        "avcodec={avcodec_lic}; avformat={avformat_lic}; avutil={avutil_lic}; swscale={swscale_lic}"
    ))
}

fn check_input_size(data: &[u8]) -> Result<()> {
    if data.is_empty() {
        return Err(OculaError::InvalidHeader("video buffer is empty"));
    }
    if data.len() > MAX_BUFFER_BYTES {
        return Err(OculaError::MemoryLimitExceeded {
            requested_bytes: data.len() as u64,
            max_bytes: MAX_BUFFER_BYTES as u64,
        });
    }
    Ok(())
}

pub fn probe_memory(data: &[u8]) -> Result<VideoMetadata> {
    check_input_size(data)?;

    let mut out = OculaVideoProbe::default();
    let mut err_buf = [0 as c_char; 256];

    // SAFETY: `data` is a live non-empty slice, `out` and `err_buf` are valid writable stack buffers,
    // and the C shim never retains pointers after returning.
    let rc = unsafe {
        ocula_ff_probe_memory(
            data.as_ptr(),
            data.len(),
            &mut out,
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };

    if rc != OCULA_FF_OK {
        return Err(map_ff_error(
            rc,
            c_buf_to_string(&err_buf),
            out.width,
            out.height,
            DEFAULT_VIDEO_THUMBNAIL_TIMEOUT.as_millis() as u64,
        ));
    }

    ocula_core::validate_dimensions(out.width, out.height)?;

    Ok(VideoMetadata {
        width: out.width,
        height: out.height,
        duration_us: u64::try_from(out.duration_us).ok(),
        frame_rate_num: out.fps_num,
        frame_rate_den: out.fps_den,
        bit_rate: u64::try_from(out.bit_rate).ok(),
        codec: map_codec(out.codec_id),
        codec_name: c_buf_to_string(&out.codec_name),
        container_name: c_buf_to_string(&out.container_name),
    })
}

pub fn probe_stream<S: VideoStreamSource>(
    source: &mut S,
    timeout: Duration,
) -> Result<VideoMetadata> {
    let mut out = OculaVideoProbe::default();
    let mut err_buf = [0 as c_char; 256];
    let timeout_ms = duration_to_timeout_ms(timeout);

    // SAFETY: `source` stays borrowed exclusively for the synchronous duration of `ocula_ff_probe_stream`,
    // and `out`/`err_buf` are valid writable stack buffers.
    let rc = unsafe {
        ocula_ff_probe_stream(
            (source as *mut S).cast::<c_void>(),
            stream_read_trampoline::<S>,
            stream_seek_trampoline::<S>,
            timeout_ms,
            &mut out,
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };

    if rc != OCULA_FF_OK {
        return Err(map_ff_error(
            rc,
            c_buf_to_string(&err_buf),
            out.width,
            out.height,
            u64::from(timeout_ms),
        ));
    }

    probe_to_metadata(&out)
}

pub fn decode_thumbnail_stream<S: VideoStreamSource>(
    source: &mut S,
    options: &VideoThumbnailOptions,
    timeout: Duration,
) -> Result<DecodedFrame> {
    let mut out = OculaBgraFrame::default();
    let mut err_buf = [0 as c_char; 256];
    let max_edge = options.max_edge.unwrap_or(0);
    let seek_percent = u32::from(options.seek_percent.min(100));
    let timeout_ms = duration_to_timeout_ms(timeout);

    // SAFETY: `source` stays borrowed exclusively for the synchronous duration of the call;
    // the C shim enforces `MAX_DIMENSION` and `MAX_BUFFER_BYTES` on decoded pixel buffers only.
    let rc = unsafe {
        ocula_ff_decode_thumbnail_stream(
            (source as *mut S).cast::<c_void>(),
            stream_read_trampoline::<S>,
            stream_seek_trampoline::<S>,
            max_edge,
            seek_percent,
            allowed_codec_mask(),
            MAX_DIMENSION,
            MAX_BUFFER_BYTES as u64,
            timeout_ms,
            &mut out,
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };

    if rc != OCULA_FF_OK {
        // SAFETY: `ocula_ff_free_frame` safely ignores NULL and frees any partial allocation.
        unsafe {
            ocula_ff_free_frame(out.data);
        }
        return Err(map_ff_error(
            rc,
            c_buf_to_string(&err_buf),
            out.width,
            out.height,
            u64::from(timeout_ms),
        ));
    }

    copy_and_free_bgra(out)
}

fn copy_and_free_bgra(out: OculaBgraFrame) -> Result<DecodedFrame> {
    if out.data.is_null() {
        return Err(OculaError::DecodeFailed {
            format: "Video",
            message: "FFmpeg returned null frame buffer".to_string(),
        });
    }

    let expected_len = ocula_core::validate_dimensions(out.width, out.height);
    let copy_result = expected_len.and_then(|len| {
        if out.data_len != len {
            return Err(OculaError::InvalidData(format!(
                "video BGRA8 buffer length mismatch: expected {len}, got {}",
                out.data_len
            )));
        }
        let mut owned = ocula_core::try_alloc_buffer(len)?;
        // SAFETY: `out.data` was allocated by `av_malloc(out.data_len)` in the C shim and `len == out.data_len`.
        let src_slice = unsafe { std::slice::from_raw_parts(out.data, len) };
        owned.copy_from_slice(src_slice);
        DecodedFrame::new_bgra8(out.width, out.height, owned)
    });

    // SAFETY: `out.data` is owned exclusively by this frame struct and has been copied.
    unsafe {
        ocula_ff_free_frame(out.data);
    }

    copy_result
}

pub fn decode_thumbnail_memory(
    data: &[u8],
    options: &VideoThumbnailOptions,
) -> Result<DecodedFrame> {
    check_input_size(data)?;

    let mut out = OculaBgraFrame::default();
    let mut err_buf = [0 as c_char; 256];
    let max_edge = options.max_edge.unwrap_or(0);
    let seek_percent = u32::from(options.seek_percent.min(100));

    // SAFETY: `data` is a live non-empty slice, `out` and `err_buf` are valid writable stack buffers,
    // and the C shim enforces `MAX_DIMENSION` and `MAX_BUFFER_BYTES` before allocating `out.data`.
    let rc = unsafe {
        ocula_ff_decode_thumbnail_memory(
            data.as_ptr(),
            data.len(),
            max_edge,
            seek_percent,
            allowed_codec_mask(),
            MAX_DIMENSION,
            MAX_BUFFER_BYTES as u64,
            &mut out,
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };

    if rc != OCULA_FF_OK {
        // SAFETY: `ocula_ff_free_frame` safely ignores NULL and frees any partial allocation.
        unsafe {
            ocula_ff_free_frame(out.data);
        }
        return Err(map_ff_error(
            rc,
            c_buf_to_string(&err_buf),
            out.width,
            out.height,
            DEFAULT_VIDEO_THUMBNAIL_TIMEOUT.as_millis() as u64,
        ));
    }

    copy_and_free_bgra(out)
}

fn copy_and_free_nv12(raw: OculaNv12Frame) -> Result<Nv12Frame> {
    if raw.data.is_null() {
        return Err(OculaError::DecodeFailed {
            format: "Video",
            message: "FFmpeg returned null NV12 frame buffer".to_string(),
        });
    }

    let copy_result = (|| {
        let mut owned = ocula_core::try_alloc_buffer(raw.data_len)?;
        // SAFETY: `raw.data` was allocated by `av_malloc(raw.data_len)` in the C shim and has exact length `raw.data_len`.
        let src_slice = unsafe { std::slice::from_raw_parts(raw.data, raw.data_len) };
        owned.copy_from_slice(src_slice);
        Nv12Frame::new(
            raw.width,
            raw.height,
            raw.pts_100ns,
            raw.duration_100ns,
            raw.is_keyframe != 0,
            raw.hw_accelerated != 0,
            owned,
        )
    })();

    // SAFETY: `raw.data` is owned exclusively by this frame struct and has now been copied.
    unsafe {
        ocula_ff_free_frame(raw.data);
    }
    copy_result
}

fn probe_to_metadata(out: &OculaVideoProbe) -> Result<VideoMetadata> {
    ocula_core::validate_dimensions(out.width, out.height)?;
    Ok(VideoMetadata {
        width: out.width,
        height: out.height,
        duration_us: u64::try_from(out.duration_us).ok(),
        frame_rate_num: out.fps_num,
        frame_rate_den: out.fps_den,
        bit_rate: u64::try_from(out.bit_rate).ok(),
        codec: map_codec(out.codec_id),
        codec_name: c_buf_to_string(&out.codec_name),
        container_name: c_buf_to_string(&out.container_name),
    })
}

/// Result of submitting a compressed packet to `VideoPacketDecoder`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PacketSendStatus {
    Accepted,
    TryAgain,
}

/// Result of pulling a decoded NV12 frame from `VideoPacketDecoder`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PacketReceiveStatus {
    Frame(Nv12Frame),
    NeedMoreInput,
    Eof,
}

/// Owned FFmpeg LGPL playback session supporting sequential NV12 decode and seeking.
pub struct VideoPlaybackSession {
    raw: *mut OculaVideoSession,
    metadata: VideoMetadata,
    hw_enabled: bool,
}

// SAFETY: `OculaVideoSession` owns all its FFmpeg contexts and copied input buffer exclusively.
unsafe impl Send for VideoPlaybackSession {}

impl Drop for VideoPlaybackSession {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: `self.raw` was created by `ocula_ff_session_open` and is dropped exactly once.
            unsafe {
                ocula_ff_session_close(self.raw);
            }
            self.raw = std::ptr::null_mut();
        }
    }
}

impl VideoPlaybackSession {
    /// Opens an in-memory video stream with optional D3D11VA hardware acceleration and software fallback.
    pub fn open(data: &[u8], enable_hw: bool) -> Result<Self> {
        catch_panic(AssertUnwindSafe(|| {
            check_input_size(data)?;

            let mut session_ptr: *mut OculaVideoSession = std::ptr::null_mut();
            let mut probe = OculaVideoProbe::default();
            let mut hw_enabled: u32 = 0;
            let mut err_buf = [0 as c_char; 256];

            // SAFETY: `data` is copied inside `ocula_ff_session_open`; output pointers are valid stack slots.
            let rc = unsafe {
                ocula_ff_session_open(
                    data.as_ptr(),
                    data.len(),
                    allowed_codec_mask(),
                    MAX_DIMENSION,
                    MAX_BUFFER_BYTES as u64,
                    i32::from(enable_hw),
                    &mut session_ptr,
                    &mut probe,
                    &mut hw_enabled,
                    err_buf.as_mut_ptr(),
                    err_buf.len(),
                )
            };
            if rc != OCULA_FF_OK || session_ptr.is_null() {
                if !session_ptr.is_null() {
                    // SAFETY: Cleans up any partially initialized session pointer.
                    unsafe {
                        ocula_ff_session_close(session_ptr);
                    }
                }
                return Err(map_ff_error(
                    rc,
                    c_buf_to_string(&err_buf),
                    probe.width,
                    probe.height,
                    DEFAULT_VIDEO_OPEN_TIMEOUT.as_millis() as u64,
                ));
            }

            let metadata = match probe_to_metadata(&probe) {
                Ok(meta) => meta,
                Err(err) => {
                    // SAFETY: Release `session_ptr` before returning metadata validation error.
                    unsafe {
                        ocula_ff_session_close(session_ptr);
                    }
                    return Err(err);
                }
            };

            Ok(Self {
                raw: session_ptr,
                metadata,
                hw_enabled: hw_enabled != 0,
            })
        }))
    }

    /// Opens a streaming video session backed by FFmpeg's 256 KiB `AVIOContext` without
    /// buffering the whole container into memory.
    pub fn open_stream(
        source: Box<dyn VideoStreamSource + Send>,
        enable_hw: bool,
        open_timeout: Duration,
    ) -> Result<Self> {
        catch_panic(AssertUnwindSafe(|| {
            let mut session_ptr: *mut OculaVideoSession = std::ptr::null_mut();
            let mut probe = OculaVideoProbe::default();
            let mut hw_enabled: u32 = 0;
            let mut err_buf = [0 as c_char; 256];
            let timeout_ms = duration_to_timeout_ms(open_timeout);

            let raw_source = Box::into_raw(Box::new(OwnedStreamBox(source))).cast::<c_void>();

            // SAFETY: Ownership of `raw_source` transfers unconditionally to `ocula_ff_session_open_stream`,
            // which invokes `owned_stream_drop` either on error exit or inside `ocula_ff_session_close`
            // after closing FFmpeg's `AVIOContext`.
            let rc = unsafe {
                ocula_ff_session_open_stream(
                    raw_source,
                    owned_stream_read,
                    owned_stream_seek,
                    owned_stream_drop,
                    allowed_codec_mask(),
                    MAX_DIMENSION,
                    MAX_BUFFER_BYTES as u64,
                    i32::from(enable_hw),
                    timeout_ms,
                    &mut session_ptr,
                    &mut probe,
                    &mut hw_enabled,
                    err_buf.as_mut_ptr(),
                    err_buf.len(),
                )
            };
            if rc != OCULA_FF_OK || session_ptr.is_null() {
                if !session_ptr.is_null() {
                    // SAFETY: Cleans up any partially initialized session pointer.
                    unsafe {
                        ocula_ff_session_close(session_ptr);
                    }
                }
                return Err(map_ff_error(
                    rc,
                    c_buf_to_string(&err_buf),
                    probe.width,
                    probe.height,
                    u64::from(timeout_ms),
                ));
            }

            let metadata = match probe_to_metadata(&probe) {
                Ok(meta) => meta,
                Err(err) => {
                    // SAFETY: Release `session_ptr` (and owned stream bridge) before returning error.
                    unsafe {
                        ocula_ff_session_close(session_ptr);
                    }
                    return Err(err);
                }
            };

            Ok(Self {
                raw: session_ptr,
                metadata,
                hw_enabled: hw_enabled != 0,
            })
        }))
    }

    pub fn metadata(&self) -> &VideoMetadata {
        &self.metadata
    }

    pub fn hw_accelerated(&self) -> bool {
        self.hw_enabled
    }

    /// Seeks backward to the nearest keyframe at or before `position_100ns` (100-ns ticks).
    pub fn seek(&mut self, position_100ns: i64) -> Result<()> {
        catch_panic(AssertUnwindSafe(|| {
            let mut err_buf = [0 as c_char; 256];
            // SAFETY: `self.raw` is a live `OculaVideoSession` owned by `self`.
            let rc = unsafe {
                ocula_ff_session_seek(
                    self.raw,
                    position_100ns,
                    err_buf.as_mut_ptr(),
                    err_buf.len(),
                )
            };
            if rc != OCULA_FF_OK {
                return Err(map_ff_error(
                    rc,
                    c_buf_to_string(&err_buf),
                    0,
                    0,
                    DEFAULT_VIDEO_OPEN_TIMEOUT.as_millis() as u64,
                ));
            }
            Ok(())
        }))
    }

    /// Decodes and returns the next NV12 frame, or `Ok(None)` at end of stream.
    pub fn next_nv12_frame(&mut self) -> Result<Option<Nv12Frame>> {
        catch_panic(AssertUnwindSafe(|| {
            let mut raw = OculaNv12Frame::default();
            let mut err_buf = [0 as c_char; 256];
            // SAFETY: `self.raw` is a live `OculaVideoSession` and `raw`/`err_buf` are valid writable stack slots.
            let rc = unsafe {
                ocula_ff_session_read_nv12(self.raw, &mut raw, err_buf.as_mut_ptr(), err_buf.len())
            };
            if rc == OCULA_FF_EOF {
                return Ok(None);
            }
            if rc != OCULA_FF_OK {
                // SAFETY: `ocula_ff_free_frame` safely ignores NULL.
                unsafe {
                    ocula_ff_free_frame(raw.data);
                }
                return Err(map_ff_error(
                    rc,
                    c_buf_to_string(&err_buf),
                    raw.width,
                    raw.height,
                    DEFAULT_VIDEO_OPEN_TIMEOUT.as_millis() as u64,
                ));
            }
            copy_and_free_nv12(raw).map(Some)
        }))
    }
}

/// Owned FFmpeg LGPL packet decoder used as the backend for `IMFTransform`.
pub struct VideoPacketDecoder {
    raw: *mut OculaPacketDecoder,
    hw_enabled: bool,
}

// SAFETY: `OculaPacketDecoder` owns all its FFmpeg contexts and extradata copy exclusively.
unsafe impl Send for VideoPacketDecoder {}

impl Drop for VideoPacketDecoder {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            // SAFETY: `self.raw` was created by `ocula_ff_pktdec_open` and is dropped exactly once.
            unsafe {
                ocula_ff_pktdec_close(self.raw);
            }
            self.raw = std::ptr::null_mut();
        }
    }
}

impl VideoPacketDecoder {
    /// Opens a packet-level video decoder with optional D3D11VA hardware acceleration and software fallback.
    pub fn open(
        codec: VideoCodec,
        width: u32,
        height: u32,
        extradata: &[u8],
        enable_hw: bool,
    ) -> Result<Self> {
        catch_panic(AssertUnwindSafe(|| {
            let codec_kind = codec_to_kind(codec).ok_or(OculaError::UnsupportedFormat)?;
            let mut dec_ptr: *mut OculaPacketDecoder = std::ptr::null_mut();
            let mut hw_enabled: u32 = 0;
            let mut err_buf = [0 as c_char; 256];
            let ed_ptr = if extradata.is_empty() {
                std::ptr::null()
            } else {
                extradata.as_ptr()
            };

            // SAFETY: `extradata` is copied inside `ocula_ff_pktdec_open`; output pointers are valid stack slots.
            let rc = unsafe {
                ocula_ff_pktdec_open(
                    codec_kind,
                    width,
                    height,
                    ed_ptr,
                    extradata.len(),
                    allowed_codec_mask(),
                    MAX_DIMENSION,
                    MAX_BUFFER_BYTES as u64,
                    i32::from(enable_hw),
                    &mut dec_ptr,
                    &mut hw_enabled,
                    err_buf.as_mut_ptr(),
                    err_buf.len(),
                )
            };
            if rc != OCULA_FF_OK || dec_ptr.is_null() {
                if !dec_ptr.is_null() {
                    // SAFETY: Cleans up any partially initialized decoder pointer.
                    unsafe {
                        ocula_ff_pktdec_close(dec_ptr);
                    }
                }
                return Err(map_ff_error(
                    rc,
                    c_buf_to_string(&err_buf),
                    width,
                    height,
                    DEFAULT_VIDEO_OPEN_TIMEOUT.as_millis() as u64,
                ));
            }

            Ok(Self {
                raw: dec_ptr,
                hw_enabled: hw_enabled != 0,
            })
        }))
    }

    pub fn hw_accelerated(&self) -> bool {
        self.hw_enabled
    }

    pub fn send_packet(&mut self, packet: &CompressedVideoPacket) -> Result<PacketSendStatus> {
        catch_panic(AssertUnwindSafe(|| {
            let mut err_buf = [0 as c_char; 256];
            // SAFETY: `self.raw` is live and `packet.data` is borrowed only for the duration of the call.
            let rc = unsafe {
                ocula_ff_pktdec_send(
                    self.raw,
                    packet.data.as_ptr(),
                    packet.data.len(),
                    packet.pts_100ns,
                    packet.duration_100ns,
                    u32::from(packet.is_keyframe),
                    err_buf.as_mut_ptr(),
                    err_buf.len(),
                )
            };
            match rc {
                OCULA_FF_OK => Ok(PacketSendStatus::Accepted),
                OCULA_FF_AGAIN => Ok(PacketSendStatus::TryAgain),
                _ => Err(map_ff_error(
                    rc,
                    c_buf_to_string(&err_buf),
                    0,
                    0,
                    DEFAULT_VIDEO_OPEN_TIMEOUT.as_millis() as u64,
                )),
            }
        }))
    }

    pub fn send_drain(&mut self) -> Result<()> {
        catch_panic(AssertUnwindSafe(|| {
            let mut err_buf = [0 as c_char; 256];
            // SAFETY: Passing NULL data and 0 length signals decoder drain (`avcodec_send_packet(ctx, NULL)`).
            let rc = unsafe {
                ocula_ff_pktdec_send(
                    self.raw,
                    std::ptr::null(),
                    0,
                    0,
                    0,
                    0,
                    err_buf.as_mut_ptr(),
                    err_buf.len(),
                )
            };
            if rc == OCULA_FF_OK || rc == OCULA_FF_EOF || rc == OCULA_FF_AGAIN {
                Ok(())
            } else {
                Err(map_ff_error(
                    rc,
                    c_buf_to_string(&err_buf),
                    0,
                    0,
                    DEFAULT_VIDEO_OPEN_TIMEOUT.as_millis() as u64,
                ))
            }
        }))
    }

    pub fn receive_nv12_frame(&mut self) -> Result<PacketReceiveStatus> {
        catch_panic(AssertUnwindSafe(|| {
            let mut raw = OculaNv12Frame::default();
            let mut err_buf = [0 as c_char; 256];
            // SAFETY: `self.raw` is live and output stack buffers are valid.
            let rc = unsafe {
                ocula_ff_pktdec_receive_nv12(
                    self.raw,
                    &mut raw,
                    err_buf.as_mut_ptr(),
                    err_buf.len(),
                )
            };
            match rc {
                OCULA_FF_OK => copy_and_free_nv12(raw).map(PacketReceiveStatus::Frame),
                OCULA_FF_AGAIN => Ok(PacketReceiveStatus::NeedMoreInput),
                OCULA_FF_EOF => Ok(PacketReceiveStatus::Eof),
                _ => {
                    // SAFETY: `ocula_ff_free_frame` safely ignores NULL.
                    unsafe {
                        ocula_ff_free_frame(raw.data);
                    }
                    Err(map_ff_error(
                        rc,
                        c_buf_to_string(&err_buf),
                        raw.width,
                        raw.height,
                        DEFAULT_VIDEO_OPEN_TIMEOUT.as_millis() as u64,
                    ))
                }
            }
        }))
    }

    pub fn flush(&mut self) {
        let _ = catch_unwind(AssertUnwindSafe(|| {
            // SAFETY: `self.raw` is a live `OculaPacketDecoder`.
            unsafe {
                ocula_ff_pktdec_flush(self.raw);
            }
        }));
    }
}

/// Demuxes up to `max_packets` compressed video packets and codec extradata from an in-memory container.
pub fn demux_video_packets(data: &[u8], max_packets: u32) -> Result<DemuxedVideoStream> {
    check_input_size(data)?;
    if max_packets == 0 {
        return Err(OculaError::InvalidHeader(
            "demux max_packets must be greater than zero",
        ));
    }

    let mut probe = OculaVideoProbe::default();
    let mut extradata_ptr: *mut u8 = std::ptr::null_mut();
    let mut extradata_len: usize = 0;
    let mut packets_ptr: *mut OculaDemuxPacket = std::ptr::null_mut();
    let mut packet_count: usize = 0;
    let mut err_buf = [0 as c_char; 256];

    // SAFETY: `data` is live for the call; output pointers are valid stack locations and safety limits are forwarded.
    let rc = unsafe {
        ocula_ff_demux_packets_memory(
            data.as_ptr(),
            data.len(),
            max_packets,
            allowed_codec_mask(),
            MAX_DIMENSION,
            MAX_BUFFER_BYTES as u64,
            &mut probe,
            &mut extradata_ptr,
            &mut extradata_len,
            &mut packets_ptr,
            &mut packet_count,
            err_buf.as_mut_ptr(),
            err_buf.len(),
        )
    };

    if rc != OCULA_FF_OK {
        // SAFETY: Safely frees any partial allocations returned by the C shim.
        unsafe {
            ocula_ff_free_demux(extradata_ptr, packets_ptr, packet_count);
        }
        return Err(map_ff_error(
            rc,
            c_buf_to_string(&err_buf),
            probe.width,
            probe.height,
            DEFAULT_VIDEO_OPEN_TIMEOUT.as_millis() as u64,
        ));
    }

    let result = (|| {
        let metadata = probe_to_metadata(&probe)?;
        let extradata = if !extradata_ptr.is_null() && extradata_len > 0 {
            let mut buf = ocula_core::try_alloc_buffer(extradata_len)?;
            // SAFETY: `extradata_ptr` holds `extradata_len` bytes allocated by `av_malloc`.
            let src = unsafe { std::slice::from_raw_parts(extradata_ptr, extradata_len) };
            buf.copy_from_slice(src);
            buf
        } else {
            Vec::new()
        };

        let mut packets = Vec::with_capacity(packet_count);
        if !packets_ptr.is_null() && packet_count > 0 {
            // SAFETY: `packets_ptr` holds `packet_count` initialized `OculaDemuxPacket` entries.
            let raw_packets = unsafe { std::slice::from_raw_parts(packets_ptr, packet_count) };
            for raw_pkt in raw_packets {
                if raw_pkt.data.is_null() || raw_pkt.data_len == 0 {
                    continue;
                }
                let mut payload = ocula_core::try_alloc_buffer(raw_pkt.data_len)?;
                // SAFETY: `raw_pkt.data` holds `raw_pkt.data_len` bytes allocated by `av_malloc`.
                let src = unsafe { std::slice::from_raw_parts(raw_pkt.data, raw_pkt.data_len) };
                payload.copy_from_slice(src);
                packets.push(CompressedVideoPacket {
                    data: payload,
                    pts_100ns: raw_pkt.pts_100ns,
                    duration_100ns: raw_pkt.duration_100ns,
                    is_keyframe: raw_pkt.is_keyframe != 0,
                });
            }
        }

        Ok(DemuxedVideoStream {
            metadata,
            extradata,
            packets,
        })
    })();

    // SAFETY: All payloads have been copied; release C-owned allocations once.
    unsafe {
        ocula_ff_free_demux(extradata_ptr, packets_ptr, packet_count);
    }

    result
}
