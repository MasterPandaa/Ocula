use std::path::{Path, PathBuf};
use std::process::Command;

fn find_rc_exe() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("RC") {
        let p = PathBuf::from(path);
        if p.is_file() {
            return Some(p);
        }
    }
    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    if let Ok(entries) = std::fs::read_dir(kits_bin) {
        let mut versions: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        versions.sort();
        for dir in versions.into_iter().rev() {
            for arch in ["x64", "arm64", "x86"] {
                let candidate = dir.join(arch).join("rc.exe");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }
    Some(PathBuf::from("rc.exe"))
}

fn compile_windows_resource(rc_file: &str, out_name: &str) {
    println!("cargo:rerun-if-changed={rc_file}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let (Ok(manifest_dir), Ok(out_dir)) = (
        std::env::var("CARGO_MANIFEST_DIR"),
        std::env::var("OUT_DIR"),
    ) else {
        return;
    };
    let rc_path = PathBuf::from(manifest_dir).join(rc_file);
    let res_path = PathBuf::from(out_dir).join(out_name);
    let Some(rc_exe) = find_rc_exe() else {
        println!("cargo:warning=rc.exe not found; skipping Windows VERSIONINFO resource");
        return;
    };
    let status = Command::new(&rc_exe)
        .args(["/nologo", "/fo"])
        .arg(&res_path)
        .arg(&rc_path)
        .status();
    match status {
        Ok(st) if st.success() => {
            println!("cargo:rustc-link-arg-cdylib={}", res_path.display());
        }
        Ok(st) => {
            println!(
                "cargo:warning=rc.exe failed with status {st} for {rc_file}; skipping resource"
            );
        }
        Err(err) => {
            println!("cargo:warning=failed to run rc.exe for {rc_file}: {err}");
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=ocula_shell.def");
    if let Ok(manifest_dir) = std::env::var("CARGO_MANIFEST_DIR") {
        let def_path = PathBuf::from(manifest_dir).join("ocula_shell.def");
        println!("cargo:rustc-cdylib-link-arg=/DEF:{}", def_path.display());
    }
    compile_windows_resource("ocula_shell.rc", "ocula_shell.res");
}
