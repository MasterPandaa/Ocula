use std::io::Cursor;

use ocula_core::{
    sniff_format, try_alloc_buffer, validate_dimensions, DecodeOptions, DecodedFrame,
    ExifOrientation, ImageDecoder, ImageFormat, ImageInfo, OculaError, Result, MAX_BUFFER_BYTES,
};
use tiff::decoder::{Decoder as TiffDecoder, DecodingResult, Limits as TiffLimits};
use tiff::ColorType;

const DOS_EPS_MAGIC: [u8; 4] = [0xC5, 0xD0, 0xD3, 0xC6];
const DOS_EPS_HEADER_LEN: usize = 30;

type OpenedTiff<'a> = (TiffDecoder<Cursor<&'a [u8]>>, u32, u32, ColorType);

/// Pure-Rust EPS preview decoder supporting DOS EPS embedded TIFF and ASCII EPSI bitmaps.
/// Never spawns external subprocesses (`gs.exe` is forbidden inside Ocula).
#[derive(Debug, Default, Clone, Copy)]
pub struct EpsDecoder;

impl EpsDecoder {
    fn map_err(err: impl std::fmt::Display) -> OculaError {
        OculaError::DecodeFailed {
            format: "EPS",
            message: err.to_string(),
        }
    }

    fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
        let slice = bytes.get(offset..offset.checked_add(4)?)?;
        let arr = <[u8; 4]>::try_from(slice).ok()?;
        Some(u32::from_le_bytes(arr))
    }

    fn extract_dos_tiff_slice(data: &[u8]) -> Result<&[u8]> {
        if data.len() < DOS_EPS_HEADER_LEN {
            return Err(OculaError::InvalidHeader(
                "binary DOS EPS header truncated (< 30 bytes)",
            ));
        }
        let tiff_offset = Self::read_u32_le(data, 20)
            .ok_or(OculaError::InvalidHeader("missing EPS TIFF offset"))?
            as usize;
        let tiff_len = Self::read_u32_le(data, 24)
            .ok_or(OculaError::InvalidHeader("missing EPS TIFF length"))?
            as usize;
        if tiff_len == 0 {
            return Err(Self::map_err(
                "EPS file does not contain an embedded TIFF or EPSI preview",
            ));
        }
        let end = tiff_offset
            .checked_add(tiff_len)
            .ok_or_else(|| Self::map_err("EPS TIFF offset overflow"))?;
        data.get(tiff_offset..end)
            .ok_or_else(|| Self::map_err("EPS embedded TIFF slice extends past EOF"))
    }

    fn open_tiff(tiff_bytes: &[u8]) -> Result<OpenedTiff<'_>> {
        let mut limits = TiffLimits::default();
        limits.decoding_buffer_size = MAX_BUFFER_BYTES;
        limits.intermediate_buffer_size = MAX_BUFFER_BYTES;

        let mut decoder = TiffDecoder::new(Cursor::new(tiff_bytes))
            .map_err(Self::map_err)?
            .with_limits(limits);
        let (width, height) = decoder.dimensions().map_err(Self::map_err)?;
        validate_dimensions(width, height)?;
        let color_type = decoder.colortype().map_err(Self::map_err)?;
        Ok((decoder, width, height, color_type))
    }

    fn samples_to_bgra(
        width: u32,
        height: u32,
        color_type: ColorType,
        samples: &[u8],
    ) -> Result<DecodedFrame> {
        let bgra_len = validate_dimensions(width, height)?;
        let mut bgra = try_alloc_buffer(bgra_len)?;

        match color_type {
            ColorType::Gray(_) => {
                for (&g, [b, gr, r, a]) in samples.iter().zip(bgra.as_chunks_mut::<4>().0) {
                    *b = g;
                    *gr = g;
                    *r = g;
                    *a = 255;
                }
            }
            ColorType::GrayA(_) => {
                for ([g, alpha], [b, gr, r, a]) in samples
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .zip(bgra.as_chunks_mut::<4>().0)
                {
                    *b = *g;
                    *gr = *g;
                    *r = *g;
                    *a = *alpha;
                }
            }
            ColorType::RGB(_) => {
                for ([r, g, b], [ob, og, or, oa]) in samples
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .zip(bgra.as_chunks_mut::<4>().0)
                {
                    *ob = *b;
                    *og = *g;
                    *or = *r;
                    *oa = 255;
                }
            }
            ColorType::RGBA(_) => {
                for ([r, g, b, alpha], [ob, og, or, oa]) in samples
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(bgra.as_chunks_mut::<4>().0)
                {
                    *ob = *b;
                    *og = *g;
                    *or = *r;
                    *oa = *alpha;
                }
            }
            ColorType::CMYK(_) => {
                for ([c, m, y, k], [ob, og, or, oa]) in samples
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(bgra.as_chunks_mut::<4>().0)
                {
                    let inv_k = 255u16.saturating_sub(u16::from(*k));
                    let r = (255u16.saturating_sub(u16::from(*c)) * inv_k / 255) as u8;
                    let g = (255u16.saturating_sub(u16::from(*m)) * inv_k / 255) as u8;
                    let b = (255u16.saturating_sub(u16::from(*y)) * inv_k / 255) as u8;
                    *ob = b;
                    *og = g;
                    *or = r;
                    *oa = 255;
                }
            }
            other => {
                return Err(Self::map_err(format!(
                    "unsupported embedded EPS TIFF color type: {other:?}"
                )));
            }
        }

        DecodedFrame::new_bgra8(width, height, bgra)
    }

    fn decode_dos_tiff(data: &[u8]) -> Result<DecodedFrame> {
        let tiff_bytes = Self::extract_dos_tiff_slice(data)?;
        let (mut decoder, width, height, color_type) = Self::open_tiff(tiff_bytes)?;
        let result = decoder.read_image().map_err(Self::map_err)?;

        match result {
            DecodingResult::U8(buf) => Self::samples_to_bgra(width, height, color_type, &buf),
            DecodingResult::U16(buf) => {
                let downshifted: Vec<u8> = buf.into_iter().map(|v| (v >> 8) as u8).collect();
                Self::samples_to_bgra(width, height, color_type, &downshifted)
            }
            other => Err(Self::map_err(format!(
                "unsupported embedded EPS TIFF sample format: {other:?}"
            ))),
        }
    }

    fn parse_epsi_header(text: &str) -> Option<(u32, u32, u8, &str)> {
        let marker = "%%BeginPreview:";
        let start = text.find(marker)?;
        let after = text.get(start + marker.len()..)?;
        let (header_line, body) = after.split_once('\n')?;
        let mut parts = header_line.split_whitespace();
        let width: u32 = parts.next()?.parse().ok()?;
        let height: u32 = parts.next()?.parse().ok()?;
        let depth: u8 = parts.next()?.parse().ok()?;
        let _lines: usize = parts.next()?.parse().ok()?;
        Some((width, height, depth, body))
    }

    fn decode_hex_nibble(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }

    fn decode_epsi(data: &[u8]) -> Result<DecodedFrame> {
        let text = std::str::from_utf8(data)
            .map_err(|_| Self::map_err("EPS preview is not valid UTF-8 ASCII EPSI"))?;
        let (width, height, depth, body) = Self::parse_epsi_header(text).ok_or_else(|| {
            Self::map_err("EPS file does not contain an embedded TIFF or EPSI preview")
        })?;
        if !matches!(depth, 1 | 2 | 4 | 8) {
            return Err(Self::map_err(format!(
                "unsupported EPSI bit depth: {depth}"
            )));
        }

        let bgra_len = validate_dimensions(width, height)?;
        let w = width as usize;
        let h = height as usize;
        let pixels_per_byte = 8 / usize::from(depth);
        let row_bytes = w.div_ceil(pixels_per_byte);
        let expected_raw = row_bytes
            .checked_mul(h)
            .ok_or_else(|| Self::map_err("EPSI preview size overflow"))?;
        if expected_raw > MAX_BUFFER_BYTES {
            return Err(OculaError::MemoryLimitExceeded {
                requested_bytes: expected_raw as u64,
                max_bytes: MAX_BUFFER_BYTES as u64,
            });
        }

        let mut raw_bytes = Vec::new();
        raw_bytes
            .try_reserve_exact(expected_raw)
            .map_err(|_| OculaError::AllocationFailed {
                requested_bytes: expected_raw,
            })?;
        let mut high_nibble: Option<u8> = None;

        'lines: for line in body.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("%%EndPreview") {
                break;
            }
            let Some(hex_part) = trimmed.strip_prefix('%') else {
                continue;
            };
            for &b in hex_part.as_bytes() {
                if raw_bytes.len() >= expected_raw {
                    break 'lines;
                }
                if b.is_ascii_whitespace() {
                    continue;
                }
                let nibble = Self::decode_hex_nibble(b)
                    .ok_or_else(|| Self::map_err("invalid hex digit in EPSI preview"))?;
                if let Some(hi) = high_nibble.take() {
                    raw_bytes.push((hi << 4) | nibble);
                } else {
                    high_nibble = Some(nibble);
                }
            }
        }

        if raw_bytes.len() < expected_raw {
            return Err(Self::map_err("truncated EPSI preview bitmap data"));
        }

        let mut bgra = try_alloc_buffer(bgra_len)?;
        let max_val = (1u32 << depth) - 1;
        let mask = max_val as u8;

        for y in 0..h {
            for x in 0..w {
                let byte_idx = y * row_bytes + (x / pixels_per_byte);
                let byte = *raw_bytes
                    .get(byte_idx)
                    .ok_or_else(|| Self::map_err("truncated EPSI row"))?;
                let shift = 8 - usize::from(depth) * ((x % pixels_per_byte) + 1);
                let sample = (byte >> shift) & mask;
                let gray = if depth == 1 {
                    // EPSI 1-bit preview: 0 = white, 1 = black (PostScript convention).
                    if sample == 0 {
                        255u8
                    } else {
                        0u8
                    }
                } else {
                    ((u32::from(sample) * 255) / max_val) as u8
                };
                let dst_idx = (y * w + x) * 4;
                if let Some([b, g, r, a]) = bgra.get_mut(dst_idx..dst_idx + 4) {
                    *b = gray;
                    *g = gray;
                    *r = gray;
                    *a = 255;
                }
            }
        }

        DecodedFrame::new_bgra8(width, height, bgra)
    }
}

impl ImageDecoder for EpsDecoder {
    fn format(&self) -> ImageFormat {
        ImageFormat::Eps
    }

    fn can_decode(&self, header: &[u8]) -> bool {
        sniff_format(header) == Some(ImageFormat::Eps)
    }

    fn probe(&self, data: &[u8]) -> Result<ImageInfo> {
        if data.starts_with(&DOS_EPS_MAGIC) {
            let tiff_bytes = Self::extract_dos_tiff_slice(data)?;
            let (_decoder, width, height, color_type) = Self::open_tiff(tiff_bytes)?;
            let has_alpha = matches!(color_type, ColorType::GrayA(_) | ColorType::RGBA(_));
            return Ok(ImageInfo {
                format: ImageFormat::Eps,
                width,
                height,
                has_alpha,
                orientation: ExifOrientation::Normal,
            });
        }

        let text = std::str::from_utf8(data)
            .map_err(|_| Self::map_err("EPS preview is not valid UTF-8 ASCII EPSI"))?;
        let (width, height, _, _) = Self::parse_epsi_header(text).ok_or_else(|| {
            Self::map_err("EPS file does not contain an embedded TIFF or EPSI preview")
        })?;
        validate_dimensions(width, height)?;
        Ok(ImageInfo {
            format: ImageFormat::Eps,
            width,
            height,
            has_alpha: false,
            orientation: ExifOrientation::Normal,
        })
    }

    fn decode(&self, data: &[u8], _options: &DecodeOptions) -> Result<DecodedFrame> {
        if data.starts_with(&DOS_EPS_MAGIC) {
            Self::decode_dos_tiff(data)
        } else {
            Self::decode_epsi(data)
        }
    }
}
