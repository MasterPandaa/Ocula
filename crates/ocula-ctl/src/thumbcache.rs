//! Safe, in-place Windows thumbnail cache purge using Microsoft's official
//! Disk Cleanup COM handler (`thumbcache.dll`, `IEmptyVolumeCache`).
//!
//! NEVER terminates or restarts `explorer.exe`.

use std::ffi::c_void;
use std::ptr;

use windows::core::{GUID, HRESULT, PCWSTR, PWSTR};
use windows::Win32::Foundation::S_OK;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
};
use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ASSOCCHANGED, SHCNF_FLUSH, SHCNF_IDLIST};

/// `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\VolumeCaches\Thumbnail Cache`
/// CLSID implemented by `%SystemRoot%\System32\thumbcache.dll`.
const CLSID_THUMBNAIL_CACHE_CLEANUP: GUID =
    GUID::from_u128(0x8899_00C3_59F3_4C2F_AE21_A409_EA01_E605);

/// Standard `IEmptyVolumeCache` IID (`emptyvc.h`).
const IID_IEMPTY_VOLUME_CACHE: GUID = GUID::from_u128(0x8FCE_5227_04DA_11D1_A004_0080_5F8A_BE06);

const THUMB_CACHE_REG_SUBKEY: &str =
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer\VolumeCaches\Thumbnail Cache";

#[repr(C)]
struct IEmptyVolumeCacheVtbl {
    query_interface: unsafe extern "system" fn(
        this: *mut c_void,
        riid: *const GUID,
        ppv: *mut *mut c_void,
    ) -> HRESULT,
    add_ref: unsafe extern "system" fn(this: *mut c_void) -> u32,
    release: unsafe extern "system" fn(this: *mut c_void) -> u32,
    initialize: unsafe extern "system" fn(
        this: *mut c_void,
        hk_reg_key: HKEY,
        pcwsz_volume: PCWSTR,
        ppwsz_display_name: *mut PWSTR,
        ppwsz_description: *mut PWSTR,
        pdw_flags: *mut u32,
    ) -> HRESULT,
    get_space_used: unsafe extern "system" fn(
        this: *mut c_void,
        pdwl_space_used: *mut u64,
        picb: *mut c_void,
    ) -> HRESULT,
    purge: unsafe extern "system" fn(
        this: *mut c_void,
        dwl_space_to_free: u64,
        picb: *mut c_void,
    ) -> HRESULT,
    show_properties: unsafe extern "system" fn(this: *mut c_void, hwnd: *mut c_void) -> HRESULT,
    deactivate: unsafe extern "system" fn(this: *mut c_void, pdw_flags: *mut u32) -> HRESULT,
}

#[repr(C)]
struct RawEmptyVolumeCache {
    vtbl: *const IEmptyVolumeCacheVtbl,
}

struct ComGuard(bool);

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: Matches a successful `CoInitializeEx` on this thread.
            unsafe { CoUninitialize() };
        }
    }
}

struct RegKeyGuard(HKEY);

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        // SAFETY: Closes a valid registry handle opened by `RegOpenKeyExW`.
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

struct RawComPtr(*mut RawEmptyVolumeCache);

impl Drop for RawComPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Releases a valid COM interface pointer returned by `CoCreateInstance`.
            unsafe {
                let vtbl = (*self.0).vtbl;
                ((*vtbl).release)(self.0.cast());
            }
        }
    }
}

fn to_wide_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn system_drive_root() -> String {
    let drive = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".to_string());
    let trimmed = drive.trim_end_matches('\\');
    format!("{trimmed}\\")
}

/// Invokes Windows' native `thumbcache.dll` `IEmptyVolumeCache::Purge` handler to clear
/// cached thumbnails safely while `explorer.exe` remains running.
pub fn purge_thumbnail_cache_in_place() -> Result<(), String> {
    // SAFETY: Initializes STA COM on the current thread for `thumbcache.dll`.
    let co_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let should_uninit = co_hr.is_ok();
    let _com_guard = ComGuard(should_uninit);

    let subkey_w = to_wide_nul(THUMB_CACHE_REG_SUBKEY);
    let mut hkey = HKEY::default();
    // SAFETY: Opens Windows' built-in VolumeCaches\Thumbnail Cache key read-only.
    let reg_rc = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey_w.as_ptr()),
            None,
            KEY_READ,
            &mut hkey,
        )
    };
    if reg_rc.0 != 0 {
        return Err(format!(
            "failed to open VolumeCaches Thumbnail Cache key (Win32 {})",
            reg_rc.0
        ));
    }
    let _reg_guard = RegKeyGuard(hkey);

    // SAFETY: Instantiates `thumbcache.dll`'s `IEmptyVolumeCache` handler in-process.
    let unknown: windows::core::IUnknown =
        unsafe { CoCreateInstance(&CLSID_THUMBNAIL_CACHE_CLEANUP, None, CLSCTX_INPROC_SERVER) }
            .map_err(|err| format!("CoCreateInstance(ThumbnailCacheCleanup) failed: {err}"))?;

    let mut raw_ptr: *mut c_void = ptr::null_mut();
    // SAFETY: Queries `IEmptyVolumeCache` on the newly created COM object.
    let qi_hr = unsafe {
        (windows::core::Interface::vtable(&unknown).QueryInterface)(
            windows::core::Interface::as_raw(&unknown),
            &IID_IEMPTY_VOLUME_CACHE,
            &mut raw_ptr,
        )
    };
    if qi_hr.is_err() || raw_ptr.is_null() {
        return Err(format!(
            "QueryInterface(IEmptyVolumeCache) failed: 0x{:08X}",
            qi_hr.0 as u32
        ));
    }
    let cache = RawComPtr(raw_ptr.cast());

    let volume_w = to_wide_nul(&system_drive_root());
    let mut display_name = PWSTR::null();
    let mut description = PWSTR::null();
    let mut flags: u32 = 0;

    // SAFETY: Calls `IEmptyVolumeCache::Initialize` with valid wide strings and out pointers.
    let init_hr = unsafe {
        let vtbl = (*cache.0).vtbl;
        ((*vtbl).initialize)(
            cache.0.cast(),
            hkey,
            PCWSTR(volume_w.as_ptr()),
            &mut display_name,
            &mut description,
            &mut flags,
        )
    };

    // Free COM-allocated strings returned by `Initialize` regardless of status.
    if !display_name.0.is_null() {
        // SAFETY: `display_name` was allocated with `CoTaskMemAlloc` by `Initialize`.
        unsafe { CoTaskMemFree(Some(display_name.0.cast())) };
    }
    if !description.0.is_null() {
        // SAFETY: `description` was allocated with `CoTaskMemAlloc` by `Initialize`.
        unsafe { CoTaskMemFree(Some(description.0.cast())) };
    }

    if init_hr.is_err() {
        return Err(format!(
            "IEmptyVolumeCache::Initialize failed: 0x{:08X}",
            init_hr.0 as u32
        ));
    }

    // `S_FALSE` means the cache reports nothing to clean; `S_OK` means ready to purge.
    if init_hr == S_OK {
        let mut space_used: u64 = 0;
        // SAFETY: Calls `GetSpaceUsed` before `Purge` as expected by `thumbcache.dll`.
        let _ = unsafe {
            let vtbl = (*cache.0).vtbl;
            ((*vtbl).get_space_used)(cache.0.cast(), &mut space_used, ptr::null_mut())
        };

        // SAFETY: Purges cached thumbnails in-place via `thumbcache.dll` without killing Explorer.
        let purge_hr = unsafe {
            let vtbl = (*cache.0).vtbl;
            ((*vtbl).purge)(cache.0.cast(), u64::MAX, ptr::null_mut())
        };
        if purge_hr.is_err() {
            return Err(format!(
                "IEmptyVolumeCache::Purge failed: 0x{:08X}",
                purge_hr.0 as u32
            ));
        }
    }

    let mut deact_flags: u32 = 0;
    // SAFETY: Notifies handler cleanup is finished.
    unsafe {
        let vtbl = (*cache.0).vtbl;
        let _ = ((*vtbl).deactivate)(cache.0.cast(), &mut deact_flags);
    }

    Ok(())
}

/// Safely refreshes Explorer associations and flushes Windows' live thumbnail cache
/// in-place without ever stopping or restarting `explorer.exe`.
pub fn notify_shell_and_purge_thumbnails() -> Result<(), String> {
    let purge_res = purge_thumbnail_cache_in_place();
    // SAFETY: Synchronous shell association flush; never kills Explorer or closes windows.
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST | SHCNF_FLUSH, None, None);
    }
    purge_res
}
