use std::path::PathBuf;

use ocula_core::{DecodeOptions, ImageFormat, OculaError};
use ocula_decoders_image::decode_auto;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn read_fixture(name: &str) -> Vec<u8> {
    std::fs::read(fixture_path(name)).unwrap()
}

#[test]
fn decodes_valid_webp() {
    let data = read_fixture("valid.webp");
    let (format, frame) = decode_auto(&data, &DecodeOptions::default()).unwrap();
    assert_eq!(format, ImageFormat::WebP);
    assert_eq!((frame.width(), frame.height()), (16, 16));
    assert_eq!(frame.byte_len(), 16 * 16 * 4);
}

#[test]
fn decodes_valid_svg_and_respects_max_edge() {
    let data = read_fixture("valid.svg");
    let (format, frame) = decode_auto(&data, &DecodeOptions::default()).unwrap();
    assert_eq!(format, ImageFormat::Svg);
    assert_eq!((frame.width(), frame.height()), (64, 64));
    assert_eq!(&frame.data()[0..4], &[0x3B, 0x29, 0x1E, 0xFF]);

    let scaled_opts = DecodeOptions {
        max_edge: Some(32),
        prefer_thumbnail_fast_path: true,
    };
    let (_, scaled) = decode_auto(&data, &scaled_opts).unwrap();
    assert_eq!((scaled.width(), scaled.height()), (32, 32));
}

#[test]
fn decodes_valid_jxl() {
    let data = read_fixture("valid.jxl");
    let (format, frame) = decode_auto(&data, &DecodeOptions::default()).unwrap();
    assert_eq!(format, ImageFormat::Jxl);
    assert!(frame.width() > 0 && frame.height() > 0);
    assert_eq!(
        frame.byte_len(),
        (frame.width() * frame.height() * 4) as usize
    );
}

#[test]
fn decodes_valid_psd_raw_and_rle() {
    let raw = read_fixture("valid.psd");
    let (format, frame) = decode_auto(&raw, &DecodeOptions::default()).unwrap();
    assert_eq!(format, ImageFormat::Psd);
    assert_eq!((frame.width(), frame.height()), (16, 16));
    assert_eq!(&frame.data()[0..4], &[32, 64, 255, 200]);

    let rle = read_fixture("valid_rle.psd");
    let (rle_format, rle_frame) = decode_auto(&rle, &DecodeOptions::default()).unwrap();
    assert_eq!(rle_format, ImageFormat::Psd);
    assert_eq!((rle_frame.width(), rle_frame.height()), (16, 16));
    assert_eq!(&rle_frame.data()[0..4], &[240, 180, 10, 255]);
}

#[test]
fn decodes_valid_heic_and_avif() {
    let heic = read_fixture("valid.heic");
    let (heic_fmt, heic_frame) = decode_auto(&heic, &DecodeOptions::default()).unwrap();
    assert_eq!(heic_fmt, ImageFormat::Heif);
    assert_eq!((heic_frame.width(), heic_frame.height()), (16, 16));
    assert_eq!(heic_frame.byte_len(), 16 * 16 * 4);

    let avif = read_fixture("valid.avif");
    let (avif_fmt, avif_frame) = decode_auto(&avif, &DecodeOptions::default()).unwrap();
    assert_eq!(avif_fmt, ImageFormat::Avif);
    assert_eq!((avif_frame.width(), avif_frame.height()), (16, 16));
    assert_eq!(avif_frame.byte_len(), 16 * 16 * 4);
}

#[test]
fn decodes_valid_dng_fast_path_and_full() {
    let dng = read_fixture("valid.dng");

    let thumb_opts = DecodeOptions {
        max_edge: Some(256),
        prefer_thumbnail_fast_path: true,
    };
    let (fmt_thumb, thumb_frame) = decode_auto(&dng, &thumb_opts).unwrap();
    assert_eq!(fmt_thumb, ImageFormat::Raw);
    assert_eq!((thumb_frame.width(), thumb_frame.height()), (16, 16));
    // Embedded RGB thumbnail is solid (R=30, G=144, B=255) -> BGRA = [255, 144, 30, 255]
    assert_eq!(&thumb_frame.data()[0..4], &[255, 144, 30, 255]);

    let full_opts = DecodeOptions {
        max_edge: None,
        prefer_thumbnail_fast_path: false,
    };
    let (fmt_full, full_frame) = decode_auto(&dng, &full_opts).unwrap();
    assert_eq!(fmt_full, ImageFormat::Raw);
    assert_eq!((full_frame.width(), full_frame.height()), (16, 16));
    assert_eq!(full_frame.byte_len(), 16 * 16 * 4);
}

#[test]
fn decodes_valid_ai_pdf_and_rejects_non_pdf_ai() {
    let ai = read_fixture("valid.ai");
    let (fmt, frame) = decode_auto(&ai, &DecodeOptions::default()).unwrap();
    assert_eq!(fmt, ImageFormat::Ai);
    assert_eq!((frame.width(), frame.height()), (64, 64));
    assert_eq!(frame.byte_len(), 64 * 64 * 4);

    let legacy = read_fixture("invalid_non_pdf.ai");
    let err = decode_auto(&legacy, &DecodeOptions::default()).unwrap_err();
    assert!(
        matches!(
            err,
            OculaError::DecodeFailed {
                format: "Adobe Illustrator",
                ..
            }
        ),
        "unexpected error for non-PDF AI: {err:?}"
    );
}

#[test]
fn decodes_valid_eps_dos_tiff_and_epsi_and_rejects_no_preview() {
    let eps = read_fixture("valid.eps");
    let (fmt, frame) = decode_auto(&eps, &DecodeOptions::default()).unwrap();
    assert_eq!(fmt, ImageFormat::Eps);
    assert_eq!((frame.width(), frame.height()), (16, 16));
    // Embedded RGB TIFF is solid (R=20, G=200, B=120) -> BGRA = [120, 200, 20, 255]
    assert_eq!(&frame.data()[0..4], &[120, 200, 20, 255]);

    let epsi = read_fixture("valid_epsi.eps");
    let (epsi_fmt, epsi_frame) = decode_auto(&epsi, &DecodeOptions::default()).unwrap();
    assert_eq!(epsi_fmt, ImageFormat::Eps);
    assert_eq!((epsi_frame.width(), epsi_frame.height()), (16, 16));
    assert_eq!(&epsi_frame.data()[0..4], &[0x7F, 0x7F, 0x7F, 0xFF]);

    let no_preview = read_fixture("no_preview.eps");
    let err = decode_auto(&no_preview, &DecodeOptions::default()).unwrap_err();
    assert!(
        matches!(err, OculaError::DecodeFailed { format: "EPS", .. }),
        "unexpected error for no-preview EPS: {err:?}"
    );
}

#[test]
fn decodes_webp_with_exif_rotate_90() {
    let raw = read_fixture("valid.webp");
    assert_eq!(&raw[0..4], b"RIFF");
    assert_eq!(&raw[8..12], b"WEBP");

    let first_chunk_id = &raw[12..16];
    let mut exif = Vec::new();
    exif.extend_from_slice(b"II");
    exif.extend_from_slice(&0x002Au16.to_le_bytes());
    exif.extend_from_slice(&8u32.to_le_bytes());
    exif.extend_from_slice(&1u16.to_le_bytes());
    exif.extend_from_slice(&0x0112u16.to_le_bytes());
    exif.extend_from_slice(&3u16.to_le_bytes());
    exif.extend_from_slice(&1u32.to_le_bytes());
    exif.extend_from_slice(&6u16.to_le_bytes());
    exif.extend_from_slice(&0u16.to_le_bytes());

    let mut body = Vec::new();
    body.extend_from_slice(b"WEBP");
    if first_chunk_id == b"VP8X" {
        body.extend_from_slice(&raw[12..]);
        body[12] |= 0x08;
    } else {
        let mut vp8x_payload = [0u8; 10];
        vp8x_payload[0] = 0x08;
        vp8x_payload[4] = 15;
        vp8x_payload[7] = 15;
        body.extend_from_slice(b"VP8X");
        body.extend_from_slice(&10u32.to_le_bytes());
        body.extend_from_slice(&vp8x_payload);
        body.extend_from_slice(&raw[12..]);
    }
    body.extend_from_slice(b"EXIF");
    body.extend_from_slice(&(exif.len() as u32).to_le_bytes());
    body.extend_from_slice(&exif);
    if exif.len() % 2 == 1 {
        body.push(0);
    }

    let mut webp = Vec::new();
    webp.extend_from_slice(b"RIFF");
    webp.extend_from_slice(&(body.len() as u32).to_le_bytes());
    webp.extend_from_slice(&body);

    let info = ocula_decoders_image::probe_auto(&webp).unwrap();
    assert_eq!(info.orientation, ocula_core::ExifOrientation::Rotate90);

    let (format, frame) = decode_auto(&webp, &DecodeOptions::default()).unwrap();
    assert_eq!(format, ImageFormat::WebP);
    assert_eq!((frame.width(), frame.height()), (16, 16));
}

#[test]
fn rejects_malformed_truncated_and_empty_fixtures() {
    for name in [
        "empty.bin",
        "truncated.webp",
        "truncated.svg",
        "truncated.jxl",
        "truncated.psd",
        "truncated.heic",
        "truncated.avif",
        "truncated.cr2",
        "truncated.dng",
        "truncated.ai",
        "truncated.eps",
    ] {
        let data = read_fixture(name);
        let result = decode_auto(&data, &DecodeOptions::default());
        assert!(
            result.is_err(),
            "expected error for malformed fixture {name}, got Ok"
        );
    }
}

#[test]
fn rejects_decompression_bomb_fixtures() {
    let oversized_psd = read_fixture("bomb_oversized.psd");
    assert!(matches!(
        decode_auto(&oversized_psd, &DecodeOptions::default()),
        Err(OculaError::DimensionsExceeded { .. })
    ));

    let mem_bomb_psd = read_fixture("bomb_memory.psd");
    assert!(matches!(
        decode_auto(&mem_bomb_psd, &DecodeOptions::default()),
        Err(OculaError::MemoryLimitExceeded { .. })
    ));

    let oversized_eps = read_fixture("bomb_oversized.eps");
    assert!(matches!(
        decode_auto(&oversized_eps, &DecodeOptions::default()),
        Err(OculaError::DimensionsExceeded { .. })
    ));
}

fn crc32_ieee(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

fn adler32(bytes: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65521;
    let mut a = 1u32;
    let mut b = 0u32;
    for &byte in bytes {
        a = (a + u32::from(byte)) % MOD_ADLER;
        b = (b + a) % MOD_ADLER;
    }
    (b << 16) | a
}

fn push_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let crc = crc32_ieee(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn build_solid_red_png_4x4() -> Vec<u8> {
    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&4u32.to_be_bytes());
    ihdr.extend_from_slice(&4u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit RGBA
    push_png_chunk(&mut png, b"IHDR", &ihdr);

    // 4 scanlines: filter byte (0) + 4 * RGBA(255, 0, 0, 255).
    let mut raw = Vec::with_capacity(4 * (1 + 4 * 4));
    for _ in 0..4 {
        raw.extend_from_slice(&[
            0, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255, 255, 0, 0, 255,
        ]);
    }
    // Minimal uncompressed zlib stream (RFC 1950 + stored DEFLATE block).
    let mut zlib = vec![0x78, 0x01, 0x01];
    let len = raw.len() as u16;
    zlib.extend_from_slice(&len.to_le_bytes());
    zlib.extend_from_slice(&(!len).to_le_bytes());
    zlib.extend_from_slice(&raw);
    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
    push_png_chunk(&mut png, b"IDAT", &zlib);
    push_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 {
            u32::from(chunk[1])
        } else {
            0
        };
        let b2 = if chunk.len() > 2 {
            u32::from(chunk[2])
        } else {
            0
        };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

#[test]
fn svg_blocks_local_file_href_and_allows_data_url() {
    let png_bytes = build_solid_red_png_4x4();
    let temp_path =
        std::env::temp_dir().join(format!("ocula_f16_secret_{}.png", std::process::id()));
    std::fs::write(&temp_path, &png_bytes).unwrap();
    let fwd_path = temp_path.to_string_lossy().replace('\\', "/");

    let local_svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><image href="{fwd_path}" width="16" height="16"/></svg>"#
    );
    let file_url_svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><image href="file:///{fwd_path}" width="16" height="16"/></svg>"#
    );
    let remote_svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><image href="https://127.0.0.1/blocked.png" width="16" height="16"/></svg>"#;
    let data_url = format!("data:image/png;base64,{}", base64_encode(&png_bytes));
    let data_svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><image href="{data_url}" width="16" height="16"/></svg>"#
    );

    // Reproduce vulnerability with default usvg Options (resources_dir: None still reads absolute paths).
    let default_tree =
        resvg::usvg::Tree::from_data(local_svg.as_bytes(), &resvg::usvg::Options::default())
            .unwrap();
    let mut default_pixmap = resvg::tiny_skia::Pixmap::new(16, 16).unwrap();
    resvg::render(
        &default_tree,
        resvg::tiny_skia::Transform::default(),
        &mut default_pixmap.as_mut(),
    );
    let default_has_red = default_pixmap
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .any(|p| p[0] > 200 && p[3] > 200);
    assert!(
        default_has_red,
        "expected default usvg resolver to reproduce local file read"
    );

    // Verify hardened SvgDecoder blocks local paths, file:///, and external URLs.
    for (label, svg) in [
        ("absolute local path", local_svg.as_bytes()),
        ("file:// URL", file_url_svg.as_bytes()),
        ("https:// URL", remote_svg.as_bytes()),
    ] {
        let (fmt, frame) = decode_auto(svg, &DecodeOptions::default()).unwrap();
        assert_eq!(fmt, ImageFormat::Svg, "{label}");
        let leaked_any = frame
            .data()
            .as_chunks::<4>()
            .0
            .iter()
            .any(|bgra| bgra[3] != 0);
        assert!(
            !leaked_any,
            "SvgDecoder unexpectedly rendered pixels for blocked {label}"
        );
    }

    // Verify inline data: URLs still render properly.
    let (fmt, data_frame) = decode_auto(data_svg.as_bytes(), &DecodeOptions::default()).unwrap();
    assert_eq!(fmt, ImageFormat::Svg);
    let has_red_bgra = data_frame
        .data()
        .as_chunks::<4>()
        .0
        .iter()
        .any(|bgra| bgra[2] > 200 && bgra[3] > 200);
    assert!(has_red_bgra, "expected data: URL PNG to render red pixels");

    let _ = std::fs::remove_file(&temp_path);
}
