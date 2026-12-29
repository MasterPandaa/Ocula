use ocula_core::OculaError;
use windows::core::{Error, HRESULT};
use windows::Win32::Foundation::{
    E_FAIL, E_OUTOFMEMORY, WINCODEC_ERR_BADHEADER, WINCODEC_ERR_BADIMAGE,
    WINCODEC_ERR_COMPONENTNOTFOUND, WINCODEC_ERR_STREAMREAD,
};

const HR_ERROR_TIMEOUT: HRESULT = HRESULT(0x8007_05B4u32 as i32);

/// Maps internal [`OculaError`] values to appropriate WIC HRESULTs.
pub fn ocula_err_to_wic(err: &OculaError) -> Error {
    match err {
        OculaError::UnsupportedFormat => Error::from(WINCODEC_ERR_COMPONENTNOTFOUND),
        OculaError::InvalidHeader(_) => Error::from(WINCODEC_ERR_BADHEADER),
        OculaError::InvalidData(_)
        | OculaError::ZeroDimensions { .. }
        | OculaError::DimensionsExceeded { .. }
        | OculaError::DecodeFailed { .. } => Error::from(WINCODEC_ERR_BADIMAGE),
        OculaError::MemoryLimitExceeded { .. } | OculaError::AllocationFailed { .. } => {
            Error::from(E_OUTOFMEMORY)
        }
        OculaError::Io(_) => Error::from(WINCODEC_ERR_STREAMREAD),
        OculaError::Timeout { .. } => Error::from(HR_ERROR_TIMEOUT),
        OculaError::InternalPanic => Error::from(E_FAIL),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ocula_core::{
        decode_with_timeout, DecodeOptions, DecodedFrame, ExifOrientation, ImageDecoder,
        ImageFormat, ImageInfo,
    };
    use std::time::{Duration, Instant};

    struct SlowImageStub;

    impl ImageDecoder for SlowImageStub {
        fn format(&self) -> ImageFormat {
            ImageFormat::WebP
        }

        fn can_decode(&self, _header: &[u8]) -> bool {
            true
        }

        fn probe(&self, _data: &[u8]) -> ocula_core::Result<ImageInfo> {
            Ok(ImageInfo {
                format: ImageFormat::WebP,
                width: 1,
                height: 1,
                has_alpha: true,
                orientation: ExifOrientation::Normal,
            })
        }

        fn decode(
            &self,
            _data: &[u8],
            _options: &DecodeOptions,
        ) -> ocula_core::Result<DecodedFrame> {
            std::thread::sleep(Duration::from_millis(400));
            DecodedFrame::new_bgra8(1, 1, vec![0, 0, 0, 255])
        }
    }

    #[test]
    fn slow_decoder_timeout_maps_to_hresult_error() {
        let start = Instant::now();
        let err = decode_with_timeout(
            SlowImageStub,
            vec![0u8; 8],
            DecodeOptions::default(),
            Duration::from_millis(50),
        )
        .unwrap_err();
        let hr = ocula_err_to_wic(&err);
        assert_eq!(hr.code(), HR_ERROR_TIMEOUT);
        assert!(hr.code().is_err());
        assert!(start.elapsed() < Duration::from_millis(250));
    }
}
