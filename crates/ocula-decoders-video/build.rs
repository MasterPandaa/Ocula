use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn find_ffmpeg_root() -> PathBuf {
    if let Ok(explicit) = env::var("OCULA_FFMPEG_DIR") {
        return PathBuf::from(explicit);
    }
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap_or_default());
    let vendor_dir = manifest_dir.join("..").join("..").join("vendor");
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    match target_arch.as_str() {
        "x86" => vendor_dir.join("ffmpeg-x86"),
        "aarch64" => vendor_dir.join("ffmpeg-arm64"),
        _ => vendor_dir.join("ffmpeg"),
    }
}

fn copy_dlls(src_dir: &Path, dst_dir: &Path) {
    let Ok(entries) = fs::read_dir(src_dir) else {
        return;
    };
    let _ = fs::create_dir_all(dst_dir);
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        const REQUIRED_FFMPEG_PREFIXES: [&str; 5] = [
            "avcodec-",
            "avformat-",
            "avutil-",
            "swscale-",
            "swresample-",
        ];
        let is_ffmpeg_dll = lower.ends_with(".dll")
            && REQUIRED_FFMPEG_PREFIXES
                .iter()
                .any(|prefix| lower.starts_with(prefix));
        if !is_ffmpeg_dll {
            continue;
        }
        let target = dst_dir.join(name);
        let should_copy = match (fs::metadata(&path), fs::metadata(&target)) {
            (Ok(src_meta), Ok(dst_meta)) => src_meta.len() != dst_meta.len(),
            (Ok(_), Err(_)) => true,
            _ => false,
        };
        if should_copy {
            let _ = fs::copy(&path, &target);
        }
    }
}

fn main() {
    println!("cargo:rerun-if-changed=csrc/ocula_ffmpeg.c");
    println!("cargo:rerun-if-env-changed=OCULA_FFMPEG_DIR");
    println!("cargo:rerun-if-env-changed=CARGO_CFG_TARGET_ARCH");

    let ffmpeg_root = find_ffmpeg_root();
    let include_dir = ffmpeg_root.join("include");
    let lib_dir = ffmpeg_root.join("lib");
    let bin_dir = ffmpeg_root.join("bin");

    if !include_dir.join("libavformat").join("avformat.h").is_file() {
        panic!(
            "FFmpeg LGPL headers not found at {}. Run scripts/fetch-ffmpeg-lgpl.ps1 or set OCULA_FFMPEG_DIR.",
            ffmpeg_root.display()
        );
    }

    let mut build = cc::Build::new();
    build
        .file("csrc/ocula_ffmpeg.c")
        .include(&include_dir)
        .warnings(true);
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        // Hardening flags for C shim parsing untrusted container headers.
        build.flag("/GS").flag("/sdl");
    }
    build.compile("ocula_ffmpeg_shim");

    println!("cargo:rustc-link-search=native={}", lib_dir.display());
    for lib in ["avformat", "avcodec", "avutil", "swscale"] {
        println!("cargo:rustc-link-lib=dylib={lib}");
    }

    // Copy runtime LGPL DLLs into target/<profile>/ next to compiled binaries and ocula_shell.dll.
    if let (Ok(out_dir), Ok(profile)) = (env::var("OUT_DIR"), env::var("PROFILE")) {
        let out_path = PathBuf::from(out_dir);
        if let Some(profile_dir) = out_path
            .ancestors()
            .find(|p| p.file_name().and_then(|n| n.to_str()) == Some(profile.as_str()))
        {
            copy_dlls(&bin_dir, profile_dir);
        }
    }
}
