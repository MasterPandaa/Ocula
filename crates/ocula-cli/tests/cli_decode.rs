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

#[test]
fn cli_decodes_valid_fixtures_to_png_with_bench() {
    let temp_dir = std::env::temp_dir().join("ocula_cli_tests");
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();

    for name in [
        "valid.webp",
        "valid.svg",
        "valid.jxl",
        "valid.psd",
        "valid_rle.psd",
        "valid.heic",
        "valid.avif",
        "valid.dng",
        "valid.ai",
        "valid.eps",
        "valid_epsi.eps",
    ] {
        let out_png = temp_dir.join(format!("{name}.png"));
        let output = Command::new(cli_bin())
            .args(["decode"])
            .arg(fixture_path(name))
            .args(["--out"])
            .arg(&out_png)
            .arg("--bench")
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "CLI failed for {name}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            stdout.contains("decode_ms="),
            "missing bench timing for {name}: {stdout}"
        );

        let png_bytes = std::fs::read(&out_png).unwrap();
        assert!(
            png_bytes.starts_with(PNG_MAGIC),
            "output for {name} is not a valid PNG"
        );
    }

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn cli_decodes_dng_full_flag() {
    let temp_dir = std::env::temp_dir().join("ocula_cli_tests_full");
    let _ = std::fs::remove_dir_all(&temp_dir);
    std::fs::create_dir_all(&temp_dir).unwrap();
    let out_png = temp_dir.join("dng_full.png");

    let output = Command::new(cli_bin())
        .args(["decode"])
        .arg(fixture_path("valid.dng"))
        .args(["--full", "--out"])
        .arg(&out_png)
        .arg("--bench")
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "CLI --full failed for valid.dng: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let png_bytes = std::fs::read(&out_png).unwrap();
    assert!(png_bytes.starts_with(PNG_MAGIC));

    let _ = std::fs::remove_dir_all(&temp_dir);
}

#[test]
fn cli_returns_nonzero_on_malformed_inputs() {
    for name in [
        "empty.bin",
        "truncated.webp",
        "truncated.svg",
        "truncated.jxl",
        "truncated.psd",
        "truncated.heic",
        "truncated.avif",
        "truncated.cr2",
        "truncated.dng",
        "truncated.ai",
        "truncated.eps",
        "invalid_non_pdf.ai",
        "no_preview.eps",
        "bomb_oversized.psd",
        "bomb_memory.psd",
        "bomb_oversized.eps",
    ] {
        let output = Command::new(cli_bin())
            .args(["decode"])
            .arg(fixture_path(name))
            .output()
            .unwrap();
        assert!(
            !output.status.success(),
            "expected non-zero exit for malformed input {name}"
        );
    }
}
