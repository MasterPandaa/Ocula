use windows::core::GUID;

/// COM CLSID for Ocula's `IThumbnailProvider` handler.
pub const CLSID_OCULA_THUMBNAIL_PROVIDER: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E301);

/// COM CLSID for Ocula's `IPropertyStore` handler.
pub const CLSID_OCULA_PROPERTY_STORE: GUID =
    GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E302);
