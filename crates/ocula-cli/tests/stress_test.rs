use std::path::PathBuf;
use std::process::Command;

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
}

fn target_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ocula-cli"))
        .parent()
        .expect("ocula-cli binary must live in target/<profile>")
        .to_path_buf()
}

#[test]
fn stress_test_smoke_zero_leaks_and_clean_unload() {
    let dir = target_dir();
    let shell_dll = dir.join("ocula_shell.dll");
    let wic_dll = dir.join("ocula_wic.dll");
    let mf_dll = dir.join("ocula_mf.dll");
    assert!(shell_dll.exists(), "missing {}", shell_dll.display());
    assert!(wic_dll.exists(), "missing {}", wic_dll.display());
    assert!(mf_dll.exists(), "missing {}", mf_dll.display());

    let output = Command::new(env!("CARGO_BIN_EXE_ocula-cli"))
        .args(["stress-test", "--iterations", "200", "--unload-every", "50"])
        .arg("--fixtures-dir")
        .arg(fixtures_dir())
        .arg("--shell-dll")
        .arg(&shell_dll)
        .arg("--wic-dll")
        .arg(&wic_dll)
        .arg("--mf-dll")
        .arg(&mf_dll)
        .output()
        .expect("failed to execute ocula-cli stress-test");

    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "stress-test smoke failed:\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stdout.contains("stress=OK"),
        "missing stress=OK marker: {stdout}"
    );
    assert!(
        stdout.contains("unload_cycles=4"),
        "expected 4 clean unload cycles: {stdout}"
    );
}
