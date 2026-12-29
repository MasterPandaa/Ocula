use ocula_core::{
    apply_orientation, parse_orientation, sniff_format, sniff_video_container, validate_dimensions,
    validate_dimensions_with_bpp, DecodedFrame, ExifOrientation, Nv12Frame, MAX_BUFFER_BYTES,
    MAX_DIMENSION,
};
use proptest::prelude::*;

const MAGIC_PREFIXES: &[&[u8]] = &[
    b"RIFF\x00\x00\x00\x00WEBP",
    b"<svg xmlns=\"http://www.w3.org/2000/svg\">",
    b"\xFF\x0A",
    b"\x00\x00\x00\x0CJXL \x0D\x0A\x87\x0A",
    b"8BPS\x00\x01",
    b"\x00\x00\x00\x18ftypheic",
    b"\x00\x00\x00\x18ftypavif",
    b"II*\x00",
    b"MM\x00*",
    b"%PDF-1.7",
    b"%!PS-Adobe-3.0 EPSF-3.0",
    b"\xC5\xD0\xD3\xC6",
    b"\x1A\x45\xDF\xA3",
    b"FLV\x01",
    b"OggS",
    b".RMF\x00\x00\x00\x12",
];

fn all_orientations() -> [ExifOrientation; 8] {
    [
        ExifOrientation::Normal,
        ExifOrientation::FlipHorizontal,
        ExifOrientation::Rotate180,
        ExifOrientation::FlipVertical,
        ExifOrientation::Transpose,
        ExifOrientation::Rotate90,
        ExifOrientation::Transverse,
        ExifOrientation::Rotate270,
    ]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn sniffer_and_exif_never_panic_on_arbitrary_bytes(data in proptest::collection::vec(any::<u8>(), 0..=4096)) {
        let _ = sniff_format(&data);
        let _ = sniff_video_container(&data);
        let _ = parse_orientation(&data);
    }

    #[test]
    fn sniffer_and_exif_never_panic_on_mutated_magic_headers(
        prefix_idx in 0..MAGIC_PREFIXES.len(),
        tail in proptest::collection::vec(any::<u8>(), 0..=1024)
    ) {
        let mut buf = MAGIC_PREFIXES[prefix_idx].to_vec();
        buf.extend_from_slice(&tail);
        let _ = sniff_format(&buf);
        let _ = sniff_video_container(&buf);
        let _ = parse_orientation(&buf);
    }

    #[test]
    fn dimension_and_nv12_guards_never_overflow(
        width in prop_oneof![
            Just(0u32),
            Just(1u32),
            Just(2u32),
            Just(MAX_DIMENSION),
            Just(MAX_DIMENSION.saturating_add(1)),
            Just(u32::MAX),
            any::<u32>(),
        ],
        height in prop_oneof![
            Just(0u32),
            Just(1u32),
            Just(2u32),
            Just(MAX_DIMENSION),
            Just(MAX_DIMENSION.saturating_add(1)),
            Just(u32::MAX),
            any::<u32>(),
        ],
        bpp in prop_oneof![Just(0usize), Just(1usize), Just(4usize), Just(16usize), Just(usize::MAX)],
    ) {
        if let Ok(bytes) = validate_dimensions(width, height) {
            prop_assert!(width > 0 && height > 0);
            prop_assert!(width <= MAX_DIMENSION && height <= MAX_DIMENSION);
            prop_assert!(bytes <= MAX_BUFFER_BYTES);
        }

        if let Ok(bytes) = validate_dimensions_with_bpp(width, height, bpp) {
            prop_assert!(width > 0 && height > 0);
            prop_assert!(bpp > 0);
            prop_assert!(width <= MAX_DIMENSION && height <= MAX_DIMENSION);
            prop_assert!(bytes <= MAX_BUFFER_BYTES);
        }

        let res = Nv12Frame::new(width, height, 0, 0, false, false, Vec::new());
        prop_assert!(res.is_err());
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn apply_orientation_preserves_or_swaps_dims_safely(
        width in 1u32..=16,
        height in 1u32..=16,
        orient_idx in 0usize..8,
        fill in any::<u8>(),
    ) {
        let pixels = vec![fill; (width * height * 4) as usize];
        let frame = DecodedFrame::new_bgra8(width, height, pixels).unwrap();
        let orientation = all_orientations()[orient_idx];
        let rotated = apply_orientation(frame, orientation).unwrap();
        let swaps = matches!(
            orientation,
            ExifOrientation::Transpose
                | ExifOrientation::Rotate90
                | ExifOrientation::Transverse
                | ExifOrientation::Rotate270
        );
        if swaps {
            prop_assert_eq!((rotated.width(), rotated.height()), (height, width));
        } else {
            prop_assert_eq!((rotated.width(), rotated.height()), (width, height));
        }
    }
}
