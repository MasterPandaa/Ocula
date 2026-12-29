use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::Mutex;

use ocula_core::{
    sniff_format, sniff_video_container, DEFAULT_IMAGE_THUMBNAIL_TIMEOUT,
    DEFAULT_VIDEO_THUMBNAIL_TIMEOUT,
};
use ocula_decoders_video::FfmpegVideoDecoder;
use windows::core::{implement, Error, Result};
use windows::Win32::Foundation::{
    E_FAIL, E_INVALIDARG, E_POINTER, E_UNEXPECTED, PROPERTYKEY, STG_E_ACCESSDENIED,
};
use windows::Win32::Storage::EnhancedStorage::{
    PKEY_Image_Dimensions, PKEY_Image_HorizontalSize, PKEY_Image_VerticalSize, PKEY_Media_Duration,
    PKEY_Photo_CameraManufacturer, PKEY_Photo_CameraModel, PKEY_Video_Compression,
    PKEY_Video_EncodingBitrate, PKEY_Video_FrameHeight, PKEY_Video_FrameRate,
    PKEY_Video_FrameWidth,
};
use windows::Win32::System::Com::IStream;
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::UI::Shell::PropertiesSystem::{
    IInitializeWithStream_Impl, IPropertyStore, IPropertyStore_Impl,
};

use crate::stream::{read_istream_prefix, read_istream_streaming, IStreamVideoSource};
use crate::{debug_log, decrement_active_objects, increment_active_objects, ocula_err_to_shell_hr};

const PROP_SNIFF_LEN: usize = 65_536;

#[derive(Debug, Clone)]
enum PropValue {
    U32(u32),
    U64(u64),
    Str(String),
}

impl PropValue {
    fn to_propvariant(&self) -> PROPVARIANT {
        match self {
            Self::U32(v) => PROPVARIANT::from(*v),
            Self::U64(v) => PROPVARIANT::from(*v),
            Self::Str(s) => PROPVARIANT::from(s.as_str()),
        }
    }
}

#[implement(
    windows::Win32::UI::Shell::PropertiesSystem::IInitializeWithStream,
    IPropertyStore
)]
pub struct OculaPropertyStore {
    props: Mutex<Vec<(PROPERTYKEY, PropValue)>>,
}

impl Default for OculaPropertyStore {
    fn default() -> Self {
        increment_active_objects();
        Self {
            props: Mutex::new(Vec::new()),
        }
    }
}

impl Drop for OculaPropertyStore {
    fn drop(&mut self) {
        decrement_active_objects();
    }
}

impl OculaPropertyStore {
    fn extract_properties_from_stream(
        stream: &IStream,
    ) -> ocula_core::Result<Vec<(PROPERTYKEY, PropValue)>> {
        let header = read_istream_prefix(stream, PROP_SNIFF_LEN)?;
        let mut out = Vec::new();

        if sniff_format(&header).is_some() {
            let bytes = read_istream_streaming(stream)?;
            let (info, camera) =
                crate::image_bridge::probe_image_via_wic(&bytes, DEFAULT_IMAGE_THUMBNAIL_TIMEOUT)?;
            out.push((PKEY_Image_HorizontalSize, PropValue::U32(info.width)));
            out.push((PKEY_Image_VerticalSize, PropValue::U32(info.height)));
            out.push((
                PKEY_Image_Dimensions,
                PropValue::Str(format!("{} x {}", info.width, info.height)),
            ));
            if let Some(cam) = camera {
                if let Some(make) = cam.make {
                    out.push((PKEY_Photo_CameraManufacturer, PropValue::Str(make)));
                }
                if let Some(model) = cam.model {
                    out.push((PKEY_Photo_CameraModel, PropValue::Str(model)));
                }
            }
            return Ok(out);
        }

        if sniff_video_container(&header) {
            let mut src = IStreamVideoSource::new(stream);
            let meta =
                FfmpegVideoDecoder.probe_stream(&mut src, DEFAULT_VIDEO_THUMBNAIL_TIMEOUT)?;
            out.push((PKEY_Video_FrameWidth, PropValue::U32(meta.width)));
            out.push((PKEY_Video_FrameHeight, PropValue::U32(meta.height)));
            if let Some(fps_mhz) = meta.frame_rate_millihz() {
                out.push((PKEY_Video_FrameRate, PropValue::U32(fps_mhz)));
            }
            if let Some(bit_rate) = meta.bit_rate.and_then(|b| u32::try_from(b).ok()) {
                out.push((PKEY_Video_EncodingBitrate, PropValue::U32(bit_rate)));
            }
            if let Some(duration_100ns) = meta.duration_100ns() {
                out.push((PKEY_Media_Duration, PropValue::U64(duration_100ns)));
            }
            let codec_label = if meta.codec == ocula_core::VideoCodec::Other {
                meta.codec_name
            } else {
                meta.codec.name().to_string()
            };
            out.push((PKEY_Video_Compression, PropValue::Str(codec_label)));
            return Ok(out);
        }

        Err(ocula_core::OculaError::UnsupportedFormat)
    }
}

impl IInitializeWithStream_Impl for OculaPropertyStore_Impl {
    fn Initialize(&self, pstream: windows::core::Ref<IStream>, _grfmode: u32) -> Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let stream = pstream.as_ref().ok_or_else(|| Error::from(E_POINTER))?;
            let props =
                OculaPropertyStore::extract_properties_from_stream(stream).map_err(|err| {
                    debug_log(&format!(
                        "OculaPropertyStore::Initialize probe failed: {err}"
                    ));
                    ocula_err_to_shell_hr(&err)
                })?;
            let mut guard = self.props.lock().map_err(|_| Error::from(E_UNEXPECTED))?;
            *guard = props;
            Ok(())
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaPropertyStore::Initialize");
                Err(Error::from(E_FAIL))
            }
        }
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IPropertyStore_Impl for OculaPropertyStore_Impl {
    fn GetCount(&self) -> Result<u32> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            let guard = self.props.lock().map_err(|_| Error::from(E_UNEXPECTED))?;
            u32::try_from(guard.len()).map_err(|_| Error::from(E_FAIL))
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaPropertyStore::GetCount");
                Err(Error::from(E_FAIL))
            }
        }
    }

    fn GetAt(&self, iprop: u32, pkey: *mut PROPERTYKEY) -> Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if pkey.is_null() {
                return Err(Error::from(E_POINTER));
            }
            let guard = self.props.lock().map_err(|_| Error::from(E_UNEXPECTED))?;
            let (key, _) = guard
                .get(iprop as usize)
                .ok_or_else(|| Error::from(E_INVALIDARG))?;
            // SAFETY: `pkey` was validated non-null above.
            unsafe {
                *pkey = *key;
            }
            Ok(())
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaPropertyStore::GetAt");
                Err(Error::from(E_FAIL))
            }
        }
    }

    fn GetValue(&self, key: *const PROPERTYKEY) -> Result<PROPVARIANT> {
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            if key.is_null() {
                return Err(Error::from(E_POINTER));
            }
            // SAFETY: `key` was validated non-null above.
            let target_key = unsafe { *key };
            let guard = self.props.lock().map_err(|_| Error::from(E_UNEXPECTED))?;
            if let Some((_, val)) = guard.iter().find(|(k, _)| *k == target_key) {
                Ok(val.to_propvariant())
            } else {
                Ok(PROPVARIANT::default())
            }
        }));

        match outcome {
            Ok(res) => res,
            Err(_) => {
                debug_log("caught panic in OculaPropertyStore::GetValue");
                Err(Error::from(E_FAIL))
            }
        }
    }

    fn SetValue(&self, _key: *const PROPERTYKEY, _propvar: *const PROPVARIANT) -> Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| Err(Error::from(STG_E_ACCESSDENIED))));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }

    fn Commit(&self) -> Result<()> {
        let outcome = catch_unwind(AssertUnwindSafe(|| Err(Error::from(STG_E_ACCESSDENIED))));
        outcome.unwrap_or_else(|_| Err(Error::from(E_FAIL)))
    }
}
