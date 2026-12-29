use std::fmt::Write as _;
use std::path::Path;

use windows::core::GUID;
use windows::Win32::Media::MediaFoundation::{
    MFVideoFormat_AV1, MFVideoFormat_H264, MFVideoFormat_HEVC, MFVideoFormat_MPEG2,
    MFVideoFormat_VP90,
};

pub const PRODUCT_VERSION: &str = "0.1.0.0";
pub const WIC_SPEC_VERSION: &str = "1.0.0.0";
pub const AUTHOR_NAME: &str = "Ocula Contributors";
pub const VENDOR_GUID_STR: &str = "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E000}";

pub const CLSID_SHELL_THUMBNAIL_STR: &str = "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E301}";
pub const CLSID_SHELL_PROPERTY_STR: &str = "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E302}";
pub const CLSID_WIC_AUTO_STR: &str = "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E400}";
pub const CLSID_MF_BSH_STR: &str = "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E601}";
pub const CLSID_MF_MFT_STR: &str = "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E602}";

pub const CLSID_MF_MFT: GUID = GUID::from_u128(0x7F4B_2C10_9D3E_4A81_B6E2_1C5A_8D90_E602);
pub const CATID_WIC_BITMAP_DECODERS_STR: &str = "{7ED96837-96F0-4812-B211-F13C24117ED3}";
pub const WIC_PIXEL_FORMAT_32BPP_BGRA_STR: &str = "{6FDDC324-4E03-4BFE-B185-3D77768DC90F}";
pub const SHELL_THUMBNAIL_HANDLER_GUID: &str = "{E357FCCD-A995-4576-B01F-234630154E96}";
pub const BACKUP_ROOT_SUBKEY: &str = r"Software\Ocula\Backup";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    User,
    Machine,
}

impl Scope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Machine => "machine",
        }
    }

    pub const fn root_name(self) -> &'static str {
        match self {
            Self::User => "HKCU",
            Self::Machine => "HKLM",
        }
    }

    pub const fn reg_root_name(self) -> &'static str {
        match self {
            Self::User => "HKEY_CURRENT_USER",
            Self::Machine => "HKEY_LOCAL_MACHINE",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Text,
    Reg,
    Wix,
    Inno,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegValueData {
    Sz(String),
    Dword(u32),
    Binary(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegEntry {
    /// Subkey path relative to HKCU or HKLM (always starts under `Software\...`).
    pub subkey: String,
    /// Value name (`None` means the key's `(Default)` value).
    pub name: Option<String>,
    /// Value payload.
    pub data: RegValueData,
    /// If true, uninstall only removes this value when its current data matches `data`.
    pub guarded_uninstall: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct WicPattern {
    pub position: u32,
    pub pattern: &'static [u8],
    pub mask: &'static [u8],
}

#[derive(Debug, Clone, Copy)]
pub struct WicDecoderSpec {
    pub clsid: &'static str,
    pub container_guid: &'static str,
    pub friendly_name: &'static str,
    pub file_extensions: &'static str,
    pub mime_types: &'static str,
    pub patterns: &'static [WicPattern],
}

#[derive(Debug, Clone, Copy)]
pub struct ComClassSpec {
    pub clsid: &'static str,
    pub display_name: &'static str,
    pub dll_name: &'static str,
    pub threading_model: &'static str,
    pub use_surrogate: bool,
}

pub const COM_CLASSES: &[ComClassSpec] = &[
    ComClassSpec {
        clsid: CLSID_SHELL_THUMBNAIL_STR,
        display_name: "Ocula Thumbnail Provider",
        dll_name: "ocula_shell.dll",
        threading_model: "Both",
        use_surrogate: false,
    },
    ComClassSpec {
        clsid: CLSID_SHELL_PROPERTY_STR,
        display_name: "Ocula Property Store",
        dll_name: "ocula_shell.dll",
        threading_model: "Both",
        use_surrogate: false,
    },
    ComClassSpec {
        clsid: CLSID_WIC_AUTO_STR,
        display_name: "Ocula WIC Auto Decoder",
        dll_name: "ocula_wic.dll",
        threading_model: "Both",
        use_surrogate: false,
    },
    ComClassSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E401}",
        display_name: "Ocula WebP WIC Decoder",
        dll_name: "ocula_wic.dll",
        threading_model: "Both",
        use_surrogate: false,
    },
    ComClassSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E402}",
        display_name: "Ocula SVG WIC Decoder",
        dll_name: "ocula_wic.dll",
        threading_model: "Both",
        use_surrogate: false,
    },
    ComClassSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E403}",
        display_name: "Ocula JPEG XL WIC Decoder",
        dll_name: "ocula_wic.dll",
        threading_model: "Both",
        use_surrogate: false,
    },
    ComClassSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E404}",
        display_name: "Ocula PSD WIC Decoder",
        dll_name: "ocula_wic.dll",
        threading_model: "Both",
        use_surrogate: false,
    },
    ComClassSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E405}",
        display_name: "Ocula HEIF WIC Decoder",
        dll_name: "ocula_wic.dll",
        threading_model: "Both",
        use_surrogate: false,
    },
    ComClassSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E406}",
        display_name: "Ocula AVIF WIC Decoder",
        dll_name: "ocula_wic.dll",
        threading_model: "Both",
        use_surrogate: false,
    },
    ComClassSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E407}",
        display_name: "Ocula RAW WIC Decoder",
        dll_name: "ocula_wic.dll",
        threading_model: "Both",
        use_surrogate: false,
    },
    ComClassSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E408}",
        display_name: "Ocula AI WIC Decoder",
        dll_name: "ocula_wic.dll",
        threading_model: "Both",
        use_surrogate: false,
    },
    ComClassSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E409}",
        display_name: "Ocula EPS WIC Decoder",
        dll_name: "ocula_wic.dll",
        threading_model: "Both",
        use_surrogate: false,
    },
    ComClassSpec {
        clsid: CLSID_MF_BSH_STR,
        display_name: "Ocula Media Foundation Byte Stream Handler",
        dll_name: "ocula_mf.dll",
        threading_model: "Both",
        use_surrogate: false,
    },
    ComClassSpec {
        clsid: CLSID_MF_MFT_STR,
        display_name: "Ocula Media Foundation Video Decoder MFT",
        dll_name: "ocula_mf.dll",
        threading_model: "Both",
        use_surrogate: false,
    },
];

pub const IMAGE_EXTENSIONS: &[&str] = &[
    ".webp", ".svg", ".svgz", ".jxl", ".psd", ".psb", ".heic", ".heif", ".avif", ".cr2", ".cr3",
    ".nef", ".arw", ".dng", ".orf", ".rw2", ".ai", ".eps",
];

/// Video extensions registered for Explorer Shell thumbnail/property handlers.
/// Includes `.mp4` and `.mov` so ProRes, DNxHR, HEVC, and AV1 render thumbnails while
/// Windows' original `ShellEx` values are backed up and restored cleanly on uninstall.
pub const VIDEO_EXTENSIONS: &[&str] = &[
    ".mp4", ".mov", ".mkv", ".webm", ".flv", ".ogv", ".mxf", ".rmvb", ".rm", ".vob", ".m2ts",
    ".ts", ".mpg", ".mpeg",
];

/// Video containers lacking a built-in Windows Media Foundation demuxer.
/// Containers that Windows already demuxes natively (`.mkv`, `.webm`, `.mpg`, `.mpeg`,
/// `.vob`, `.ts`, `.m2ts`, `.mp4`, `.mov`) are intentionally excluded so native audio
/// tracks keep playing seamlessly while Ocula's MFT decodes unsupported video codecs.
pub const MF_BYTESTREAM_EXTENSIONS: &[&str] = &[".flv", ".ogv", ".rmvb", ".rm", ".mxf"];

pub const EXTENSION_CONTENT_TYPES: &[(&str, &str)] = &[
    (".webp", "image/webp"),
    (".svg", "image/svg+xml"),
    (".svgz", "image/svg+xml"),
    (".jxl", "image/jxl"),
    (".psd", "image/vnd.adobe.photoshop"),
    (".psb", "image/vnd.adobe.photoshop"),
    (".heic", "image/heic"),
    (".heif", "image/heif"),
    (".avif", "image/avif"),
    (".cr2", "image/x-dcraw"),
    (".cr3", "image/x-dcraw"),
    (".nef", "image/x-dcraw"),
    (".arw", "image/x-dcraw"),
    (".dng", "image/x-dcraw"),
    (".orf", "image/x-dcraw"),
    (".rw2", "image/x-dcraw"),
    (".ai", "application/illustrator"),
    (".eps", "application/postscript"),
    (".mp4", "video/mp4"),
    (".mov", "video/quicktime"),
    (".mkv", "video/x-matroska"),
    (".webm", "video/webm"),
    (".flv", "video/x-flv"),
    (".ogv", "video/ogg"),
    (".mxf", "application/mxf"),
    (".rmvb", "application/vnd.rn-realmedia-vbr"),
    (".rm", "application/vnd.rn-realmedia"),
    (".vob", "video/mpeg"),
    (".m2ts", "video/mp2t"),
    (".ts", "video/mp2t"),
    (".mpg", "video/mpeg"),
    (".mpeg", "video/mpeg"),
];

/// Produces a deterministic backup value name under [`BACKUP_ROOT_SUBKEY`] for a guarded registry entry.
pub fn backup_value_name(subkey: &str, name: Option<&str>) -> String {
    let sanitized_key = subkey.replace('\\', "|");
    let value_label = name.unwrap_or("@");
    format!("{sanitized_key}::{value_label}")
}

pub const WIC_DECODERS: &[WicDecoderSpec] = &[
    WicDecoderSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E401}",
        container_guid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E501}",
        friendly_name: "Ocula WebP Decoder",
        file_extensions: ".webp",
        mime_types: "image/webp",
        patterns: &[WicPattern {
            position: 0,
            pattern: b"RIFF\0\0\0\0WEBP",
            mask: &[
                0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0xFF, 0xFF,
            ],
        }],
    },
    WicDecoderSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E402}",
        container_guid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E502}",
        friendly_name: "Ocula SVG Decoder",
        file_extensions: ".svg,.svgz",
        mime_types: "image/svg+xml",
        patterns: &[
            WicPattern {
                position: 0,
                pattern: b"<svg",
                mask: &[0xFF, 0xDF, 0xDF, 0xDF],
            },
            WicPattern {
                position: 0,
                pattern: b"<?xml",
                mask: &[0xFF, 0xFF, 0xDF, 0xDF, 0xDF],
            },
        ],
    },
    WicDecoderSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E403}",
        container_guid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E503}",
        friendly_name: "Ocula JPEG XL Decoder",
        file_extensions: ".jxl",
        mime_types: "image/jxl",
        patterns: &[
            WicPattern {
                position: 0,
                pattern: &[0xFF, 0x0A],
                mask: &[0xFF, 0xFF],
            },
            WicPattern {
                position: 0,
                pattern: &[
                    0x00, 0x00, 0x00, 0x0C, b'J', b'X', b'L', b' ', 0x0D, 0x0A, 0x87, 0x0A,
                ],
                mask: &[
                    0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
                ],
            },
        ],
    },
    WicDecoderSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E404}",
        container_guid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E504}",
        friendly_name: "Ocula PSD Decoder",
        file_extensions: ".psd,.psb",
        mime_types: "image/vnd.adobe.photoshop",
        patterns: &[
            WicPattern {
                position: 0,
                pattern: b"8BPS\x00\x01",
                mask: &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
            },
            WicPattern {
                position: 0,
                pattern: b"8BPS\x00\x02",
                mask: &[0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF],
            },
        ],
    },
    WicDecoderSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E405}",
        container_guid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E505}",
        friendly_name: "Ocula HEIF Decoder",
        file_extensions: ".heic,.heif",
        mime_types: "image/heic,image/heif",
        patterns: &[
            WicPattern {
                position: 4,
                pattern: b"ftypheic",
                mask: &[0xFF; 8],
            },
            WicPattern {
                position: 4,
                pattern: b"ftypheix",
                mask: &[0xFF; 8],
            },
            WicPattern {
                position: 4,
                pattern: b"ftypmif1",
                mask: &[0xFF; 8],
            },
            WicPattern {
                position: 4,
                pattern: b"ftypmsf1",
                mask: &[0xFF; 8],
            },
            WicPattern {
                position: 4,
                pattern: b"ftyphevc",
                mask: &[0xFF; 8],
            },
            WicPattern {
                position: 4,
                pattern: b"ftypheim",
                mask: &[0xFF; 8],
            },
            WicPattern {
                position: 4,
                pattern: b"ftypheis",
                mask: &[0xFF; 8],
            },
            WicPattern {
                position: 4,
                pattern: b"ftypmif3",
                mask: &[0xFF; 8],
            },
        ],
    },
    WicDecoderSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E406}",
        container_guid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E506}",
        friendly_name: "Ocula AVIF Decoder",
        file_extensions: ".avif",
        mime_types: "image/avif",
        patterns: &[
            WicPattern {
                position: 4,
                pattern: b"ftypavif",
                mask: &[0xFF; 8],
            },
            WicPattern {
                position: 4,
                pattern: b"ftypavis",
                mask: &[0xFF; 8],
            },
        ],
    },
    WicDecoderSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E407}",
        container_guid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E507}",
        friendly_name: "Ocula RAW Camera Decoder",
        file_extensions: ".cr2,.cr3,.nef,.arw,.dng,.orf,.rw2",
        mime_types: "image/x-dcraw",
        patterns: &[
            WicPattern {
                position: 0,
                pattern: b"II*\0\0\0\0\0CR",
                mask: &[0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xFF],
            },
            WicPattern {
                position: 4,
                pattern: b"ftypcrx ",
                mask: &[0xFF; 8],
            },
            WicPattern {
                position: 0,
                pattern: b"IIRO",
                mask: &[0xFF; 4],
            },
            WicPattern {
                position: 0,
                pattern: b"IIU\0",
                mask: &[0xFF; 4],
            },
            WicPattern {
                position: 0,
                pattern: b"II*\0",
                mask: &[0xFF; 4],
            },
        ],
    },
    WicDecoderSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E408}",
        container_guid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E508}",
        friendly_name: "Ocula Adobe Illustrator Decoder",
        file_extensions: ".ai",
        mime_types: "application/illustrator",
        patterns: &[
            WicPattern {
                position: 0,
                pattern: b"%PDF-",
                mask: &[0xFF; 5],
            },
            WicPattern {
                position: 0,
                pattern: b"%!PS-Adobe-",
                mask: &[0xFF; 11],
            },
        ],
    },
    WicDecoderSpec {
        clsid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E409}",
        container_guid: "{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E509}",
        friendly_name: "Ocula EPS Decoder",
        file_extensions: ".eps",
        mime_types: "application/postscript",
        patterns: &[
            WicPattern {
                position: 0,
                pattern: &[0xC5, 0xD0, 0xD3, 0xC6],
                mask: &[0xFF; 4],
            },
            WicPattern {
                position: 0,
                pattern: b"%!PS-Adobe-",
                mask: &[0xFF; 11],
            },
        ],
    },
];

pub const fn mf_fourcc_guid(fourcc: [u8; 4]) -> GUID {
    let data1 = u32::from_le_bytes(fourcc);
    GUID::from_values(
        data1,
        0x0000,
        0x0010,
        [0x80, 0x00, 0x00, 0xAA, 0x00, 0x38, 0x9B, 0x71],
    )
}

pub fn mft_input_subtypes() -> [GUID; 17] {
    [
        MFVideoFormat_HEVC,
        MFVideoFormat_AV1,
        MFVideoFormat_VP90,
        MFVideoFormat_MPEG2,
        MFVideoFormat_H264,
        mf_fourcc_guid(*b"FLV1"),
        mf_fourcc_guid(*b"VP6F"),
        mf_fourcc_guid(*b"apcn"),
        mf_fourcc_guid(*b"apch"),
        mf_fourcc_guid(*b"ap4h"),
        mf_fourcc_guid(*b"apcs"),
        mf_fourcc_guid(*b"apco"),
        mf_fourcc_guid(*b"ap4x"),
        mf_fourcc_guid(*b"AVdn"),
        mf_fourcc_guid(*b"RV30"),
        mf_fourcc_guid(*b"RV40"),
        mf_fourcc_guid(*b"THEO"),
    ]
}

fn push_sz(
    entries: &mut Vec<RegEntry>,
    subkey: String,
    name: Option<&str>,
    value: impl Into<String>,
) {
    entries.push(RegEntry {
        subkey,
        name: name.map(ToOwned::to_owned),
        data: RegValueData::Sz(value.into()),
        guarded_uninstall: false,
    });
}

fn push_guarded_sz(
    entries: &mut Vec<RegEntry>,
    subkey: String,
    name: Option<&str>,
    value: impl Into<String>,
) {
    entries.push(RegEntry {
        subkey,
        name: name.map(ToOwned::to_owned),
        data: RegValueData::Sz(value.into()),
        guarded_uninstall: true,
    });
}

/// Builds the complete, deterministic list of registry entries for Ocula.
pub fn build_registry_entries(scope: Scope, install_dir: &Path) -> Vec<RegEntry> {
    let mut entries = Vec::new();
    let dir_str = install_dir.to_string_lossy();

    // 1. COM Classes (InprocServer32 + AppID DllSurrogate for Shell handlers).
    for cls in COM_CLASSES {
        let clsid_key = format!(r"Software\Classes\CLSID\{}", cls.clsid);
        let inproc_key = format!(r"{clsid_key}\InprocServer32");
        let dll_path = format!(
            r"{}\{}",
            dir_str.trim_end_matches(['\\', '/']),
            cls.dll_name
        );

        push_sz(&mut entries, clsid_key.clone(), None, cls.display_name);
        push_sz(&mut entries, inproc_key.clone(), None, dll_path);
        push_sz(
            &mut entries,
            inproc_key,
            Some("ThreadingModel"),
            cls.threading_model,
        );

        if cls.clsid == CLSID_SHELL_PROPERTY_STR {
            entries.push(RegEntry {
                subkey: clsid_key.clone(),
                name: Some("ManualSafeSave".to_owned()),
                data: RegValueData::Dword(1),
                guarded_uninstall: false,
            });
        }

        if cls.use_surrogate {
            push_sz(&mut entries, clsid_key, Some("AppID"), cls.clsid);
            let appid_key = format!(r"Software\Classes\AppID\{}", cls.clsid);
            push_sz(&mut entries, appid_key.clone(), None, cls.display_name);
            // Empty DllSurrogate instructs COM to host the DLL in isolated dllhost.exe.
            push_sz(&mut entries, appid_key, Some("DllSurrogate"), "");
        }
    }

    // 2. WIC Bitmap Decoders category & binary magic-byte patterns.
    for wic in WIC_DECODERS {
        let inst_key = format!(
            r"Software\Classes\CLSID\{CATID_WIC_BITMAP_DECODERS_STR}\Instance\{}",
            wic.clsid
        );
        push_sz(&mut entries, inst_key.clone(), Some("CLSID"), wic.clsid);
        push_sz(
            &mut entries,
            inst_key,
            Some("FriendlyName"),
            wic.friendly_name,
        );

        let clsid_key = format!(r"Software\Classes\CLSID\{}", wic.clsid);
        push_sz(&mut entries, clsid_key.clone(), Some("Author"), AUTHOR_NAME);
        push_sz(
            &mut entries,
            clsid_key.clone(),
            Some("Vendor"),
            VENDOR_GUID_STR,
        );
        push_sz(
            &mut entries,
            clsid_key.clone(),
            Some("Description"),
            wic.friendly_name,
        );
        push_sz(
            &mut entries,
            clsid_key.clone(),
            Some("FriendlyName"),
            wic.friendly_name,
        );
        push_sz(
            &mut entries,
            clsid_key.clone(),
            Some("Version"),
            PRODUCT_VERSION,
        );
        push_sz(
            &mut entries,
            clsid_key.clone(),
            Some("SpecVersion"),
            WIC_SPEC_VERSION,
        );
        push_sz(
            &mut entries,
            clsid_key.clone(),
            Some("ColorManagementVersion"),
            WIC_SPEC_VERSION,
        );
        push_sz(
            &mut entries,
            clsid_key.clone(),
            Some("ContainerFormat"),
            wic.container_guid,
        );
        push_sz(
            &mut entries,
            clsid_key.clone(),
            Some("FileExtensions"),
            wic.file_extensions,
        );
        push_sz(
            &mut entries,
            clsid_key.clone(),
            Some("MimeTypes"),
            wic.mime_types,
        );
        // Priority 0 is WIC's highest tier (scale 0..=10, lower wins), ensuring Ocula takes
        // precedence over broken Store-stub decoders (priority 10) while still returning 0
        // from QueryCapability for unrelated formats (JPEG/PNG/plain TIFF/plain PDF).
        // Note: Do NOT write `Flags = 1` (WICComponentSigned), which makes windowscodecs.dll
        // reject unsigned builds with 0x88982F8B (WINCODEC_ERR_COMPONENTINITIALIZEFAILURE).
        entries.push(RegEntry {
            subkey: clsid_key.clone(),
            name: Some("ArbitrationPriority".to_owned()),
            data: RegValueData::Dword(0),
            guarded_uninstall: false,
        });
        for flag in ["SupportAnimation", "SupportChromaKey", "SupportMultiframe"] {
            entries.push(RegEntry {
                subkey: clsid_key.clone(),
                name: Some(flag.to_owned()),
                data: RegValueData::Dword(0),
                guarded_uninstall: false,
            });
        }
        entries.push(RegEntry {
            subkey: clsid_key.clone(),
            name: Some("SupportLossless".to_owned()),
            data: RegValueData::Dword(1),
            guarded_uninstall: false,
        });

        let fmt_key = format!(r"{clsid_key}\Formats\{WIC_PIXEL_FORMAT_32BPP_BGRA_STR}");
        push_sz(&mut entries, fmt_key, None, "");

        for (idx, pat) in wic.patterns.iter().enumerate() {
            let pat_key = format!(r"{clsid_key}\Patterns\{idx}");
            entries.push(RegEntry {
                subkey: pat_key.clone(),
                name: Some("Position".to_owned()),
                data: RegValueData::Dword(pat.position),
                guarded_uninstall: false,
            });
            entries.push(RegEntry {
                subkey: pat_key.clone(),
                name: Some("Length".to_owned()),
                data: RegValueData::Dword(pat.pattern.len() as u32),
                guarded_uninstall: false,
            });
            entries.push(RegEntry {
                subkey: pat_key.clone(),
                name: Some("EndOfStream".to_owned()),
                data: RegValueData::Dword(0),
                guarded_uninstall: false,
            });
            entries.push(RegEntry {
                subkey: pat_key.clone(),
                name: Some("Pattern".to_owned()),
                data: RegValueData::Binary(pat.pattern.to_vec()),
                guarded_uninstall: false,
            });
            entries.push(RegEntry {
                subkey: pat_key,
                name: Some("Mask".to_owned()),
                data: RegValueData::Binary(pat.mask.to_vec()),
                guarded_uninstall: false,
            });
        }
    }

    // 3. Explorer Shell Extensions (ThumbnailProvider + non-hijacking PerceivedType).
    for ext in IMAGE_EXTENSIONS {
        let shellex = format!(r"Software\Classes\{ext}\ShellEx\{SHELL_THUMBNAIL_HANDLER_GUID}");
        push_guarded_sz(&mut entries, shellex, None, CLSID_SHELL_THUMBNAIL_STR);
        push_guarded_sz(
            &mut entries,
            format!(r"Software\Classes\{ext}"),
            Some("PerceivedType"),
            "image",
        );
    }
    for ext in VIDEO_EXTENSIONS {
        let shellex = format!(r"Software\Classes\{ext}\ShellEx\{SHELL_THUMBNAIL_HANDLER_GUID}");
        push_guarded_sz(&mut entries, shellex, None, CLSID_SHELL_THUMBNAIL_STR);
        push_guarded_sz(
            &mut entries,
            format!(r"Software\Classes\{ext}"),
            Some("PerceivedType"),
            "video",
        );
    }

    // 3b. Guarded MIME Content Type metadata (never overrides existing user ProgID or UserChoice).
    for &(ext, mime) in EXTENSION_CONTENT_TYPES {
        push_guarded_sz(
            &mut entries,
            format!(r"Software\Classes\{ext}"),
            Some("Content Type"),
            mime,
        );
    }

    // 4. Media Foundation ByteStreamHandlers only for containers lacking a built-in Windows demuxer.
    for ext in MF_BYTESTREAM_EXTENSIONS {
        push_guarded_sz(
            &mut entries,
            format!(r"Software\Microsoft\Windows Media Foundation\ByteStreamHandlers\{ext}"),
            Some(CLSID_MF_BSH_STR),
            "Ocula Media Foundation Byte Stream Handler",
        );
    }

    // 5. Machine-scoped Shell PropertyHandlers & Approved extensions list.
    if scope == Scope::Machine {
        for ext in IMAGE_EXTENSIONS.iter().chain(VIDEO_EXTENSIONS.iter()) {
            push_guarded_sz(
                &mut entries,
                format!(
                    r"Software\Microsoft\Windows\CurrentVersion\PropertySystem\PropertyHandlers\{ext}"
                ),
                None,
                CLSID_SHELL_PROPERTY_STR,
            );
        }
        push_guarded_sz(
            &mut entries,
            r"Software\Microsoft\Windows\CurrentVersion\Shell Extensions\Approved".to_owned(),
            Some(CLSID_SHELL_THUMBNAIL_STR),
            "Ocula Thumbnail Provider",
        );
        push_guarded_sz(
            &mut entries,
            r"Software\Microsoft\Windows\CurrentVersion\Shell Extensions\Approved".to_owned(),
            Some(CLSID_SHELL_PROPERTY_STR),
            "Ocula Property Store",
        );
    }

    entries
}

/// Owned subkeys safe to delete recursively on uninstall.
pub fn owned_subkeys_to_remove() -> Vec<String> {
    let mut keys = Vec::new();
    for cls in COM_CLASSES {
        keys.push(format!(r"Software\Classes\CLSID\{}", cls.clsid));
        if cls.use_surrogate {
            keys.push(format!(r"Software\Classes\AppID\{}", cls.clsid));
        }
    }
    for wic in WIC_DECODERS {
        keys.push(format!(
            r"Software\Classes\CLSID\{CATID_WIC_BITMAP_DECODERS_STR}\Instance\{}",
            wic.clsid
        ));
    }
    keys
}

fn reg_escape_string(value: &str) -> String {
    value.replace('\\', r"\\").replace('"', r#"\""#)
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn hex_bytes(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (idx, b) in bytes.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn hex_bytes_plain(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

pub fn export_plan(scope: Scope, install_dir: &Path, format: ExportFormat) -> String {
    let entries = build_registry_entries(scope, install_dir);
    let mut out = String::new();

    match format {
        ExportFormat::Text => {
            let _ = writeln!(
                out,
                "Ocula Registration Plan (scope={}, root={}, entries={})",
                scope.as_str(),
                scope.root_name(),
                entries.len()
            );
            for entry in &entries {
                let name = entry.name.as_deref().unwrap_or("(Default)");
                let value = match &entry.data {
                    RegValueData::Sz(s) => format!("REG_SZ \"{s}\""),
                    RegValueData::Dword(v) => format!("REG_DWORD 0x{v:08X}"),
                    RegValueData::Binary(b) => format!("REG_BINARY [{}]", hex_bytes(b)),
                };
                let guard = if entry.guarded_uninstall {
                    " [guarded]"
                } else {
                    ""
                };
                let _ = writeln!(
                    out,
                    "  {}\\{} :: {name} = {value}{guard}",
                    scope.root_name(),
                    entry.subkey
                );
            }
            if scope == Scope::Machine {
                let _ = writeln!(
                    out,
                    "  MFTRegister: {CLSID_MF_MFT_STR} (videoDecoder, {} input subtypes -> NV12)",
                    mft_input_subtypes().len()
                );
            }
        }
        ExportFormat::Reg => {
            let _ = writeln!(out, "Windows Registry Editor Version 5.00\n");
            let mut last_key = "";
            for entry in &entries {
                if entry.subkey != last_key {
                    let _ = writeln!(out, "\n[{}\\{}]", scope.reg_root_name(), entry.subkey);
                    last_key = &entry.subkey;
                }
                let lhs = match &entry.name {
                    Some(n) => format!("\"{}\"", reg_escape_string(n)),
                    None => "@".to_owned(),
                };
                match &entry.data {
                    RegValueData::Sz(s) => {
                        let _ = writeln!(out, "{lhs}=\"{}\"", reg_escape_string(s));
                    }
                    RegValueData::Dword(v) => {
                        let _ = writeln!(out, "{lhs}=dword:{v:08x}");
                    }
                    RegValueData::Binary(b) => {
                        let _ = writeln!(out, "{lhs}=hex:{}", hex_bytes(b));
                    }
                }
            }
        }
        ExportFormat::Wix => {
            let root = scope.root_name();
            let _ = writeln!(
                out,
                "<!-- Generated by ocula-ctl export-plan --format wix -->"
            );
            let _ = writeln!(out, "<Fragment>");
            let _ = writeln!(out, "  <ComponentGroup Id=\"OculaRegistry\">");
            let _ = writeln!(
                out,
                "    <Component Id=\"OculaRegistryEntries\" Guid=\"*\">"
            );
            for (idx, entry) in entries.iter().enumerate() {
                let name_attr = match &entry.name {
                    Some(n) => format!(" Name=\"{}\"", xml_escape(n)),
                    None => String::new(),
                };
                let (ty, val) = match &entry.data {
                    RegValueData::Sz(s) => ("string", xml_escape(s)),
                    RegValueData::Dword(v) => ("integer", v.to_string()),
                    RegValueData::Binary(b) => ("binary", hex_bytes_plain(b)),
                };
                let _ = writeln!(
                    out,
                    "      <RegistryValue Id=\"OculaReg{idx}\" Root=\"{root}\" Key=\"{}\"{name_attr} Type=\"{ty}\" Value=\"{val}\" />",
                    xml_escape(&entry.subkey)
                );
            }
            let _ = writeln!(out, "    </Component>");
            let _ = writeln!(out, "  </ComponentGroup>");
            let _ = writeln!(out, "</Fragment>");
        }
        ExportFormat::Inno => {
            let root = scope.root_name();
            let _ = writeln!(out, "; Generated by ocula-ctl export-plan --format inno");
            let _ = writeln!(out, "[Registry]");
            for entry in &entries {
                let (val_type, val_data) = match &entry.data {
                    RegValueData::Sz(s) => ("string", s.replace('"', "\"\"")),
                    RegValueData::Dword(v) => ("dword", format!("${v:08X}")),
                    RegValueData::Binary(b) => ("binary", hex_bytes_plain(b)),
                };
                let val_name = entry.name.as_deref().unwrap_or("");
                let _ = writeln!(
                    out,
                    "Root: {root}; Subkey: \"{}\"; ValueType: {val_type}; ValueName: \"{val_name}\"; ValueData: \"{val_data}\"; Flags: uninsdeletevalue",
                    entry.subkey
                );
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spec_covers_all_required_formats_and_patterns() {
        assert_eq!(WIC_DECODERS.len(), 9);
        assert_eq!(COM_CLASSES.len(), 14);
        assert_eq!(mft_input_subtypes().len(), 17);

        for ext in [
            ".heic", ".heif", ".webp", ".avif", ".cr2", ".cr3", ".nef", ".arw", ".dng", ".orf",
            ".rw2", ".psd", ".ai", ".eps", ".svg", ".jxl",
        ] {
            assert!(
                IMAGE_EXTENSIONS.contains(&ext),
                "missing image extension {ext}"
            );
        }

        for ext in [
            ".mp4", ".mov", ".mkv", ".webm", ".flv", ".ogv", ".mxf", ".rmvb", ".rm", ".vob",
            ".m2ts", ".ts", ".mpg", ".mpeg",
        ] {
            assert!(
                VIDEO_EXTENSIONS.contains(&ext),
                "missing video extension {ext}"
            );
        }

        // Built-in Windows MF demuxer formats must stay untouched so native audio tracks work.
        for native_ext in [
            ".mkv", ".webm", ".mpg", ".mpeg", ".vob", ".ts", ".m2ts", ".mp4", ".mov",
        ] {
            assert!(
                !MF_BYTESTREAM_EXTENSIONS.contains(&native_ext),
                "unexpected ByteStreamHandler override for {native_ext}"
            );
        }
        assert_eq!(MF_BYTESTREAM_EXTENSIONS.len(), 5);
        assert_eq!(
            EXTENSION_CONTENT_TYPES.len(),
            IMAGE_EXTENSIONS.len() + VIDEO_EXTENSIONS.len()
        );
        assert!(backup_value_name(r"Software\Classes\.webp", None).contains(".webp::@"));

        for wic in WIC_DECODERS {
            assert!(!wic.patterns.is_empty(), "empty patterns for {}", wic.clsid);
            for pat in wic.patterns {
                assert_eq!(
                    pat.pattern.len(),
                    pat.mask.len(),
                    "pattern/mask length mismatch for {}",
                    wic.friendly_name
                );
            }
        }
    }

    #[test]
    fn exports_all_formats_deterministically() {
        let dir = Path::new(r"C:\Program Files\Ocula");
        let text = export_plan(Scope::Machine, dir, ExportFormat::Text);
        assert!(text.contains(CLSID_SHELL_THUMBNAIL_STR));
        assert!(text.contains(CLSID_MF_MFT_STR));
        assert!(text.contains("MFTRegister:"));

        let reg = export_plan(Scope::User, dir, ExportFormat::Reg);
        assert!(reg.starts_with("Windows Registry Editor Version 5.00"));
        assert!(reg.contains("HKEY_CURRENT_USER\\Software\\Classes\\CLSID"));
        assert!(reg.contains("\"SupportChromaKey\"=dword:00000000"));
        assert!(reg.contains("\"Vendor\"=\"{7F4B2C10-9D3E-4A81-B6E2-1C5A8D90E000}\""));
        assert!(reg.contains("\"ColorManagementVersion\"=\"1.0.0.0\""));
        assert!(!reg.contains("\"Flags\"=dword:00000001"));
        assert!(reg.contains("\"ArbitrationPriority\"=dword:00000000"));
        assert!(reg.contains("\"ManualSafeSave\"=dword:00000001"));
        assert!(reg.contains("\"ThreadingModel\"=\"Both\""));
        assert!(!reg.contains("\"ThreadingModel\"=\"Apartment\""));

        let heif = WIC_DECODERS
            .iter()
            .find(|w| w.file_extensions.contains(".heic"))
            .expect("missing HEIF WIC decoder spec");
        assert_eq!(heif.patterns.len(), 8);

        let wix = export_plan(Scope::Machine, dir, ExportFormat::Wix);
        assert!(wix.contains("<ComponentGroup Id=\"OculaRegistry\">"));
        assert!(wix.contains("Root=\"HKLM\""));

        let inno = export_plan(Scope::Machine, dir, ExportFormat::Inno);
        assert!(inno.contains("[Registry]"));
        assert!(inno.contains("Root: HKLM;"));
    }
}
