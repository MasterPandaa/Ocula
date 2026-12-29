use ocula_core::{
    sniff_format, try_alloc_buffer, validate_dimensions, DecodeOptions, DecodedFrame,
    ExifOrientation, ImageDecoder, ImageFormat, ImageInfo, OculaError, Result,
};

const PSD_HEADER_LEN: usize = 26;
const COLOR_MODE_GRAYSCALE: u16 = 1;
const COLOR_MODE_RGB: u16 = 3;
const COMPRESSION_RAW: u16 = 0;
const COMPRESSION_RLE: u16 = 1;

#[derive(Debug, Clone, Copy)]
struct PsdHeader {
    version: u16,
    channels: u16,
    height: u32,
    width: u32,
    depth: u16,
    color_mode: u16,
}

/// Pure-Rust PSD decoder with upfront header guard and composite image fast-path.
#[derive(Debug, Default, Clone, Copy)]
pub struct PsdDecoder;

impl PsdDecoder {
    fn map_err(err: impl std::fmt::Display) -> OculaError {
        OculaError::DecodeFailed {
            format: "PSD",
            message: err.to_string(),
        }
    }

    fn read_u16_be(bytes: &[u8], offset: usize) -> Option<u16> {
        let slice = bytes.get(offset..offset.checked_add(2)?)?;
        let arr = <[u8; 2]>::try_from(slice).ok()?;
        Some(u16::from_be_bytes(arr))
    }

    fn read_u32_be(bytes: &[u8], offset: usize) -> Option<u32> {
        let slice = bytes.get(offset..offset.checked_add(4)?)?;
        let arr = <[u8; 4]>::try_from(slice).ok()?;
        Some(u32::from_be_bytes(arr))
    }

    fn parse_header(data: &[u8]) -> Result<PsdHeader> {
        if data.len() < PSD_HEADER_LEN {
            return Err(OculaError::InvalidHeader(
                "PSD header truncated (< 26 bytes)",
            ));
        }
        if data.get(0..4) != Some(b"8BPS") {
            return Err(OculaError::InvalidHeader("invalid PSD signature"));
        }

        let version =
            Self::read_u16_be(data, 4).ok_or(OculaError::InvalidHeader("missing PSD version"))?;
        if version != 1 && version != 2 {
            return Err(OculaError::InvalidHeader("unsupported PSD version"));
        }

        let channels = Self::read_u16_be(data, 12)
            .ok_or(OculaError::InvalidHeader("missing PSD channel count"))?;
        let height =
            Self::read_u32_be(data, 14).ok_or(OculaError::InvalidHeader("missing PSD height"))?;
        let width =
            Self::read_u32_be(data, 18).ok_or(OculaError::InvalidHeader("missing PSD width"))?;
        let depth = Self::read_u16_be(data, 22)
            .ok_or(OculaError::InvalidHeader("missing PSD bit depth"))?;
        let color_mode = Self::read_u16_be(data, 24)
            .ok_or(OculaError::InvalidHeader("missing PSD color mode"))?;

        // Guard dimensions before any pixel allocation or third-party parser call.
        validate_dimensions(width, height)?;

        Ok(PsdHeader {
            version,
            channels,
            height,
            width,
            depth,
            color_mode,
        })
    }

    /// Skips Color Mode Data, Image Resources, and Layer & Mask Info sections to
    /// locate the merged composite Image Data section.
    fn image_data_section(data: &[u8], version: u16) -> Result<&[u8]> {
        let mut offset = PSD_HEADER_LEN;
        // Skip Section 2 (Color Mode Data), Section 3 (Image Resources), Section 4 (Layer & Mask)
        for section_idx in 0..3 {
            if section_idx == 2 && version == 2 {
                let len_bytes = data
                    .get(
                        offset
                            ..offset
                                .checked_add(8)
                                .ok_or_else(|| Self::map_err("offset overflow"))?,
                    )
                    .ok_or_else(|| Self::map_err("truncated PSB layer and mask section"))?;
                let arr = <[u8; 8]>::try_from(len_bytes)
                    .map_err(|_| Self::map_err("invalid PSB section length"))?;
                let section_len = usize::try_from(u64::from_be_bytes(arr))
                    .map_err(|_| Self::map_err("section length overflow"))?;
                offset = offset
                    .checked_add(8)
                    .and_then(|o| o.checked_add(section_len))
                    .ok_or_else(|| Self::map_err("section offset overflow"))?;
            } else {
                let section_len = Self::read_u32_be(data, offset)
                    .ok_or_else(|| Self::map_err("truncated PSD section length"))?
                    as usize;
                offset = offset
                    .checked_add(4)
                    .and_then(|o| o.checked_add(section_len))
                    .ok_or_else(|| Self::map_err("section offset overflow"))?;
            }
        }
        data.get(offset..)
            .ok_or_else(|| Self::map_err("missing PSD composite image data section"))
    }

    /// Fast-path decoder for 8-bit RGB/Grayscale composite images (Raw and PackBits RLE).
    /// Returns `Ok(None)` when the file uses a depth/mode better handled by the `psd` crate fallback.
    fn decode_composite_fast_path(data: &[u8], header: PsdHeader) -> Result<Option<DecodedFrame>> {
        if header.version != 1 || header.depth != 8 {
            return Ok(None);
        }

        let is_rgb = header.color_mode == COLOR_MODE_RGB && header.channels >= 3;
        let is_gray = header.color_mode == COLOR_MODE_GRAYSCALE && header.channels >= 1;
        if !is_rgb && !is_gray {
            return Ok(None);
        }

        let image_section = Self::image_data_section(data, header.version)?;
        let compression = Self::read_u16_be(image_section, 0)
            .ok_or_else(|| Self::map_err("truncated composite compression field"))?;
        let payload = image_section
            .get(2..)
            .ok_or_else(|| Self::map_err("truncated composite image payload"))?;

        let width = header.width as usize;
        let height = header.height as usize;
        let pixel_count = width
            .checked_mul(height)
            .ok_or_else(|| Self::map_err("pixel count overflow"))?;
        let bgra_len = validate_dimensions(header.width, header.height)?;

        let needed_channels: usize = if is_rgb {
            if header.channels >= 4 {
                4
            } else {
                3
            }
        } else if header.channels >= 2 {
            2
        } else {
            1
        };

        let mut bgra = try_alloc_buffer(bgra_len)?;
        // Default alpha to opaque when no alpha channel is present.
        for [_, _, _, a] in bgra.as_chunks_mut::<4>().0 {
            *a = 255;
        }

        match compression {
            COMPRESSION_RAW => {
                let total_raw = pixel_count
                    .checked_mul(needed_channels)
                    .ok_or_else(|| Self::map_err("raw composite size overflow"))?;
                if payload.len() < total_raw {
                    return Err(Self::map_err("truncated raw composite pixel data"));
                }
                for ch in 0..needed_channels {
                    let start = ch * pixel_count;
                    let plane = payload
                        .get(start..start + pixel_count)
                        .ok_or_else(|| Self::map_err("truncated raw channel plane"))?;
                    Self::write_channel_plane(&mut bgra, plane, ch, is_rgb);
                }
            }
            COMPRESSION_RLE => {
                let total_rows = height
                    .checked_mul(usize::from(header.channels))
                    .ok_or_else(|| Self::map_err("RLE row table overflow"))?;
                let table_bytes = total_rows
                    .checked_mul(2)
                    .ok_or_else(|| Self::map_err("RLE row table byte overflow"))?;
                if payload.len() < table_bytes {
                    return Err(Self::map_err("truncated PackBits byte count table"));
                }

                let mut cursor = table_bytes;
                let mut row_buf = try_alloc_buffer(width)?;
                for ch in 0..usize::from(header.channels) {
                    for y in 0..height {
                        let count_offset = (ch * height + y) * 2;
                        let packed_len = usize::from(
                            Self::read_u16_be(payload, count_offset)
                                .ok_or_else(|| Self::map_err("truncated PackBits row length"))?,
                        );
                        let end = cursor
                            .checked_add(packed_len)
                            .ok_or_else(|| Self::map_err("PackBits row offset overflow"))?;
                        let packed_row = payload
                            .get(cursor..end)
                            .ok_or_else(|| Self::map_err("truncated PackBits row data"))?;
                        cursor = end;

                        if ch < needed_channels {
                            Self::decode_packbits_row(packed_row, &mut row_buf)?;
                            let dst_row_start = y * width * 4;
                            let dst_row_end = dst_row_start + width * 4;
                            if let Some(dst_row) = bgra.get_mut(dst_row_start..dst_row_end) {
                                Self::write_channel_plane(dst_row, &row_buf, ch, is_rgb);
                            }
                        }
                    }
                }
            }
            _ => return Ok(None),
        }

        DecodedFrame::new_bgra8(header.width, header.height, bgra).map(Some)
    }

    fn write_channel_plane(bgra: &mut [u8], plane: &[u8], channel: usize, is_rgb: bool) {
        if is_rgb {
            let dst_idx = match channel {
                0 => 2, // R -> BGRA[2]
                1 => 1, // G -> BGRA[1]
                2 => 0, // B -> BGRA[0]
                3 => 3, // A -> BGRA[3]
                _ => return,
            };
            for (&val, px) in plane.iter().zip(bgra.as_chunks_mut::<4>().0) {
                if let Some(slot) = px.get_mut(dst_idx) {
                    *slot = val;
                }
            }
        } else {
            for (&val, [b, g, r, a]) in plane.iter().zip(bgra.as_chunks_mut::<4>().0) {
                if channel == 0 {
                    *b = val;
                    *g = val;
                    *r = val;
                } else if channel == 1 {
                    *a = val;
                }
            }
        }
    }

    fn decode_packbits_row(src: &[u8], dst: &mut [u8]) -> Result<()> {
        let mut src_pos = 0usize;
        let mut dst_pos = 0usize;

        while dst_pos < dst.len() {
            let header = *src
                .get(src_pos)
                .ok_or_else(|| Self::map_err("unexpected EOF in PackBits stream"))?;
            src_pos += 1;
            let n = header as i8;

            if n >= 0 {
                let count = usize::from(header) + 1;
                let src_end = src_pos
                    .checked_add(count)
                    .ok_or_else(|| Self::map_err("PackBits literal overflow"))?;
                let dst_end = dst_pos
                    .checked_add(count)
                    .ok_or_else(|| Self::map_err("PackBits literal output overflow"))?;
                let lit = src
                    .get(src_pos..src_end)
                    .ok_or_else(|| Self::map_err("truncated PackBits literal run"))?;
                let out = dst
                    .get_mut(dst_pos..dst_end)
                    .ok_or_else(|| Self::map_err("PackBits literal exceeds row width"))?;
                out.copy_from_slice(lit);
                src_pos = src_end;
                dst_pos = dst_end;
            } else if n != -128 {
                let count = usize::from((-n) as u8) + 1;
                let value = *src
                    .get(src_pos)
                    .ok_or_else(|| Self::map_err("truncated PackBits repeat byte"))?;
                src_pos += 1;
                let dst_end = dst_pos
                    .checked_add(count)
                    .ok_or_else(|| Self::map_err("PackBits repeat output overflow"))?;
                let out = dst
                    .get_mut(dst_pos..dst_end)
                    .ok_or_else(|| Self::map_err("PackBits repeat exceeds row width"))?;
                out.fill(value);
                dst_pos = dst_end;
            }
            // n == -128 is a PackBits NOP
        }

        Ok(())
    }
}

impl ImageDecoder for PsdDecoder {
    fn format(&self) -> ImageFormat {
        ImageFormat::Psd
    }

    fn can_decode(&self, header: &[u8]) -> bool {
        sniff_format(header) == Some(ImageFormat::Psd)
    }

    fn probe(&self, data: &[u8]) -> Result<ImageInfo> {
        let header = Self::parse_header(data)?;
        let has_alpha = match header.color_mode {
            COLOR_MODE_RGB => header.channels >= 4,
            COLOR_MODE_GRAYSCALE => header.channels >= 2,
            _ => false,
        };
        Ok(ImageInfo {
            format: ImageFormat::Psd,
            width: header.width,
            height: header.height,
            has_alpha,
            orientation: ExifOrientation::Normal,
        })
    }

    fn decode(&self, data: &[u8], _options: &DecodeOptions) -> Result<DecodedFrame> {
        let header = Self::parse_header(data)?;

        if let Some(frame) = Self::decode_composite_fast_path(data, header)? {
            return Ok(frame);
        }

        let parsed = psd::Psd::from_bytes(data).map_err(Self::map_err)?;
        let width = parsed.width();
        let height = parsed.height();
        validate_dimensions(width, height)?;
        let rgba = parsed.rgba();
        DecodedFrame::from_rgba8(width, height, rgba)
    }
}
