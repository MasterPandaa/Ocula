use ocula_core::{Nv12Frame, VideoCodec};
use windows::core::{Error, GUID};
use windows::Win32::Foundation::{E_INVALIDARG, E_OUTOFMEMORY};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaType, IMFSample, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFMediaType_Video, MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC,
    MFVideoFormat_MPEG2, MFVideoFormat_NV12, MFVideoFormat_VP90, MFVideoInterlace_Progressive,
    MF_MT_ALL_SAMPLES_INDEPENDENT, MF_MT_DEFAULT_STRIDE, MF_MT_FIXED_SIZE_SAMPLES,
    MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_SAMPLE_SIZE,
    MF_MT_SUBTYPE, MF_MT_USER_DATA,
};

/// Builds a standard Media Foundation FourCC subtype GUID (`{xxxxxxxx-0000-0010-8000-00AA00389B71}`).
pub const fn mf_fourcc_guid(fourcc: [u8; 4]) -> GUID {
    let data1 = u32::from_le_bytes(fourcc);
    GUID::from_values(
        data1,
        0x0000,
        0x0010,
        [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
    )
}

pub const MF_SUBTYPE_FLV1: GUID = mf_fourcc_guid(*b"FLV1");
pub const MF_SUBTYPE_VP6F: GUID = mf_fourcc_guid(*b"VP6F");
pub const MF_SUBTYPE_PRORES_APCN: GUID = mf_fourcc_guid(*b"apcn");
pub const MF_SUBTYPE_PRORES_APCH: GUID = mf_fourcc_guid(*b"apch");
pub const MF_SUBTYPE_PRORES_AP4H: GUID = mf_fourcc_guid(*b"ap4h");
pub const MF_SUBTYPE_PRORES_APCS: GUID = mf_fourcc_guid(*b"apcs");
pub const MF_SUBTYPE_PRORES_APCO: GUID = mf_fourcc_guid(*b"apco");
pub const MF_SUBTYPE_PRORES_AP4X: GUID = mf_fourcc_guid(*b"ap4x");
pub const MF_SUBTYPE_DNXHD: GUID = mf_fourcc_guid(*b"AVdn");
pub const MF_SUBTYPE_RV30: GUID = mf_fourcc_guid(*b"RV30");
pub const MF_SUBTYPE_RV40: GUID = mf_fourcc_guid(*b"RV40");
pub const MF_SUBTYPE_THEORA: GUID = mf_fourcc_guid(*b"THEO");

const SUPPORTED_INPUT_SUBTYPES: [GUID; 17] = [
    MFVideoFormat_HEVC,
    MFVideoFormat_AV1,
    MFVideoFormat_VP90,
    MFVideoFormat_MPEG2,
    MFVideoFormat_H264,
    MF_SUBTYPE_FLV1,
    MF_SUBTYPE_VP6F,
    MF_SUBTYPE_PRORES_APCN,
    MF_SUBTYPE_PRORES_APCH,
    MF_SUBTYPE_PRORES_AP4H,
    MF_SUBTYPE_PRORES_APCS,
    MF_SUBTYPE_PRORES_APCO,
    MF_SUBTYPE_PRORES_AP4X,
    MF_SUBTYPE_DNXHD,
    MF_SUBTYPE_RV30,
    MF_SUBTYPE_RV40,
    MF_SUBTYPE_THEORA,
];

pub fn supported_input_subtypes() -> &'static [GUID] {
    &SUPPORTED_INPUT_SUBTYPES
}

pub fn codec_from_subtype(subtype: GUID) -> Option<VideoCodec> {
    if subtype == MFVideoFormat_HEVC {
        Some(VideoCodec::Hevc)
    } else if subtype == MFVideoFormat_AV1 {
        Some(VideoCodec::Av1)
    } else if subtype == MFVideoFormat_VP90 {
        Some(VideoCodec::Vp9)
    } else if subtype == MFVideoFormat_MPEG2 {
        Some(VideoCodec::Mpeg2)
    } else if subtype == MFVideoFormat_H264 {
        Some(VideoCodec::H264)
    } else if subtype == MF_SUBTYPE_FLV1 {
        Some(VideoCodec::Flv1)
    } else if subtype == MF_SUBTYPE_VP6F {
        Some(VideoCodec::Vp6)
    } else if subtype == MF_SUBTYPE_PRORES_APCN
        || subtype == MF_SUBTYPE_PRORES_APCH
        || subtype == MF_SUBTYPE_PRORES_AP4H
        || subtype == MF_SUBTYPE_PRORES_APCS
        || subtype == MF_SUBTYPE_PRORES_APCO
        || subtype == MF_SUBTYPE_PRORES_AP4X
    {
        Some(VideoCodec::ProRes)
    } else if subtype == MF_SUBTYPE_DNXHD {
        Some(VideoCodec::Dnxhd)
    } else if subtype == MF_SUBTYPE_RV30 || subtype == MF_SUBTYPE_RV40 {
        Some(VideoCodec::RealVideo)
    } else if subtype == MF_SUBTYPE_THEORA {
        Some(VideoCodec::Theora)
    } else {
        None
    }
}

pub fn subtype_for_codec(codec: VideoCodec) -> GUID {
    match codec {
        VideoCodec::Hevc => MFVideoFormat_HEVC,
        VideoCodec::Av1 => MFVideoFormat_AV1,
        VideoCodec::Vp9 => MFVideoFormat_VP90,
        VideoCodec::Mpeg2 => MFVideoFormat_MPEG2,
        VideoCodec::H264 => MFVideoFormat_H264,
        VideoCodec::Flv1 => MF_SUBTYPE_FLV1,
        VideoCodec::Vp6 => MF_SUBTYPE_VP6F,
        VideoCodec::ProRes => MF_SUBTYPE_PRORES_APCN,
        VideoCodec::Dnxhd => MF_SUBTYPE_DNXHD,
        VideoCodec::RealVideo => MF_SUBTYPE_RV40,
        VideoCodec::Theora => MF_SUBTYPE_THEORA,
        VideoCodec::Other => GUID::zeroed(),
    }
}

pub fn pack_attribute_ratio(high: u32, low: u32) -> u64 {
    (u64::from(high) << 32) | u64::from(low)
}

pub fn unpack_attribute_ratio(packed: u64) -> (u32, u32) {
    ((packed >> 32) as u32, (packed & 0xFFFF_FFFF) as u32)
}

pub fn round_up_even(dim: u32) -> u32 {
    let rounded = (dim.saturating_add(1)) & !1u32;
    rounded.max(2)
}

pub fn nv12_sample_size(width: u32, height: u32) -> Option<u32> {
    let w = round_up_even(width);
    let h = round_up_even(height);
    let pixels = u64::from(w).checked_mul(u64::from(h))?;
    let bytes = pixels.checked_mul(3)? / 2;
    u32::try_from(bytes).ok()
}

/// Creates a progressive NV12 video `IMFMediaType` describing decoded frame output.
pub fn build_nv12_media_type(
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
) -> windows::core::Result<IMFMediaType> {
    let even_w = round_up_even(width);
    let even_h = round_up_even(height);
    let sample_size = nv12_sample_size(even_w, even_h).ok_or_else(|| Error::from(E_INVALIDARG))?;
    let (num, den) = if fps_num > 0 && fps_den > 0 {
        (fps_num, fps_den)
    } else {
        (30, 1)
    };

    // SAFETY: Standard Media Foundation factory and attribute setter calls on a newly created media type.
    unsafe {
        let mt = MFCreateMediaType()?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        mt.SetUINT64(&MF_MT_FRAME_SIZE, pack_attribute_ratio(even_w, even_h))?;
        mt.SetUINT64(&MF_MT_FRAME_RATE, pack_attribute_ratio(num, den))?;
        mt.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        mt.SetUINT32(&MF_MT_DEFAULT_STRIDE, even_w)?;
        mt.SetUINT32(&MF_MT_FIXED_SIZE_SAMPLES, 1)?;
        mt.SetUINT32(&MF_MT_ALL_SAMPLES_INDEPENDENT, 1)?;
        mt.SetUINT32(&MF_MT_SAMPLE_SIZE, sample_size)?;
        Ok(mt)
    }
}

/// Creates a compressed video `IMFMediaType` with optional codec extradata in `MF_MT_USER_DATA`.
pub fn build_compressed_media_type(
    subtype: GUID,
    width: u32,
    height: u32,
    fps_num: u32,
    fps_den: u32,
    extradata: &[u8],
) -> windows::core::Result<IMFMediaType> {
    // SAFETY: Standard Media Foundation factory and attribute setter calls on a newly created media type.
    unsafe {
        let mt = MFCreateMediaType()?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        mt.SetGUID(&MF_MT_SUBTYPE, &subtype)?;
        if width > 0 && height > 0 {
            mt.SetUINT64(&MF_MT_FRAME_SIZE, pack_attribute_ratio(width, height))?;
        }
        if fps_num > 0 && fps_den > 0 {
            mt.SetUINT64(&MF_MT_FRAME_RATE, pack_attribute_ratio(fps_num, fps_den))?;
        }
        if !extradata.is_empty() {
            mt.SetBlob(&MF_MT_USER_DATA, extradata)?;
        }
        Ok(mt)
    }
}

/// Copies an `Nv12Frame` into a newly allocated Media Foundation `IMFSample`.
pub fn create_nv12_sample(frame: &Nv12Frame) -> windows::core::Result<IMFSample> {
    let byte_len = u32::try_from(frame.byte_len()).map_err(|_| Error::from(E_OUTOFMEMORY))?;
    // SAFETY: Standard Media Foundation factories for a new sample and memory buffer.
    let (sample, buffer) = unsafe { (MFCreateSample()?, MFCreateMemoryBuffer(byte_len)?) };

    let mut ptr: *mut u8 = std::ptr::null_mut();
    let mut max_len: u32 = 0;
    // SAFETY: `buffer` is a valid newly created `IMFMediaBuffer` and output pointers are valid stack slots.
    unsafe { buffer.Lock(&mut ptr, Some(&mut max_len), None)? };
    if ptr.is_null() || (max_len as usize) < frame.byte_len() {
        // SAFETY: Matches the successful `Lock` call above.
        unsafe {
            let _ = buffer.Unlock();
        }
        return Err(Error::from(E_OUTOFMEMORY));
    }
    // SAFETY: `ptr` is valid for `max_len >= frame.byte_len()` bytes until `Unlock`.
    unsafe {
        std::slice::from_raw_parts_mut(ptr, frame.byte_len()).copy_from_slice(frame.as_bytes());
        buffer.Unlock()?;
        buffer.SetCurrentLength(byte_len)?;
        sample.AddBuffer(&buffer)?;
        sample.SetSampleTime(frame.pts_100ns())?;
        sample.SetSampleDuration(frame.duration_100ns())?;
    }
    Ok(sample)
}
