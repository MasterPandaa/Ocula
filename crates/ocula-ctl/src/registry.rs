use std::path::Path;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, WIN32_ERROR};
use windows::Win32::Media::MediaFoundation::{
    MFCreateAttributes, MFMediaType_Video, MFShutdown, MFStartup, MFTRegister, MFTUnregister,
    MFVideoFormat_NV12, MFSTARTUP_FULL, MFT_CATEGORY_VIDEO_DECODER, MFT_REGISTER_TYPE_INFO,
    MF_VERSION,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteKeyW, RegDeleteTreeW, RegDeleteValueW, RegEnumValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY, HKEY_CLASSES_ROOT, HKEY_CURRENT_USER,
    HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_BINARY, REG_DWORD, REG_NONE,
    REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE,
};

use crate::spec::{
    backup_value_name, build_registry_entries, mft_input_subtypes, owned_subkeys_to_remove,
    RegEntry, RegValueData, Scope, BACKUP_ROOT_SUBKEY, CLSID_MF_MFT, CLSID_SHELL_THUMBNAIL_STR,
    CLSID_WIC_AUTO_STR, IMAGE_EXTENSIONS,
};

struct RegKeyGuard(HKEY);

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        // SAFETY: `self.0` was successfully opened/created by `RegOpenKeyExW`/`RegCreateKeyExW`.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

struct MfGuard;

impl Drop for MfGuard {
    fn drop(&mut self) {
        // SAFETY: Pairs with a successful `MFStartup` on this thread.
        unsafe {
            let _ = MFShutdown();
        }
    }
}

fn to_wide_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn root_hkey(scope: Scope) -> HKEY {
    match scope {
        Scope::User => HKEY_CURRENT_USER,
        Scope::Machine => HKEY_LOCAL_MACHINE,
    }
}

fn win32_err_string(op: &str, err: WIN32_ERROR) -> String {
    format!("{op} failed with Win32 error {}", err.0)
}

fn set_reg_entry(root: HKEY, entry: &RegEntry) -> Result<(), String> {
    let subkey_w = to_wide_nul(&entry.subkey);
    let mut hkey = HKEY::default();
    // SAFETY: Creates or opens the target registry subkey under `root` with write permission.
    let rc = unsafe {
        RegCreateKeyExW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(win32_err_string(
            &format!("RegCreateKeyExW({})", entry.subkey),
            rc,
        ));
    }
    let _guard = RegKeyGuard(hkey);

    let name_w = entry.name.as_deref().map(to_wide_nul);
    let name_ptr = name_w
        .as_ref()
        .map(|w| PCWSTR(w.as_ptr()))
        .unwrap_or(PCWSTR::null());

    let (val_type, owned_bytes) = match &entry.data {
        RegValueData::Sz(s) => {
            let wide = to_wide_nul(s);
            let mut bytes = Vec::with_capacity(wide.len().saturating_mul(2));
            for unit in wide {
                bytes.extend_from_slice(&unit.to_le_bytes());
            }
            (REG_SZ, bytes)
        }
        RegValueData::Dword(v) => (REG_DWORD, v.to_le_bytes().to_vec()),
        RegValueData::Binary(b) => (REG_BINARY, b.clone()),
    };

    // SAFETY: Writes valid typed value bytes to the open registry key handle.
    let set_rc = unsafe { RegSetValueExW(hkey, name_ptr, None, val_type, Some(&owned_bytes)) };
    if set_rc != ERROR_SUCCESS {
        return Err(win32_err_string(
            &format!("RegSetValueExW({})", entry.subkey),
            set_rc,
        ));
    }
    Ok(())
}

fn query_sz_value(root: HKEY, subkey: &str, name: Option<&str>) -> Option<String> {
    let subkey_w = to_wide_nul(subkey);
    let mut hkey = HKEY::default();
    // SAFETY: Opens `subkey` read-only if present.
    let rc = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            None,
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if rc != ERROR_SUCCESS {
        return None;
    }
    let _guard = RegKeyGuard(hkey);

    let name_w = name.map(to_wide_nul);
    let name_ptr = name_w
        .as_ref()
        .map(|w| PCWSTR(w.as_ptr()))
        .unwrap_or(PCWSTR::null());

    let mut val_type = REG_VALUE_TYPE(0);
    let mut size: u32 = 0;
    // SAFETY: Queries required byte size for the string value.
    let q1 = unsafe {
        RegQueryValueExW(
            hkey,
            name_ptr,
            None,
            Some(&mut val_type),
            None,
            Some(&mut size),
        )
    };
    if q1 != ERROR_SUCCESS || val_type != REG_SZ || size == 0 || size > 65_536 {
        return None;
    }

    let mut buf = vec![0u8; size as usize];
    // SAFETY: `buf` holds at least `size` writable bytes for `RegQueryValueExW`.
    let q2 = unsafe {
        RegQueryValueExW(
            hkey,
            name_ptr,
            None,
            Some(&mut val_type),
            Some(buf.as_mut_ptr()),
            Some(&mut size),
        )
    };
    if q2 != ERROR_SUCCESS {
        return None;
    }

    let mut units = Vec::with_capacity(buf.len() / 2);
    for &[lo, hi] in buf.as_chunks::<2>().0 {
        let u = u16::from_le_bytes([lo, hi]);
        if u == 0 {
            break;
        }
        units.push(u);
    }
    String::from_utf16(&units).ok()
}

fn backup_existing_if_needed(root: HKEY, entry: &RegEntry) -> Result<(), String> {
    if !entry.guarded_uninstall {
        return Ok(());
    }
    let RegValueData::Sz(expected) = &entry.data else {
        return Ok(());
    };
    let Some(existing) = query_sz_value(root, &entry.subkey, entry.name.as_deref()) else {
        return Ok(());
    };
    if existing.eq_ignore_ascii_case(expected) {
        return Ok(());
    }
    let backup_name = backup_value_name(&entry.subkey, entry.name.as_deref());
    if query_sz_value(root, BACKUP_ROOT_SUBKEY, Some(&backup_name)).is_some() {
        return Ok(());
    }
    let backup_entry = RegEntry {
        subkey: BACKUP_ROOT_SUBKEY.to_owned(),
        name: Some(backup_name),
        data: RegValueData::Sz(existing),
        guarded_uninstall: false,
    };
    set_reg_entry(root, &backup_entry)
}

fn find_windows_photos_progids() -> Vec<String> {
    let subkey_w = to_wide_nul(r".png\OpenWithProgids");
    let mut hkey = HKEY::default();
    // SAFETY: Opens `HKCR\.png\OpenWithProgids` read-only to discover Windows Photos ProgIDs.
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_CLASSES_ROOT,
            PCWSTR(subkey_w.as_ptr()),
            None,
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if rc != ERROR_SUCCESS {
        return Vec::new();
    }
    let _guard = RegKeyGuard(hkey);

    let mut progids = Vec::new();
    let mut idx = 0u32;
    loop {
        let mut name_buf = vec![0u16; 256];
        let mut name_len = name_buf.len() as u32;
        // SAFETY: Enumerates value names under the open read-only registry key.
        let er = unsafe {
            RegEnumValueW(
                hkey,
                idx,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
        };
        if er != ERROR_SUCCESS {
            break;
        }
        if let Some(slice) = name_buf.get(..(name_len as usize)) {
            let name = String::from_utf16_lossy(slice);
            if name.starts_with("AppX") || name.starts_with("PhotoViewer.FileAssoc.") {
                progids.push(name);
            }
        }
        idx = idx.saturating_add(1);
    }
    progids
}

const ADDED_PROGIDS_BACKUP_SUBKEY: &str = r"Software\Ocula\Backup\AddedProgIds";
const OCULA_ROOT_SUBKEY: &str = r"Software\Ocula";

fn try_delete_empty_key(root: HKEY, subkey: &str) {
    let subkey_w = to_wide_nul(subkey);
    // SAFETY: `RegDeleteKeyW` removes `subkey` only if it has no child subkeys (safe no-op otherwise).
    unsafe {
        let _ = RegDeleteKeyW(root, PCWSTR(subkey_w.as_ptr()));
    }
}

fn ensure_photos_open_with_progids(root: HKEY) -> Result<(), String> {
    let progids = find_windows_photos_progids();
    if progids.is_empty() {
        return Ok(());
    }
    for ext in IMAGE_EXTENSIONS {
        let subkey = format!(r"Software\Classes\{ext}\OpenWithProgids");
        let subkey_w = to_wide_nul(&subkey);
        let mut hkey = HKEY::default();
        // SAFETY: Opens or creates `OpenWithProgids` without modifying `(Default)` or `UserChoice`.
        let rc = unsafe {
            RegCreateKeyExW(
                root,
                PCWSTR(subkey_w.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_QUERY_VALUE | KEY_SET_VALUE,
                None,
                &mut hkey,
                None,
            )
        };
        if rc != ERROR_SUCCESS {
            continue;
        }
        let _guard = RegKeyGuard(hkey);
        for progid in &progids {
            let name_w = to_wide_nul(progid);
            let mut existing_type = REG_VALUE_TYPE(0);
            let mut existing_size = 0u32;
            // SAFETY: Checks whether the Photos ProgID entry already exists under `OpenWithProgids`.
            let q = unsafe {
                RegQueryValueExW(
                    hkey,
                    PCWSTR(name_w.as_ptr()),
                    None,
                    Some(&mut existing_type),
                    None,
                    Some(&mut existing_size),
                )
            };
            if q == ERROR_SUCCESS {
                continue;
            }
            // SAFETY: Adds non-destructive `REG_NONE` entry so Windows Photos appears in Open With.
            let set_rc =
                unsafe { RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), None, REG_NONE, None) };
            if set_rc == ERROR_SUCCESS {
                let record = RegEntry {
                    subkey: ADDED_PROGIDS_BACKUP_SUBKEY.to_owned(),
                    name: Some(format!("{ext}|{progid}")),
                    data: RegValueData::Sz("1".to_owned()),
                    guarded_uninstall: false,
                };
                let _ = set_reg_entry(root, &record);
            }
        }
    }
    Ok(())
}

fn remove_added_photos_progids(root: HKEY) -> usize {
    let subkey_w = to_wide_nul(ADDED_PROGIDS_BACKUP_SUBKEY);
    let mut hkey = HKEY::default();
    // SAFETY: Opens Ocula's recorded `AddedProgIds` backup key read-only if present.
    let rc = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            None,
            KEY_QUERY_VALUE,
            &mut hkey,
        )
    };
    if rc != ERROR_SUCCESS {
        return 0;
    }
    let _guard = RegKeyGuard(hkey);

    let mut pairs = Vec::new();
    let mut idx = 0u32;
    loop {
        let mut name_buf = vec![0u16; 512];
        let mut name_len = name_buf.len() as u32;
        // SAFETY: Enumerates value names recorded by `ensure_photos_open_with_progids`.
        let er = unsafe {
            RegEnumValueW(
                hkey,
                idx,
                Some(PWSTR(name_buf.as_mut_ptr())),
                &mut name_len,
                None,
                None,
                None,
                None,
            )
        };
        if er != ERROR_SUCCESS {
            break;
        }
        if let Some(slice) = name_buf.get(..(name_len as usize)) {
            let entry = String::from_utf16_lossy(slice);
            if let Some((ext, progid)) = entry.split_once('|') {
                pairs.push((ext.to_owned(), progid.to_owned()));
            }
        }
        idx = idx.saturating_add(1);
    }

    let mut removed = 0usize;
    for (ext, progid) in pairs {
        let target_key = format!(r"Software\Classes\{ext}\OpenWithProgids");
        let target_w = to_wide_nul(&target_key);
        let mut target_hkey = HKEY::default();
        // SAFETY: Opens `OpenWithProgids` to delete only the value Ocula inserted.
        let orc = unsafe {
            RegOpenKeyExW(
                root,
                PCWSTR(target_w.as_ptr()),
                None,
                KEY_SET_VALUE,
                &mut target_hkey,
            )
        };
        if orc != ERROR_SUCCESS {
            continue;
        }
        let _tguard = RegKeyGuard(target_hkey);
        let name_w = to_wide_nul(&progid);
        // SAFETY: Removes only the tracked Ocula-added ProgID value.
        let drc = unsafe { RegDeleteValueW(target_hkey, PCWSTR(name_w.as_ptr())) };
        if drc == ERROR_SUCCESS {
            removed += 1;
        }
    }
    removed
}

fn delete_guarded_value(root: HKEY, entry: &RegEntry) -> Result<bool, String> {
    let RegValueData::Sz(expected) = &entry.data else {
        return Ok(false);
    };
    let Some(current) = query_sz_value(root, &entry.subkey, entry.name.as_deref()) else {
        return Ok(false);
    };
    if !current.eq_ignore_ascii_case(expected) {
        return Ok(false);
    }

    // Restore original backed-up value if Ocula replaced a pre-existing handler/MIME type.
    let backup_name = backup_value_name(&entry.subkey, entry.name.as_deref());
    if let Some(original) = query_sz_value(root, BACKUP_ROOT_SUBKEY, Some(&backup_name)) {
        let restore_entry = RegEntry {
            subkey: entry.subkey.clone(),
            name: entry.name.clone(),
            data: RegValueData::Sz(original),
            guarded_uninstall: false,
        };
        set_reg_entry(root, &restore_entry)?;
        return Ok(true);
    }

    let subkey_w = to_wide_nul(&entry.subkey);
    let mut hkey = HKEY::default();
    // SAFETY: Opens `entry.subkey` with `KEY_SET_VALUE` to delete the verified Ocula-owned value.
    let rc = unsafe {
        RegOpenKeyExW(
            root,
            PCWSTR(subkey_w.as_ptr()),
            None,
            KEY_SET_VALUE,
            &mut hkey,
        )
    };
    if rc == ERROR_FILE_NOT_FOUND {
        return Ok(false);
    }
    if rc != ERROR_SUCCESS {
        return Err(win32_err_string(
            &format!("RegOpenKeyExW({})", entry.subkey),
            rc,
        ));
    }
    let _guard = RegKeyGuard(hkey);

    let name_w = entry.name.as_deref().map(to_wide_nul);
    let name_ptr = name_w
        .as_ref()
        .map(|w| PCWSTR(w.as_ptr()))
        .unwrap_or(PCWSTR::null());

    // SAFETY: Deletes only the Ocula-owned value confirmed above.
    let del_rc = unsafe { RegDeleteValueW(hkey, name_ptr) };
    if del_rc != ERROR_SUCCESS && del_rc != ERROR_FILE_NOT_FOUND {
        return Err(win32_err_string(
            &format!("RegDeleteValueW({})", entry.subkey),
            del_rc,
        ));
    }
    drop(_guard);

    // Clean up empty ShellEx handler subkeys (and empty parent ShellEx) so Explorer falls back cleanly.
    if del_rc == ERROR_SUCCESS && entry.subkey.contains(r"\ShellEx\") {
        try_delete_empty_key(root, &entry.subkey);
        if let Some((parent, _)) = entry.subkey.rsplit_once('\\') {
            try_delete_empty_key(root, parent);
        }
    }
    Ok(del_rc == ERROR_SUCCESS)
}

fn register_mft() -> Result<(), String> {
    // SAFETY: Initializes Media Foundation before registering the video decoder MFT.
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }
        .map_err(|err| format!("MFStartup failed: {err}"))?;
    let _mf = MfGuard;

    let mut attrs = None;
    // SAFETY: Creates an empty optional attribute store required by `MFTRegister`.
    unsafe { MFCreateAttributes(&mut attrs, 0) }
        .map_err(|err| format!("MFCreateAttributes failed: {err}"))?;
    let attrs = attrs.ok_or_else(|| "MFCreateAttributes returned null".to_string())?;

    let inputs: Vec<MFT_REGISTER_TYPE_INFO> = mft_input_subtypes()
        .into_iter()
        .map(|sub| MFT_REGISTER_TYPE_INFO {
            guidMajorType: MFMediaType_Video,
            guidSubtype: sub,
        })
        .collect();
    let outputs = [MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_NV12,
    }];
    let friendly_w = to_wide_nul("Ocula Video Decoder");

    // SAFETY: Registers `CLSID_MF_MFT` with static input/output media type descriptors.
    unsafe {
        MFTRegister(
            CLSID_MF_MFT,
            MFT_CATEGORY_VIDEO_DECODER,
            PCWSTR(friendly_w.as_ptr()),
            0,
            Some(&inputs),
            Some(&outputs),
            &attrs,
        )
    }
    .map_err(|err| format!("MFTRegister failed: {err}"))?;
    Ok(())
}

fn unregister_mft() -> Result<(), String> {
    // SAFETY: Initializes Media Foundation before unregistering the video decoder MFT.
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL) }
        .map_err(|err| format!("MFStartup failed: {err}"))?;
    let _mf = MfGuard;

    // SAFETY: Unregisters Ocula's video decoder MFT CLSID; ignores not-registered error.
    let res = unsafe { MFTUnregister(CLSID_MF_MFT) };
    match res {
        Ok(()) => Ok(()),
        Err(err) if err.code().0 as u32 == 0x8007_0002 || err.code().0 as u32 == 0x8007_0490 => {
            Ok(())
        }
        Err(err) => Err(format!("MFTUnregister failed: {err}")),
    }
}

pub fn install(scope: Scope, install_dir: &Path, dry_run: bool) -> Result<usize, String> {
    let entries = build_registry_entries(scope, install_dir);
    if dry_run {
        return Ok(entries.len());
    }

    let root = root_hkey(scope);
    for entry in &entries {
        backup_existing_if_needed(root, entry)?;
        set_reg_entry(root, entry)?;
    }
    ensure_photos_open_with_progids(root)?;
    if scope == Scope::Machine {
        register_mft()?;
    }
    let _ = PWSTR::null();
    Ok(entries.len())
}

pub fn uninstall(scope: Scope, dry_run: bool) -> Result<usize, String> {
    let placeholder_dir = Path::new(".");
    let entries = build_registry_entries(scope, placeholder_dir);
    let owned_keys = owned_subkeys_to_remove();
    if dry_run {
        return Ok(owned_keys.len() + entries.iter().filter(|e| e.guarded_uninstall).count());
    }

    let root = root_hkey(scope);
    let mut removed = 0usize;

    for entry in entries.iter().filter(|e| e.guarded_uninstall) {
        if delete_guarded_value(root, entry)? {
            removed += 1;
        }
    }

    for subkey in &owned_keys {
        let subkey_w = to_wide_nul(subkey);
        // SAFETY: Removes only Ocula-owned CLSID, AppID, and WIC Instance subkeys.
        let rc = unsafe { RegDeleteTreeW(root, PCWSTR(subkey_w.as_ptr())) };
        if rc == ERROR_SUCCESS {
            removed += 1;
        } else if rc != ERROR_FILE_NOT_FOUND {
            return Err(win32_err_string(&format!("RegDeleteTreeW({subkey})"), rc));
        }
    }

    removed += remove_added_photos_progids(root);

    let backup_w = to_wide_nul(BACKUP_ROOT_SUBKEY);
    // SAFETY: Cleans up Ocula's own backup registry key after restoring pre-existing values.
    let backup_rc = unsafe { RegDeleteTreeW(root, PCWSTR(backup_w.as_ptr())) };
    if backup_rc != ERROR_SUCCESS && backup_rc != ERROR_FILE_NOT_FOUND {
        return Err(win32_err_string("RegDeleteTreeW(Backup)", backup_rc));
    }
    try_delete_empty_key(root, OCULA_ROOT_SUBKEY);

    if scope == Scope::Machine {
        unregister_mft()?;
    }

    Ok(removed)
}

#[derive(Debug, Clone)]
pub struct InstallStatus {
    pub scope: Scope,
    pub shell_registered: bool,
    pub shell_dll_path: Option<String>,
    pub wic_registered: bool,
    pub wic_dll_path: Option<String>,
    pub mf_registered: bool,
}

pub fn query_status(scope: Scope) -> InstallStatus {
    let root = root_hkey(scope);
    let shell_dll = query_sz_value(
        root,
        &format!(r"Software\Classes\CLSID\{CLSID_SHELL_THUMBNAIL_STR}\InprocServer32"),
        None,
    );
    let wic_dll = query_sz_value(
        root,
        &format!(r"Software\Classes\CLSID\{CLSID_WIC_AUTO_STR}\InprocServer32"),
        None,
    );
    let mf_dll = query_sz_value(
        root,
        &format!(
            r"Software\Classes\CLSID\{}\InprocServer32",
            crate::spec::CLSID_MF_MFT_STR
        ),
        None,
    );

    InstallStatus {
        scope,
        shell_registered: shell_dll.is_some(),
        shell_dll_path: shell_dll,
        wic_registered: wic_dll.is_some(),
        wic_dll_path: wic_dll,
        mf_registered: mf_dll.is_some(),
    }
}
