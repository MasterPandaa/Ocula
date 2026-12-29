use crate::error::Result;
use crate::frame::DecodedFrame;
use crate::limits::{try_alloc_buffer, validate_dimensions};

const MAX_IFD_ENTRIES: usize = 512;
const TAG_ORIENTATION: u16 = 0x0112;
const TYPE_SHORT: u16 = 3;

/// EXIF orientation tag (0x0112) values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExifOrientation {
    #[default]
    Normal = 1,
    FlipHorizontal = 2,
    Rotate180 = 3,
    FlipVertical = 4,
    Transpose = 5,
    Rotate90 = 6,
    Transverse = 7,
    Rotate270 = 8,
}

impl ExifOrientation {
    pub const fn from_u16(value: u16) -> Option<Self> {
        match value {
            1 => Some(Self::Normal),
            2 => Some(Self::FlipHorizontal),
            3 => Some(Self::Rotate180),
            4 => Some(Self::FlipVertical),
            5 => Some(Self::Transpose),
            6 => Some(Self::Rotate90),
            7 => Some(Self::Transverse),
            8 => Some(Self::Rotate270),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum ByteOrder {
    Little,
    Big,
}

impl ByteOrder {
    fn read_u16(self, bytes: &[u8], offset: usize) -> Option<u16> {
        let slice = bytes.get(offset..offset.checked_add(2)?)?;
        let arr = <[u8; 2]>::try_from(slice).ok()?;
        Some(match self {
            Self::Little => u16::from_le_bytes(arr),
            Self::Big => u16::from_be_bytes(arr),
        })
    }

    fn read_u32(self, bytes: &[u8], offset: usize) -> Option<u32> {
        let slice = bytes.get(offset..offset.checked_add(4)?)?;
        let arr = <[u8; 4]>::try_from(slice).ok()?;
        Some(match self {
            Self::Little => u32::from_le_bytes(arr),
            Self::Big => u32::from_be_bytes(arr),
        })
    }
}

/// Parses EXIF Orientation (IFD0 tag `0x0112`) from raw EXIF/TIFF bytes.
/// Returns `None` cleanly on any malformed or truncated input.
pub fn parse_orientation(exif_bytes: &[u8]) -> Option<ExifOrientation> {
    let tiff = exif_bytes.strip_prefix(b"Exif\0\0").unwrap_or(exif_bytes);
    let order = match tiff.get(0..2)? {
        b"II" => ByteOrder::Little,
        b"MM" => ByteOrder::Big,
        _ => return None,
    };

    if order.read_u16(tiff, 2)? != 0x002A {
        return None;
    }

    let ifd_offset = usize::try_from(order.read_u32(tiff, 4)?).ok()?;
    let entry_count = usize::from(order.read_u16(tiff, ifd_offset)?).min(MAX_IFD_ENTRIES);
    let entries_start = ifd_offset.checked_add(2)?;

    for index in 0..entry_count {
        let entry_offset = entries_start.checked_add(index.checked_mul(12)?)?;
        let tag = order.read_u16(tiff, entry_offset)?;
        if tag != TAG_ORIENTATION {
            continue;
        }
        let field_type = order.read_u16(tiff, entry_offset.checked_add(2)?)?;
        let count = order.read_u32(tiff, entry_offset.checked_add(4)?)?;
        if field_type != TYPE_SHORT || count != 1 {
            return None;
        }
        let value = order.read_u16(tiff, entry_offset.checked_add(8)?)?;
        return ExifOrientation::from_u16(value);
    }

    None
}

/// Applies an EXIF orientation transform to a `BGRA8` [`DecodedFrame`].
/// `ExifOrientation::Normal` is a zero-copy pass-through.
pub fn apply_orientation(
    frame: DecodedFrame,
    orientation: ExifOrientation,
) -> Result<DecodedFrame> {
    if orientation == ExifOrientation::Normal {
        return Ok(frame);
    }

    let w = frame.width() as usize;
    let h = frame.height() as usize;
    let (dst_w, dst_h) = match orientation {
        ExifOrientation::Normal
        | ExifOrientation::FlipHorizontal
        | ExifOrientation::Rotate180
        | ExifOrientation::FlipVertical => (frame.width(), frame.height()),
        ExifOrientation::Transpose
        | ExifOrientation::Rotate90
        | ExifOrientation::Transverse
        | ExifOrientation::Rotate270 => (frame.height(), frame.width()),
    };

    let expected_len = validate_dimensions(dst_w, dst_h)?;
    let mut dst = try_alloc_buffer(expected_len)?;
    let src = frame.data();
    let dst_w_usize = dst_w as usize;

    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = match orientation {
                ExifOrientation::Normal => (x, y),
                ExifOrientation::FlipHorizontal => (w - 1 - x, y),
                ExifOrientation::Rotate180 => (w - 1 - x, h - 1 - y),
                ExifOrientation::FlipVertical => (x, h - 1 - y),
                ExifOrientation::Transpose => (y, x),
                ExifOrientation::Rotate90 => (h - 1 - y, x),
                ExifOrientation::Transverse => (h - 1 - y, w - 1 - x),
                ExifOrientation::Rotate270 => (y, w - 1 - x),
            };

            let src_idx = (y * w + x) * 4;
            let dst_idx = (dy * dst_w_usize + dx) * 4;
            if let (Some(src_px), Some(dst_px)) = (
                src.get(src_idx..src_idx + 4),
                dst.get_mut(dst_idx..dst_idx + 4),
            ) {
                dst_px.copy_from_slice(src_px);
            }
        }
    }

    DecodedFrame::new_bgra8(dst_w, dst_h, dst)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_exif(little_endian: bool, with_prefix: bool, orientation: u16) -> Vec<u8> {
        let mut buf = Vec::new();
        if with_prefix {
            buf.extend_from_slice(b"Exif\0\0");
        }
        if little_endian {
            buf.extend_from_slice(b"II");
            buf.extend_from_slice(&0x002Au16.to_le_bytes());
            buf.extend_from_slice(&8u32.to_le_bytes());
            buf.extend_from_slice(&1u16.to_le_bytes());
            buf.extend_from_slice(&TAG_ORIENTATION.to_le_bytes());
            buf.extend_from_slice(&TYPE_SHORT.to_le_bytes());
            buf.extend_from_slice(&1u32.to_le_bytes());
            buf.extend_from_slice(&orientation.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
        } else {
            buf.extend_from_slice(b"MM");
            buf.extend_from_slice(&0x002Au16.to_be_bytes());
            buf.extend_from_slice(&8u32.to_be_bytes());
            buf.extend_from_slice(&1u16.to_be_bytes());
            buf.extend_from_slice(&TAG_ORIENTATION.to_be_bytes());
            buf.extend_from_slice(&TYPE_SHORT.to_be_bytes());
            buf.extend_from_slice(&1u32.to_be_bytes());
            buf.extend_from_slice(&orientation.to_be_bytes());
            buf.extend_from_slice(&0u16.to_be_bytes());
        }
        buf
    }

    #[test]
    fn parses_le_be_and_prefixed_exif() {
        assert_eq!(
            parse_orientation(&build_exif(true, true, 6)),
            Some(ExifOrientation::Rotate90)
        );
        assert_eq!(
            parse_orientation(&build_exif(false, false, 8)),
            Some(ExifOrientation::Rotate270)
        );
        assert_eq!(parse_orientation(&build_exif(true, false, 9)), None);
        assert_eq!(parse_orientation(b""), None);
        assert_eq!(parse_orientation(b"II*\x00\x08"), None);
        assert_eq!(parse_orientation(b"XX\x00\x2A\x00\x00\x00\x08"), None);
    }

    #[test]
    fn applies_all_eight_orientations_to_asymmetric_frame() {
        // 2x3 image with unique pixel IDs in byte 0:
        // [0, 1]
        // [2, 3]
        // [4, 5]
        let ids = |frame: &DecodedFrame| -> Vec<u8> {
            frame
                .data()
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| p[0])
                .collect()
        };
        let make_frame = || {
            let data: Vec<u8> = (0u8..6).flat_map(|id| [id, 0, 0, 255]).collect();
            DecodedFrame::new_bgra8(2, 3, data).unwrap()
        };

        let f1 = apply_orientation(make_frame(), ExifOrientation::Normal).unwrap();
        assert_eq!((f1.width(), f1.height()), (2, 3));
        assert_eq!(ids(&f1), vec![0, 1, 2, 3, 4, 5]);

        let f2 = apply_orientation(make_frame(), ExifOrientation::FlipHorizontal).unwrap();
        assert_eq!((f2.width(), f2.height()), (2, 3));
        assert_eq!(ids(&f2), vec![1, 0, 3, 2, 5, 4]);

        let f3 = apply_orientation(make_frame(), ExifOrientation::Rotate180).unwrap();
        assert_eq!((f3.width(), f3.height()), (2, 3));
        assert_eq!(ids(&f3), vec![5, 4, 3, 2, 1, 0]);

        let f4 = apply_orientation(make_frame(), ExifOrientation::FlipVertical).unwrap();
        assert_eq!((f4.width(), f4.height()), (2, 3));
        assert_eq!(ids(&f4), vec![4, 5, 2, 3, 0, 1]);

        let f5 = apply_orientation(make_frame(), ExifOrientation::Transpose).unwrap();
        assert_eq!((f5.width(), f5.height()), (3, 2));
        assert_eq!(ids(&f5), vec![0, 2, 4, 1, 3, 5]);

        let f6 = apply_orientation(make_frame(), ExifOrientation::Rotate90).unwrap();
        assert_eq!((f6.width(), f6.height()), (3, 2));
        assert_eq!(ids(&f6), vec![4, 2, 0, 5, 3, 1]);

        let f7 = apply_orientation(make_frame(), ExifOrientation::Transverse).unwrap();
        assert_eq!((f7.width(), f7.height()), (3, 2));
        assert_eq!(ids(&f7), vec![5, 3, 1, 4, 2, 0]);

        let f8 = apply_orientation(make_frame(), ExifOrientation::Rotate270).unwrap();
        assert_eq!((f8.width(), f8.height()), (3, 2));
        assert_eq!(ids(&f8), vec![1, 3, 5, 0, 2, 4]);
    }
}
