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

fn shell_dll_path() -> PathBuf {
    // ocula-cli.exe lives in target/<profile>/deps/ or target/<profile>/
    let exe = PathBuf::from(cli_bin());
    let exe_dir = exe.parent().unwrap();
    let direct = exe_dir.join("ocula_shell.dll");
    if direct.is_file() {
        return direct;
    }
    exe_dir.parent().unwrap().join("ocula_shell.dll")
}

#[test]
fn com_harness_verifies_valid_images_and_videos() {
    let dll = shell_dll_path();
    assert!(
        dll.is_file(),
        "ocula_shell.dll not found at {} (run `cargo build -p ocula-shell` first)",
        dll.display()
    );

    let temp_dir = std::env::temp_dir().join("ocula_com_harness_tests");
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();

    for name in [
        "valid.webp",
        "valid.svg",
        "valid.psd",
        "valid.heic",
        "valid.dng",
        "valid.ai",
        "valid.eps",
        "valid_hevc.mp4",
        "valid_vp9.webm",
        "valid_prores.mov",
        "valid_theora.ogv",
    ] {
        let out_png = temp_dir.join(format!("{name}.png"));
        let output = Command::new(cli_bin())
            .args(["test-com", "--dll"])
            .arg(&dll)
            .args(["--file"])
            .arg(fixture_path(name))
            .args(["--size", "64", "--out"])
            .arg(&out_png)
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "COM harness failed for {name}:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("dll_can_unload_now=0x00000000"),
            "DLL did not report S_OK unload for {name}: {stdout}"
        );
        let png_bytes = std::fs::read(&out_png).unwrap();
        assert!(
            png_bytes.starts_with(PNG_MAGIC),
            "COM thumbnail PNG invalid for {name}"
        );
    }

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn com_harness_handles_corrupt_files_without_crashing_and_unloads_cleanly() {
    let dll = shell_dll_path();
    assert!(
        dll.is_file(),
        "ocula_shell.dll not found at {} (run `cargo build -p ocula-shell` first)",
        dll.display()
    );

    for name in [
        "empty.bin",
        "truncated.webp",
        "truncated.mp4",
        "bomb_oversized.psd",
    ] {
        let output = Command::new(cli_bin())
            .args(["test-com", "--dll"])
            .arg(&dll)
            .args(["--file"])
            .arg(fixture_path(name))
            .arg("--expect-fail")
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "COM harness failed corrupt test for {name}:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("dll_can_unload_now=0x00000000"),
            "DLL did not report S_OK unload after corrupt {name}: {stdout}"
        );
    }
}
