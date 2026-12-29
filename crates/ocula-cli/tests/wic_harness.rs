use std::path::PathBuf;
use std::process::Command;

const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

fn cli_bin() -> &'static str {
    env!("CARGO_BIN_EXE_ocula-cli")
}

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn wic_dll_path() -> PathBuf {
    let exe = PathBuf::from(cli_bin());
    let exe_dir = exe.parent().unwrap();
    let direct = exe_dir.join("ocula_wic.dll");
    if direct.is_file() {
        return direct;
    }
    exe_dir.parent().unwrap().join("ocula_wic.dll")
}

#[test]
fn wic_harness_decodes_all_nine_image_formats() {
    let dll = wic_dll_path();
    assert!(
        dll.is_file(),
        "ocula_wic.dll not found at {} (run `cargo build -p ocula-wic` first)",
        dll.display()
    );

    let temp_dir = std::env::temp_dir().join("ocula_wic_harness_tests");
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();

    for name in [
        "valid.webp",
        "valid.svg",
        "valid.jxl",
        "valid.psd",
        "valid.heic",
        "valid.avif",
        "valid.dng",
        "valid.ai",
        "valid.eps",
    ] {
        let out_png = temp_dir.join(format!("{name}.png"));
        let output = Command::new(cli_bin())
            .args(["test-wic", "--dll"])
            .arg(&dll)
            .args(["--file"])
            .arg(fixture_path(name))
            .args(["--out"])
            .arg(&out_png)
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "WIC harness failed for {name}:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("dll_can_unload_now=0x00000000"),
            "ocula_wic.dll did not report S_OK unload for {name}: {stdout}"
        );
        let png_bytes = std::fs::read(&out_png).unwrap();
        assert!(
            png_bytes.starts_with(PNG_MAGIC),
            "WIC output PNG invalid for {name}"
        );
    }

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn wic_harness_handles_corrupt_and_bomb_files_cleanly() {
    let dll = wic_dll_path();
    assert!(
        dll.is_file(),
        "ocula_wic.dll not found at {} (run `cargo build -p ocula-wic` first)",
        dll.display()
    );

    for name in [
        "empty.bin",
        "truncated.webp",
        "truncated.heic",
        "truncated.dng",
        "invalid_non_pdf.ai",
        "no_preview.eps",
        "bomb_oversized.psd",
        "bomb_oversized.eps",
    ] {
        let output = Command::new(cli_bin())
            .args(["test-wic", "--dll"])
            .arg(&dll)
            .args(["--file"])
            .arg(fixture_path(name))
            .arg("--expect-fail")
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "WIC harness failed corrupt check for {name}:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("dll_can_unload_now=0x00000000"),
            "ocula_wic.dll did not report S_OK unload after corrupt {name}: {stdout}"
        );
    }
}
