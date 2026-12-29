use ocula_core::ImageFormat;
use windows::core::GUID;

/// Unified WIC decoder CLSID capable of auto-detecting all supported Ocula image formats.
pub const CLSID_OCULA_WIC_DECODER: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E400);

pub const CLSID_OCULA_WIC_WEBP: GUID = GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E401);
pub const CLSID_OCULA_WIC_SVG: GUID = GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E402);
pub const CLSID_OCULA_WIC_JXL: GUID = GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E403);
pub const CLSID_OCULA_WIC_PSD: GUID = GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E404);
pub const CLSID_OCULA_WIC_HEIF: GUID = GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E405);
pub const CLSID_OCULA_WIC_AVIF: GUID = GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E406);
pub const CLSID_OCULA_WIC_RAW: GUID = GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E407);
pub const CLSID_OCULA_WIC_AI: GUID = GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E408);
pub const CLSID_OCULA_WIC_EPS: GUID = GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E409);

pub const GUID_CONTAINER_OCULA_WEBP: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E501);
pub const GUID_CONTAINER_OCULA_SVG: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E502);
pub const GUID_CONTAINER_OCULA_JXL: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E503);
pub const GUID_CONTAINER_OCULA_PSD: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E504);
pub const GUID_CONTAINER_OCULA_HEIF: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E505);
pub const GUID_CONTAINER_OCULA_AVIF: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E506);
pub const GUID_CONTAINER_OCULA_RAW: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E507);
pub const GUID_CONTAINER_OCULA_AI: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E508);
pub const GUID_CONTAINER_OCULA_EPS: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E509);

/// Resolves a COM CLSID to an optional pinned [`ImageFormat`].
/// Returns `Some(None)` for the unified auto-detecting CLSID, `Some(Some(format))` for
/// format-specific CLSIDs, and `None` for unrecognized CLSIDs.
pub fn format_for_clsid(clsid: GUID) -> Option<Option<ImageFormat>> {
    if clsid == CLSID_OCULA_WIC_DECODER {
        Some(None)
    } else if clsid == CLSID_OCULA_WIC_WEBP {
        Some(Some(ImageFormat::WebP))
    } else if clsid == CLSID_OCULA_WIC_SVG {
        Some(Some(ImageFormat::Svg))
    } else if clsid == CLSID_OCULA_WIC_JXL {
        Some(Some(ImageFormat::Jxl))
    } else if clsid == CLSID_OCULA_WIC_PSD {
        Some(Some(ImageFormat::Psd))
    } else if clsid == CLSID_OCULA_WIC_HEIF {
        Some(Some(ImageFormat::Heif))
    } else if clsid == CLSID_OCULA_WIC_AVIF {
        Some(Some(ImageFormat::Avif))
    } else if clsid == CLSID_OCULA_WIC_RAW {
        Some(Some(ImageFormat::Raw))
    } else if clsid == CLSID_OCULA_WIC_AI {
        Some(Some(ImageFormat::Ai))
    } else if clsid == CLSID_OCULA_WIC_EPS {
        Some(Some(ImageFormat::Eps))
    } else {
        None
    }
}

pub const fn container_guid_for_format(format: ImageFormat) -> GUID {
    match format {
        ImageFormat::WebP => GUID_CONTAINER_OCULA_WEBP,
        ImageFormat::Svg => GUID_CONTAINER_OCULA_SVG,
        ImageFormat::Jxl => GUID_CONTAINER_OCULA_JXL,
        ImageFormat::Psd => GUID_CONTAINER_OCULA_PSD,
        ImageFormat::Heif => GUID_CONTAINER_OCULA_HEIF,
        ImageFormat::Avif => GUID_CONTAINER_OCULA_AVIF,
        ImageFormat::Raw => GUID_CONTAINER_OCULA_RAW,
        ImageFormat::Ai => GUID_CONTAINER_OCULA_AI,
        ImageFormat::Eps => GUID_CONTAINER_OCULA_EPS,
    }
}

pub const fn clsid_for_format(format: ImageFormat) -> GUID {
    match format {
        ImageFormat::WebP => CLSID_OCULA_WIC_WEBP,
        ImageFormat::Svg => CLSID_OCULA_WIC_SVG,
        ImageFormat::Jxl => CLSID_OCULA_WIC_JXL,
        ImageFormat::Psd => CLSID_OCULA_WIC_PSD,
        ImageFormat::Heif => CLSID_OCULA_WIC_HEIF,
        ImageFormat::Avif => CLSID_OCULA_WIC_AVIF,
        ImageFormat::Raw => CLSID_OCULA_WIC_RAW,
        ImageFormat::Ai => CLSID_OCULA_WIC_AI,
        ImageFormat::Eps => CLSID_OCULA_WIC_EPS,
    }
}
