use windows::core::GUID;

/// COM CLSID for Ocula's `IMFByteStreamHandler` producing `OculaMediaSource`.
pub const CLSID_OCULA_MF_BYTESTREAM_HANDLER: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E601);

/// COM CLSID for Ocula's `IMFTransform` video decoder MFT (D3D11VA + software fallback).
pub const CLSID_OCULA_MF_VIDEO_TRANSFORM: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E602);

/// CoClass identities served by `ocula_mf.dll`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MfClassKind {
    ByteStreamHandler,
    VideoTransform,
}

/// Maps an incoming COM CLSID to the corresponding Ocula Media Foundation class.
pub fn class_for_clsid(clsid: GUID) -> Option<MfClassKind> {
    if clsid == CLSID_OCULA_MF_BYTESTREAM_HANDLER {
        Some(MfClassKind::ByteStreamHandler)
    } else if clsid == CLSID_OCULA_MF_VIDEO_TRANSFORM {
        Some(MfClassKind::VideoTransform)
    } else {
        None
    }
}
