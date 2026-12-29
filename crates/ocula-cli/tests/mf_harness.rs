use std::path::PathBuf;
use std::process::Command;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn mf_dll_path() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_ocula-cli"))
        .parent()
        .expect("ocula-cli binary must live in target/<profile>")
        .join("ocula_mf.dll")
}

#[test]
fn mf_harness_valid_video_fixtures() {
    let dll = mf_dll_path();
    assert!(
        dll.exists(),
        "ocula_mf.dll missing at {} (build -p ocula-mf first)",
        dll.display()
    );

    let bin = env!("CARGO_BIN_EXE_ocula-cli");
    for name in [
        "valid_hevc.mp4",
        "valid_vp9.webm",
        "valid_av1.mkv",
        "valid_prores.mov",
        "valid_mpeg2.mpg",
        "valid_flv.flv",
        "valid_theora.ogv",
    ] {
        let output = Command::new(bin)
            .args(["test-mf", "--dll"])
            .arg(&dll)
            .arg("--file")
            .arg(fixture_path(name))
            .args(["--seek-ms", "500"])
            .output()
            .expect("failed to execute ocula-cli test-mf");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "test-mf failed for {name}:\nstdout: {stdout}\nstderr: {stderr}"
        );
        assert!(
            stdout.contains("mf=OK"),
            "missing mf=OK for {name}: {stdout}"
        );
        assert!(
            stdout.contains("dll_can_unload_now=0x00000000"),
            "DLL leak detected for {name}: {stdout}"
        );
    }
}

#[test]
fn mf_harness_corrupt_video_fixtures() {
    let dll = mf_dll_path();
    assert!(
        dll.exists(),
        "ocula_mf.dll missing at {} (build -p ocula-mf first)",
        dll.display()
    );

    let bin = env!("CARGO_BIN_EXE_ocula-cli");
    for name in [
        "empty.bin",
        "truncated.mp4",
        "truncated.mkv",
        "corrupt_video.webm",
    ] {
        let output = Command::new(bin)
            .args(["test-mf", "--dll"])
            .arg(&dll)
            .arg("--file")
            .arg(fixture_path(name))
            .arg("--expect-fail")
            .output()
            .expect("failed to execute ocula-cli test-mf");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "test-mf --expect-fail failed for {name}:\nstdout: {stdout}\nstderr: {stderr}"
        );
        assert!(
            stdout.contains("mf=EXPECTED_FAIL"),
            "missing EXPECTED_FAIL for {name}: {stdout}"
        );
        assert!(
            stdout.contains("dll_can_unload_now=0x00000000"),
            "DLL leak detected for {name}: {stdout}"
        );
    }
}

#[test]
fn mf_winrt_activation_factory_harness() {
    let dll = mf_dll_path();
    assert!(
        dll.exists(),
        "ocula_mf.dll missing at {} (build -p ocula-mf first)",
        dll.display()
    );

    let bin = env!("CARGO_BIN_EXE_ocula-cli");
    let output = Command::new(bin)
        .args(["test-mf-winrt", "--dll"])
        .arg(&dll)
        .output()
        .expect("failed to execute ocula-cli test-mf-winrt");
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "test-mf-winrt failed:\nstdout: {stdout}\nstderr: {stderr}"
    );
    assert!(
        stdout.contains("mf_winrt=OK"),
        "missing mf_winrt=OK: {stdout}"
    );
    assert!(
        stdout.contains("dll_can_unload_now=0x00000000"),
        "DLL leak detected for test-mf-winrt: {stdout}"
    );
}
