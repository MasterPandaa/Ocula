/// Image container/format identifiers supported across Ocula.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImageFormat {
    WebP,
    Svg,
    Jxl,
    Psd,
    Heif,
    Avif,
    Raw,
    Ai,
    Eps,
}

impl ImageFormat {
    pub const fn name(self) -> &'static str {
        match self {
            Self::WebP => "WebP",
            Self::Svg => "SVG",
            Self::Jxl => "JPEG XL",
            Self::Psd => "PSD",
            Self::Heif => "HEIF",
            Self::Avif => "AVIF",
            Self::Raw => "RAW",
            Self::Ai => "Adobe Illustrator",
            Self::Eps => "EPS",
        }
    }

    pub const fn extensions(self) -> &'static [&'static str] {
        match self {
            Self::WebP => &["webp"],
            Self::Svg => &["svg", "svgz"],
            Self::Jxl => &["jxl"],
            Self::Psd => &["psd", "psb"],
            Self::Heif => &["heic", "heif"],
            Self::Avif => &["avif"],
            Self::Raw => &["cr2", "cr3", "nef", "arw", "dng", "orf", "rw2"],
            Self::Ai => &["ai"],
            Self::Eps => &["eps"],
        }
    }
}

const JXL_CONTAINER_MAGIC: [u8; 12] = [
    0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
];
const JXL_CODESTREAM_MAGIC: [u8; 2] = [0xFF, 0x0A];
const EPS_BINARY_MAGIC: [u8; 4] = [0xC5, 0xD0, 0xD3, 0xC6];
const MKV_EBML_MAGIC: [u8; 4] = [0x1A, 0x45, 0xDF, 0xA3];
const MXF_PARTITION_MAGIC: [u8; 13] = [
    0x06, 0x0E, 0x2B, 0x34, 0x02, 0x05, 0x01, 0x01, 0x0D, 0x01, 0x02, 0x01, 0x01,
];
const MPEG_PS_MAGIC: [u8; 4] = [0x00, 0x00, 0x01, 0xBA];
const UTF8_BOM: [u8; 3] = [0xEF, 0xBB, 0xBF];
const SVG_SCAN_LIMIT: usize = 4096;
const AI_SCAN_LIMIT: usize = 65_536;
const MAX_TIFF_IFD_ENTRIES: usize = 256;

/// Detects image format solely from leading magic bytes.
pub fn sniff_format(header: &[u8]) -> Option<ImageFormat> {
    if header.len() >= 12 && header.get(0..4) == Some(b"RIFF") && header.get(8..12) == Some(b"WEBP")
    {
        return Some(ImageFormat::WebP);
    }

    if header.starts_with(&JXL_CODESTREAM_MAGIC) || header.starts_with(&JXL_CONTAINER_MAGIC) {
        return Some(ImageFormat::Jxl);
    }

    if header.len() >= 6 && header.get(0..4) == Some(b"8BPS") {
        let version = header.get(4..6);
        if version == Some(&[0x00, 0x01]) || version == Some(&[0x00, 0x02]) {
            return Some(ImageFormat::Psd);
        }
    }

    if let Some(ftyp_fmt) = sniff_isobmff(header) {
        return Some(ftyp_fmt);
    }

    if sniff_raw(header) {
        return Some(ImageFormat::Raw);
    }

    if header.starts_with(&EPS_BINARY_MAGIC) {
        return Some(ImageFormat::Eps);
    }

    if header.starts_with(b"%!PS-Adobe-") {
        let eps_prefix_len = header.len().min(128);
        if let Some(prefix) = header.get(..eps_prefix_len) {
            if contains_subslice(prefix, b"EPSF") {
                return Some(ImageFormat::Eps);
            }
        }
        // Legacy non-PDF Adobe Illustrator files use PostScript headers without EPSF.
        let ai_prefix_len = header.len().min(SVG_SCAN_LIMIT);
        if let Some(prefix) = header.get(..ai_prefix_len) {
            if contains_subslice(prefix, b"Adobe Illustrator") {
                return Some(ImageFormat::Ai);
            }
        }
    }

    if header.starts_with(b"%PDF-") {
        let prefix_len = header.len().min(AI_SCAN_LIMIT);
        if let Some(prefix) = header.get(..prefix_len) {
            if contains_subslice(prefix, b"Adobe Illustrator")
                || contains_subslice(prefix, b"AIPrivateData")
                || contains_subslice(prefix, b"AIMetaData")
            {
                return Some(ImageFormat::Ai);
            }
        }
    }

    if sniff_svg(header) {
        return Some(ImageFormat::Svg);
    }

    None
}

/// Detects common video container formats solely from leading magic bytes.
/// Explicitly excludes ISOBMFF still-image containers (HEIC/AVIF/CR3).
pub fn sniff_video_container(header: &[u8]) -> bool {
    if header.starts_with(&MKV_EBML_MAGIC)
        || header.starts_with(b"FLV\x01")
        || header.starts_with(b"OggS")
        || header.starts_with(b".RMF")
        || header.starts_with(&MXF_PARTITION_MAGIC)
        || header.starts_with(&MPEG_PS_MAGIC)
    {
        return true;
    }

    // MPEG-TS (188-byte packets) and M2TS (192-byte packets with 4-byte timestamp prefix).
    if header.len() >= 377
        && header.first() == Some(&0x47)
        && header.get(188) == Some(&0x47)
        && header.get(376) == Some(&0x47)
    {
        return true;
    }
    if header.len() >= 389
        && header.get(4) == Some(&0x47)
        && header.get(196) == Some(&0x47)
        && header.get(388) == Some(&0x47)
    {
        return true;
    }

    if header.len() >= 12 && header.get(4..8) == Some(b"ftyp") {
        // Ensure image ISOBMFF containers (HEIC/AVIF/CR3) are not misclassified as video.
        if sniff_isobmff(header).is_some() {
            return false;
        }
        if let Some(major) = header.get(8..12) {
            return matches!(
                major,
                b"isom"
                    | b"iso2"
                    | b"iso3"
                    | b"iso4"
                    | b"iso5"
                    | b"iso6"
                    | b"mp41"
                    | b"mp42"
                    | b"qt  "
                    | b"M4V "
                    | b"av01"
                    | b"dash"
                    | b"msnv"
                    | b"f4v "
                    | b"3gp4"
                    | b"3gp5"
                    | b"3gp6"
                    | b"3gp7"
                    | b"3g2a"
            );
        }
    }

    false
}

fn sniff_isobmff(header: &[u8]) -> Option<ImageFormat> {
    if header.len() < 12 || header.get(4..8) != Some(b"ftyp") {
        return None;
    }

    let major = header.get(8..12)?;
    if is_avif_brand(major) {
        return Some(ImageFormat::Avif);
    }
    if major == b"crx " {
        return Some(ImageFormat::Raw);
    }
    if major == b"mif3" {
        if let Some(minor_brand) = header.get(12..16) {
            if is_avif_brand(minor_brand) {
                return Some(ImageFormat::Avif);
            }
            if is_specific_heif_brand(minor_brand) {
                return Some(ImageFormat::Heif);
            }
        }
        return Some(ImageFormat::Heif);
    }
    if is_specific_heif_brand(major) {
        return Some(ImageFormat::Heif);
    }

    // Generic containers (mif1/msf1) can wrap AVIF or HEIF; inspect compatible brands
    // so AVIF wins when listed alongside mif1.
    if major == b"mif1" || major == b"msf1" {
        let box_size = header
            .get(0..4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(u32::from_be_bytes)
            .map(|n| n as usize)
            .unwrap_or(header.len());
        let scan_end = box_size.min(header.len()).min(256);
        let mut has_heif = false;
        let mut offset = 16usize;
        while offset.saturating_add(4) <= scan_end {
            if let Some(brand) = header.get(offset..offset + 4) {
                if is_avif_brand(brand) {
                    return Some(ImageFormat::Avif);
                }
                if is_specific_heif_brand(brand) {
                    has_heif = true;
                }
            }
            offset = offset.saturating_add(4);
        }
        let _ = has_heif;
        return Some(ImageFormat::Heif);
    }

    None
}

fn is_avif_brand(brand: &[u8]) -> bool {
    matches!(brand, b"avif" | b"avis")
}

fn is_specific_heif_brand(brand: &[u8]) -> bool {
    matches!(
        brand,
        b"heic" | b"heix" | b"hevc" | b"hevx" | b"heim" | b"heis"
    )
}

fn sniff_raw(header: &[u8]) -> bool {
    // Canon CR2: TIFF LE header + "CR" marker at offset 8
    if header.len() >= 10 && header.get(0..4) == Some(b"II*\0") && header.get(8..10) == Some(b"CR")
    {
        return true;
    }
    // Olympus ORF
    if header.len() >= 4 && (header.get(0..4) == Some(b"IIRO") || header.get(0..4) == Some(b"IIRS"))
    {
        return true;
    }
    // Panasonic RW2
    if header.len() >= 4 && header.get(0..4) == Some(b"IIU\0") {
        return true;
    }
    // TIFF-based RAW containers (DNG, NEF, ARW) inspected via IFD0 tags.
    sniff_tiff_raw(header)
}

fn sniff_tiff_raw(header: &[u8]) -> bool {
    let little_endian = match header.get(0..4) {
        Some(b"II*\0") => true,
        Some(b"MM\0*") => false,
        _ => return false,
    };

    let read_u16 = |offset: usize| -> Option<u16> {
        let slice = header.get(offset..offset.checked_add(2)?)?;
        let arr = <[u8; 2]>::try_from(slice).ok()?;
        Some(if little_endian {
            u16::from_le_bytes(arr)
        } else {
            u16::from_be_bytes(arr)
        })
    };
    let read_u32 = |offset: usize| -> Option<u32> {
        let slice = header.get(offset..offset.checked_add(4)?)?;
        let arr = <[u8; 4]>::try_from(slice).ok()?;
        Some(if little_endian {
            u32::from_le_bytes(arr)
        } else {
            u32::from_be_bytes(arr)
        })
    };

    let Some(ifd_offset) = read_u32(4).and_then(|o| usize::try_from(o).ok()) else {
        return false;
    };
    let Some(entry_count) = read_u16(ifd_offset).map(|n| usize::from(n).min(MAX_TIFF_IFD_ENTRIES))
    else {
        return false;
    };
    let Some(entries_start) = ifd_offset.checked_add(2) else {
        return false;
    };

    let mut has_sub_ifds = false;
    let mut make_is_raw_vendor = false;

    for idx in 0..entry_count {
        let Some(entry_off) = entries_start.checked_add(idx.saturating_mul(12)) else {
            break;
        };
        let Some(tag) = read_u16(entry_off) else {
            break;
        };
        match tag {
            // DNGVersion (0xC612), DNGPrivateData (0xC634), CFARepeatPatternDim (0x828D), CFAPattern (0x828E)
            0xC612 | 0xC634 | 0x828D | 0x828E => return true,
            // SubIFDs (0x014A)
            0x014A => has_sub_ifds = true,
            // Make (0x010F)
            0x010F => {
                let field_type = read_u16(entry_off.saturating_add(2));
                let count = read_u32(entry_off.saturating_add(4)).map(|c| c as usize);
                if field_type == Some(2) {
                    if let Some(len) = count {
                        let clamped = len.min(64);
                        let value_slice = if len <= 4 {
                            header.get(entry_off + 8..entry_off + 8 + clamped)
                        } else {
                            read_u32(entry_off + 8)
                                .and_then(|o| usize::try_from(o).ok())
                                .and_then(|o| header.get(o..o.checked_add(clamped)?))
                        };
                        if let Some(make_bytes) = value_slice {
                            if contains_ascii_ci(make_bytes, b"NIKON")
                                || contains_ascii_ci(make_bytes, b"SONY")
                            {
                                make_is_raw_vendor = true;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    has_sub_ifds && make_is_raw_vendor
}

fn contains_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|window| window.eq_ignore_ascii_case(needle))
}

fn sniff_svg(header: &[u8]) -> bool {
    let without_bom = header.strip_prefix(&UTF8_BOM).unwrap_or(header);
    let trimmed_start = without_bom
        .iter()
        .position(|b| !b.is_ascii_whitespace())
        .unwrap_or(without_bom.len());
    let Some(body) = without_bom.get(trimmed_start..) else {
        return false;
    };
    if body.is_empty() {
        return false;
    }

    let scan_len = body.len().min(SVG_SCAN_LIMIT);
    let Some(prefix) = body.get(..scan_len) else {
        return false;
    };

    if starts_with_svg_tag(prefix) {
        return true;
    }

    let starts_with_xml_preamble = starts_with_ascii_ci(prefix, b"<?xml")
        || starts_with_ascii_ci(prefix, b"<!doctype")
        || prefix.starts_with(b"<!--");

    if !starts_with_xml_preamble {
        return false;
    }

    let mut i = 0usize;
    while i + 4 <= prefix.len() {
        if let Some(candidate) = prefix.get(i..) {
            if starts_with_svg_tag(candidate) {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn starts_with_svg_tag(bytes: &[u8]) -> bool {
    if !starts_with_ascii_ci(bytes, b"<svg") {
        return false;
    }
    matches!(
        bytes.get(4),
        Some(b'>' | b'/' | b' ' | b'\t' | b'\r' | b'\n')
    )
}

fn starts_with_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .get(..needle.len())
        .map(|head| head.eq_ignore_ascii_case(needle))
        .unwrap_or(false)
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() || needle.len() > haystack.len() {
        return false;
    }
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_webp_and_rejects_short_riff() {
        assert_eq!(
            sniff_format(b"RIFF\x10\x00\x00\x00WEBPVP8 "),
            Some(ImageFormat::WebP)
        );
        assert_eq!(sniff_format(b"RIFF\x10\x00\x00\x00WAVE"), None);
        assert_eq!(sniff_format(b"RIFF"), None);
    }

    #[test]
    fn sniffs_jxl_codestream_and_container() {
        assert_eq!(sniff_format(&[0xFF, 0x0A, 0x00]), Some(ImageFormat::Jxl));
        assert_eq!(sniff_format(&JXL_CONTAINER_MAGIC), Some(ImageFormat::Jxl));
    }

    #[test]
    fn sniffs_psd_and_psb() {
        let mut psd = b"8BPS\x00\x01".to_vec();
        psd.resize(26, 0);
        assert_eq!(sniff_format(&psd), Some(ImageFormat::Psd));

        let mut psb = b"8BPS\x00\x02".to_vec();
        psb.resize(26, 0);
        assert_eq!(sniff_format(&psb), Some(ImageFormat::Psd));

        assert_eq!(sniff_format(b"8BPS\x00\x03"), None);
    }

    #[test]
    fn sniffs_isobmff_heif_avif_cr3() {
        let heic = b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heic";
        assert_eq!(sniff_format(heic), Some(ImageFormat::Heif));

        let avif_compat = b"\x00\x00\x00\x1cftypmif1\x00\x00\x00\x00mif1avifmiaf";
        assert_eq!(sniff_format(avif_compat), Some(ImageFormat::Avif));

        let cr3 = b"\x00\x00\x00\x18ftypcrx \x00\x00\x00\x01crx isom";
        assert_eq!(sniff_format(cr3), Some(ImageFormat::Raw));
    }

    #[test]
    fn sniffs_svg_variants_and_rejects_non_svg_tags() {
        assert_eq!(
            sniff_format(b"<svg xmlns='http://www.w3.org/2000/svg'></svg>"),
            Some(ImageFormat::Svg)
        );
        assert_eq!(
            sniff_format(b"\xEF\xBB\xBF  \n<SVG></SVG>"),
            Some(ImageFormat::Svg)
        );
        assert_eq!(
            sniff_format(b"<?xml version=\"1.0\"?><svg viewBox=\"0 0 1 1\"/>"),
            Some(ImageFormat::Svg)
        );
        assert_eq!(
            sniff_format(b"<!-- comment --><svg></svg>"),
            Some(ImageFormat::Svg)
        );
        assert_eq!(sniff_format(b"<svgx></svgx>"), None);
        assert_eq!(sniff_format(b"<html><body>hi</body></html>"), None);
    }

    #[test]
    fn sniffs_raw_eps_ai_and_unknown() {
        assert_eq!(
            sniff_format(b"II*\x00\x10\x00\x00\x00CR"),
            Some(ImageFormat::Raw)
        );
        assert_eq!(sniff_format(&EPS_BINARY_MAGIC), Some(ImageFormat::Eps));
        assert_eq!(
            sniff_format(b"%!PS-Adobe-3.0 EPSF-3.0\n"),
            Some(ImageFormat::Eps)
        );
        assert_eq!(
            sniff_format(b"%PDF-1.6\n%Adobe Illustrator 24.0"),
            Some(ImageFormat::Ai)
        );
        assert_eq!(sniff_format(b""), None);
        assert_eq!(sniff_format(b"not an image"), None);
    }

    fn build_tiff(
        little_endian: bool,
        entries: &[(u16, u16, u32, [u8; 4])],
        extra: &[u8],
    ) -> Vec<u8> {
        let mut buf = Vec::new();
        if little_endian {
            buf.extend_from_slice(b"II*\0");
            buf.extend_from_slice(&8u32.to_le_bytes());
            buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
            for &(tag, ty, cnt, val) in entries {
                buf.extend_from_slice(&tag.to_le_bytes());
                buf.extend_from_slice(&ty.to_le_bytes());
                buf.extend_from_slice(&cnt.to_le_bytes());
                buf.extend_from_slice(&val);
            }
            buf.extend_from_slice(&0u32.to_le_bytes());
        } else {
            buf.extend_from_slice(b"MM\0*");
            buf.extend_from_slice(&8u32.to_be_bytes());
            buf.extend_from_slice(&(entries.len() as u16).to_be_bytes());
            for &(tag, ty, cnt, val) in entries {
                buf.extend_from_slice(&tag.to_be_bytes());
                buf.extend_from_slice(&ty.to_be_bytes());
                buf.extend_from_slice(&cnt.to_be_bytes());
                buf.extend_from_slice(&val);
            }
            buf.extend_from_slice(&0u32.to_be_bytes());
        }
        buf.extend_from_slice(extra);
        buf
    }

    #[test]
    fn sniffs_tiff_raw_and_ignores_plain_tiff() {
        let dng = build_tiff(true, &[(0xC612, 1, 4, [1, 4, 0, 0])], &[]);
        assert_eq!(sniff_format(&dng), Some(ImageFormat::Raw));

        let cfa_be = build_tiff(false, &[(0x828D, 3, 2, [0, 2, 0, 2])], &[]);
        assert_eq!(sniff_format(&cfa_be), Some(ImageFormat::Raw));

        let make = b"NIKON CORPORATION\0";
        let make_off = (8 + 2 + 2 * 12 + 4) as u32;
        let nef = build_tiff(
            true,
            &[
                (0x010F, 2, make.len() as u32, make_off.to_le_bytes()),
                (0x014A, 4, 1, 100u32.to_le_bytes()),
            ],
            make,
        );
        assert_eq!(sniff_format(&nef), Some(ImageFormat::Raw));

        let plain_tiff = build_tiff(true, &[(0x0100, 4, 1, 16u32.to_le_bytes())], &[]);
        assert_eq!(sniff_format(&plain_tiff), None);
    }

    #[test]
    fn sniffs_pdf_and_legacy_ai() {
        assert_eq!(
            sniff_format(b"%PDF-1.5\n%AIMetaData\n"),
            Some(ImageFormat::Ai)
        );
        assert_eq!(
            sniff_format(b"%!PS-Adobe-3.0\n%%Creator: Adobe Illustrator\n"),
            Some(ImageFormat::Ai)
        );
        assert_eq!(sniff_format(b"%PDF-1.7\nplain document\n"), None);
    }

    #[test]
    fn sniffs_mif3_avif_and_heif() {
        assert_eq!(
            sniff_format(b"\x00\x00\x00\x10ftypmif3avif"),
            Some(ImageFormat::Avif)
        );
        assert_eq!(
            sniff_format(b"\x00\x00\x00\x10ftypmif3heic"),
            Some(ImageFormat::Heif)
        );
    }

    #[test]
    fn sniffs_video_containers_and_excludes_images() {
        assert!(sniff_video_container(b"\x1A\x45\xDF\xA3\x9F\x42\x86\x81"));
        assert!(sniff_video_container(
            b"\x00\x00\x00\x18ftypisom\x00\x00\x02\x00isom"
        ));
        assert!(sniff_video_container(
            b"\x00\x00\x00\x14ftypqt  \x20\x05\x03\x00"
        ));
        assert!(sniff_video_container(b"FLV\x01\x05\x00\x00\x00\x09"));
        assert!(sniff_video_container(b"OggS\x00\x02"));
        assert!(sniff_video_container(b".RMF\x00\x00\x00\x12"));
        assert!(sniff_video_container(&MXF_PARTITION_MAGIC));
        assert!(sniff_video_container(&MPEG_PS_MAGIC));

        let mut ts = vec![0u8; 400];
        ts[0] = 0x47;
        ts[188] = 0x47;
        ts[376] = 0x47;
        assert!(sniff_video_container(&ts));

        // Image containers must never match video sniffing.
        assert!(!sniff_video_container(
            b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heic"
        ));
        assert!(!sniff_video_container(
            b"\x00\x00\x00\x1cftypavif\x00\x00\x00\x00mif1avif"
        ));
        assert!(!sniff_video_container(
            b"\x00\x00\x00\x18ftypcrx \x00\x00\x00\x01crx isom"
        ));
        assert!(!sniff_video_container(b"RIFF\x10\x00\x00\x00WEBPVP8 "));
        assert!(!sniff_video_container(b"8BPS\x00\x01"));
        assert!(!sniff_video_container(b""));
    }
}
