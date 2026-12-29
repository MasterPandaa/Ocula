use std::path::Path;

use windows::core::PCWSTR;
use windows::Win32::Foundation::{LocalFree, ERROR_SUCCESS, GENERIC_EXECUTE, GENERIC_READ, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertStringSidToSidW, GetNamedSecurityInfoW, SetEntriesInAclW, SetNamedSecurityInfoW,
    EXPLICIT_ACCESS_W, GRANT_ACCESS, SE_FILE_OBJECT, TRUSTEE_IS_SID, TRUSTEE_IS_WELL_KNOWN_GROUP,
    TRUSTEE_W,
};
use windows::Win32::Security::{
    ACL, CONTAINER_INHERIT_ACE, DACL_SECURITY_INFORMATION, OBJECT_INHERIT_ACE,
    PSECURITY_DESCRIPTOR, PSID,
};

const ALL_APPLICATION_PACKAGES_SID: &str = "S-1-15-2-1";

fn to_wide_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

struct LocalFreeGuard(*mut core::ffi::c_void);

impl Drop for LocalFreeGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: `self.0` was allocated by Win32 security APIs requiring `LocalFree`.
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0)));
            }
        }
    }
}

/// Grants `ALL APPLICATION PACKAGES` (`S-1-15-2-1`) `RX` access on `install_dir`
/// so AppContainer hosts (Windows Photos, Media Player) can load Ocula COM DLLs
/// even when installed outside an MSIX package. Zero subprocesses used.
pub fn grant_app_container_read_execute(install_dir: &Path) -> Result<(), String> {
    let sid_w = to_wide_nul(ALL_APPLICATION_PACKAGES_SID);
    let mut sid = PSID::default();
    // SAFETY: Converts well-known constant SID string into a heap-allocated `PSID`.
    unsafe { ConvertStringSidToSidW(PCWSTR(sid_w.as_ptr()), &mut sid) }
        .map_err(|err| format!("ConvertStringSidToSidW failed: {err}"))?;
    let _sid_guard = LocalFreeGuard(sid.0);

    let path_w = to_wide_nul(&install_dir.to_string_lossy());
    let mut old_dacl: *mut ACL = std::ptr::null_mut();
    let mut sd = PSECURITY_DESCRIPTOR::default();

    // SAFETY: Reads the current DACL of `install_dir`.
    let get_rc = unsafe {
        GetNamedSecurityInfoW(
            PCWSTR(path_w.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut old_dacl),
            None,
            &mut sd,
        )
    };
    if get_rc != ERROR_SUCCESS {
        return Err(format!(
            "GetNamedSecurityInfoW({}) failed with Win32 error {}",
            install_dir.display(),
            get_rc.0
        ));
    }
    let _sd_guard = LocalFreeGuard(sd.0);

    let ea = [EXPLICIT_ACCESS_W {
        grfAccessPermissions: (GENERIC_READ.0 | GENERIC_EXECUTE.0),
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: OBJECT_INHERIT_ACE | CONTAINER_INHERIT_ACE,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: std::ptr::null_mut(),
            MultipleTrusteeOperation: Default::default(),
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_WELL_KNOWN_GROUP,
            ptstrName: windows::core::PWSTR(sid.0.cast::<u16>()),
        },
    }];

    let mut new_dacl: *mut ACL = std::ptr::null_mut();
    let old_opt = if old_dacl.is_null() {
        None
    } else {
        Some(old_dacl as *const ACL)
    };
    // SAFETY: Merges the new inheritable RX ACE into the directory's existing DACL.
    let acl_rc = unsafe { SetEntriesInAclW(Some(&ea), old_opt, &mut new_dacl) };
    if acl_rc != ERROR_SUCCESS {
        return Err(format!(
            "SetEntriesInAclW failed with Win32 error {}",
            acl_rc.0
        ));
    }
    let _acl_guard = LocalFreeGuard(new_dacl.cast());

    // SAFETY: Applies the updated DACL to `install_dir`.
    let set_rc = unsafe {
        SetNamedSecurityInfoW(
            PCWSTR(path_w.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(new_dacl),
            None,
        )
    };
    if set_rc != ERROR_SUCCESS {
        return Err(format!(
            "SetNamedSecurityInfoW({}) failed with Win32 error {}",
            install_dir.display(),
            set_rc.0
        ));
    }

    Ok(())
}
