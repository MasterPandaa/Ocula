use crate::error::{OculaError, Result};
use crate::limits::{try_alloc_buffer, validate_dimensions, validate_dimensions_with_bpp};

/// Pixel memory layout of a decoded image frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Bgra8,
}

/// Decoded BGRA8 frame preserving the invariant `data.len() == stride * height`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedFrame {
    width: u32,
    height: u32,
    stride: u32,
    data: Vec<u8>,
}

impl DecodedFrame {
    /// Constructs a validated BGRA8 frame from an owned buffer.
    pub fn new_bgra8(width: u32, height: u32, data: Vec<u8>) -> Result<Self> {
        let expected_len = validate_dimensions(width, height)?;
        if data.len() != expected_len {
            return Err(OculaError::InvalidData(format!(
                "BGRA8 buffer length mismatch: expected {expected_len}, got {}",
                data.len()
            )));
        }
        let stride = width.checked_mul(4).ok_or(OculaError::DimensionsExceeded {
            width,
            height,
            max_dimension: crate::limits::MAX_DIMENSION,
        })?;
        Ok(Self {
            width,
            height,
            stride,
            data,
        })
    }

    /// Converts an owned straight RGBA8 buffer to BGRA8 in-place.
    pub fn from_rgba8(width: u32, height: u32, mut rgba: Vec<u8>) -> Result<Self> {
        let expected_len = validate_dimensions(width, height)?;
        if rgba.len() != expected_len {
            return Err(OculaError::InvalidData(format!(
                "RGBA8 buffer length mismatch: expected {expected_len}, got {}",
                rgba.len()
            )));
        }
        for pixel in rgba.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        Self::new_bgra8(width, height, rgba)
    }

    /// Converts an opaque RGB8 slice into a newly allocated BGRA8 frame (alpha = 255).
    pub fn from_rgb8(width: u32, height: u32, rgb: &[u8]) -> Result<Self> {
        let rgb_len = validate_dimensions_with_bpp(width, height, 3)?;
        if rgb.len() != rgb_len {
            return Err(OculaError::InvalidData(format!(
                "RGB8 buffer length mismatch: expected {rgb_len}, got {}",
                rgb.len()
            )));
        }
        let bgra_len = validate_dimensions(width, height)?;
        let mut bgra = try_alloc_buffer(bgra_len)?;
        for ([r, g, b], [out_b, out_g, out_r, out_a]) in rgb
            .as_chunks::<3>()
            .0
            .iter()
            .zip(bgra.as_chunks_mut::<4>().0)
        {
            *out_b = *b;
            *out_g = *g;
            *out_r = *r;
            *out_a = 255;
        }
        Self::new_bgra8(width, height, bgra)
    }

    /// Converts a premultiplied RGBA8 slice (e.g., from `tiny-skia`) to straight BGRA8.
    pub fn from_premultiplied_rgba8(width: u32, height: u32, premul_rgba: &[u8]) -> Result<Self> {
        let expected_len = validate_dimensions(width, height)?;
        if premul_rgba.len() != expected_len {
            return Err(OculaError::InvalidData(format!(
                "premultiplied RGBA8 buffer length mismatch: expected {expected_len}, got {}",
                premul_rgba.len()
            )));
        }
        let mut bgra = try_alloc_buffer(expected_len)?;
        for ([r, g, b, a], [out_b, out_g, out_r, out_a]) in premul_rgba
            .as_chunks::<4>()
            .0
            .iter()
            .zip(bgra.as_chunks_mut::<4>().0)
        {
            if *a == 0 {
                *out_b = 0;
                *out_g = 0;
                *out_r = 0;
                *out_a = 0;
            } else if *a == 255 {
                *out_b = *b;
                *out_g = *g;
                *out_r = *r;
                *out_a = 255;
            } else {
                let alpha = u32::from(*a);
                let half = alpha / 2;
                let unpremul =
                    |c: u8| -> u8 { ((u32::from(c) * 255 + half) / alpha).min(255) as u8 };
                *out_b = unpremul(*b);
                *out_g = unpremul(*g);
                *out_r = unpremul(*r);
                *out_a = *a;
            }
        }
        Self::new_bgra8(width, height, bgra)
    }

    /// Copies the frame into a straight RGBA8 buffer (used for PNG encoding).
    pub fn to_rgba8(&self) -> Result<Vec<u8>> {
        let mut rgba = try_alloc_buffer(self.data.len())?;
        for ([b, g, r, a], [out_r, out_g, out_b, out_a]) in self
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .zip(rgba.as_chunks_mut::<4>().0)
        {
            *out_r = *r;
            *out_g = *g;
            *out_b = *b;
            *out_a = *a;
        }
        Ok(rgba)
    }

    pub const fn width(&self) -> u32 {
        self.width
    }

    pub const fn height(&self) -> u32 {
        self.height
    }

    pub const fn stride(&self) -> u32 {
        self.stride
    }

    pub const fn pixel_format(&self) -> PixelFormat {
        PixelFormat::Bgra8
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn into_data(self) -> Vec<u8> {
        self.data
    }

    pub fn byte_len(&self) -> usize {
        self.data.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_rgba_and_roundtrips() {
        let frame = DecodedFrame::from_rgba8(1, 1, vec![10, 20, 30, 40]).unwrap();
        assert_eq!(frame.data(), &[30, 20, 10, 40]);
        assert_eq!(frame.to_rgba8().unwrap(), vec![10, 20, 30, 40]);
        assert_eq!(frame.stride(), 4);
        assert_eq!(frame.pixel_format(), PixelFormat::Bgra8);
    }

    #[test]
    fn converts_rgb_to_opaque_bgra() {
        let frame = DecodedFrame::from_rgb8(2, 1, &[1, 2, 3, 255, 128, 0]).unwrap();
        assert_eq!(frame.data(), &[3, 2, 1, 255, 0, 128, 255, 255]);
    }

    #[test]
    fn unpremultiplies_rgba_accurately() {
        // Straight (200, 100, 50) at alpha 128 -> premultiplied approx (100, 50, 25, 128)
        let frame = DecodedFrame::from_premultiplied_rgba8(
            1,
            3,
            &[
                100, 50, 25, 128, // semi-transparent
                0, 0, 0, 0, // fully transparent
                12, 34, 56, 255, // opaque
            ],
        )
        .unwrap();
        assert_eq!(
            frame.data(),
            &[50, 100, 199, 128, 0, 0, 0, 0, 56, 34, 12, 255]
        );
    }

    #[test]
    fn rejects_mismatched_buffer_len() {
        assert!(matches!(
            DecodedFrame::new_bgra8(2, 2, vec![0; 12]),
            Err(OculaError::InvalidData(_))
        ));
    }
}
