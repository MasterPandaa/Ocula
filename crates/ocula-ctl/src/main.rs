#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

mod acl;
mod registry;
mod spec;
mod thumbcache;

use std::io::{self, BufRead, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use spec::{ExportFormat, Scope};

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliScope {
    User,
    Machine,
}

impl From<CliScope> for Scope {
    fn from(value: CliScope) -> Self {
        match value {
            CliScope::User => Scope::User,
            CliScope::Machine => Scope::Machine,
        }
    }
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum CliExportFormat {
    Text,
    Reg,
    Wix,
    Inno,
}

impl From<CliExportFormat> for ExportFormat {
    fn from(value: CliExportFormat) -> Self {
        match value {
            CliExportFormat::Text => ExportFormat::Text,
            CliExportFormat::Reg => ExportFormat::Reg,
            CliExportFormat::Wix => ExportFormat::Wix,
            CliExportFormat::Inno => ExportFormat::Inno,
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "ocula-ctl",
    about = "Ocula native Windows COM/WIC/MF registration and Plug-and-Play manager"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Register Ocula Shell, WIC, and Media Foundation handlers.
    Install {
        /// Registry scope (`machine` for all users, `user` for current user).
        #[arg(long, value_enum, default_value_t = CliScope::Machine)]
        scope: CliScope,

        /// Directory containing ocula_shell.dll, ocula_wic.dll, ocula_mf.dll, and FFmpeg DLLs.
        #[arg(long)]
        dir: Option<PathBuf>,

        /// Optional destination folder to copy the full Ocula package into before registering.
        #[arg(long)]
        copy_to: Option<PathBuf>,

        /// Print planned actions without modifying files, registry, or ACLs.
        #[arg(long)]
        dry_run: bool,

        /// Skip notifying Windows Explorer via SHChangeNotify.
        #[arg(long)]
        no_refresh: bool,
    },

    /// Cleanly unregister Ocula handlers without removing third-party associations.
    Uninstall {
        /// Registry scope (`machine` or `user`).
        #[arg(long, value_enum, default_value_t = CliScope::Machine)]
        scope: CliScope,

        /// Print planned removals without modifying the registry.
        #[arg(long)]
        dry_run: bool,

        /// Skip notifying Windows Explorer via SHChangeNotify.
        #[arg(long)]
        no_refresh: bool,
    },

    /// Show current Ocula COM/WIC/MF registration status.
    Status {
        /// Registry scope (`machine` or `user`).
        #[arg(long, value_enum, default_value_t = CliScope::Machine)]
        scope: CliScope,
    },

    /// Safely purge Windows thumbnail cache in-place and notify Explorer (never kills explorer.exe).
    Refresh,

    /// Export deterministic registry plan in text, .reg, WiX XML, or Inno Setup format.
    ExportPlan {
        /// Registry scope (`machine` or `user`).
        #[arg(long, value_enum, default_value_t = CliScope::Machine)]
        scope: CliScope,

        /// Target install directory used in exported InprocServer32 paths.
        #[arg(long, default_value = r"C:\Program Files\Ocula")]
        dir: PathBuf,

        /// Output format.
        #[arg(long, value_enum, default_value_t = CliExportFormat::Text)]
        format: CliExportFormat,
    },
}

fn default_install_dir() -> Result<PathBuf, String> {
    let exe = std::env::current_exe()
        .map_err(|err| format!("failed to resolve current executable path: {err}"))?;
    exe.parent()
        .map(PathBuf::from)
        .ok_or_else(|| "executable has no parent directory".to_string())
}

/// Normalizes Windows paths for COM `InprocServer32` registration:
/// strips stray quotes, trailing slashes (preserving drive roots), and `\\?\` extended-length prefixes.
fn normalize_win32_path(raw: PathBuf) -> PathBuf {
    let mut s = raw.to_string_lossy().trim().trim_matches('"').to_string();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        s = format!(r"\\{rest}");
    } else if let Some(rest) = s.strip_prefix(r"\\?\") {
        s = rest.to_string();
    }
    while s.len() > 3 && (s.ends_with('\\') || s.ends_with('/')) {
        s.pop();
    }
    PathBuf::from(s)
}

const REQUIRED_OCULA_DLLS: &[&str] = &["ocula_shell.dll", "ocula_wic.dll", "ocula_mf.dll"];
const REQUIRED_FFMPEG_PREFIXES: &[&str] = &[
    "avcodec-",
    "avformat-",
    "avutil-",
    "swscale-",
    "swresample-",
];

fn is_required_ffmpeg_dll(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    lower.ends_with(".dll")
        && REQUIRED_FFMPEG_PREFIXES
            .iter()
            .any(|prefix| lower.starts_with(prefix))
}

fn verify_payload_dlls(dir: &Path) -> Result<(), String> {
    let mut missing = Vec::new();
    for dll in REQUIRED_OCULA_DLLS {
        if !dir.join(dll).is_file() {
            missing.push((*dll).to_string());
        }
    }

    let mut found_prefixes = [false; 5];
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if !entry.path().is_file() {
                continue;
            }
            if let Some(name) = entry.file_name().to_str() {
                let lower = name.to_ascii_lowercase();
                if lower.ends_with(".dll") {
                    for (idx, prefix) in REQUIRED_FFMPEG_PREFIXES.iter().enumerate() {
                        if lower.starts_with(prefix) {
                            if let Some(slot) = found_prefixes.get_mut(idx) {
                                *slot = true;
                            }
                        }
                    }
                }
            }
        }
    }

    for (idx, prefix) in REQUIRED_FFMPEG_PREFIXES.iter().enumerate() {
        if found_prefixes.get(idx).copied() != Some(true) {
            missing.push(format!("{prefix}*.dll"));
        }
    }

    if !missing.is_empty() {
        return Err(format!(
            "missing required runtime DLL(s) in '{}': {}. Extract the full Ocula package before installing.",
            dir.display(),
            missing.join(", ")
        ));
    }
    Ok(())
}

fn should_copy_package_file(file_name: &str) -> bool {
    let lower = file_name.to_ascii_lowercase();
    REQUIRED_OCULA_DLLS.contains(&lower.as_str())
        || is_required_ffmpeg_dll(file_name)
        || matches!(
            lower.as_str(),
            "ocula-ctl.exe"
                | "install-ocula.cmd"
                | "uninstall-ocula.cmd"
                | "refresh-thumbnails.cmd"
                | "readme.txt"
                | "third_party_notices.md"
        )
}

fn copy_package_to_dir(src_dir: &Path, dst_dir: &Path) -> Result<usize, String> {
    verify_payload_dlls(src_dir)?;
    let norm_src = normalize_win32_path(src_dir.to_path_buf());
    let norm_dst = normalize_win32_path(dst_dir.to_path_buf());
    if norm_src
        .to_string_lossy()
        .eq_ignore_ascii_case(&norm_dst.to_string_lossy())
    {
        return Ok(0);
    }

    std::fs::create_dir_all(&norm_dst).map_err(|err| {
        format!(
            "failed to create install folder '{}': {err}",
            norm_dst.display()
        )
    })?;

    let entries = std::fs::read_dir(&norm_src).map_err(|err| {
        format!(
            "failed to read source folder '{}': {err}",
            norm_src.display()
        )
    })?;

    let mut copied = 0usize;
    for entry in entries.flatten() {
        let src_path = entry.path();
        if !src_path.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(ToOwned::to_owned) else {
            continue;
        };
        if !should_copy_package_file(&name) {
            continue;
        }
        let dst_path = norm_dst.join(&name);
        std::fs::copy(&src_path, &dst_path).map_err(|err| {
            format!(
                "failed to copy '{}' to '{}': {err} (close Explorer windows or run Refresh-Thumbnails.cmd if a DLL is locked)",
                name,
                norm_dst.display()
            )
        })?;
        copied += 1;
    }

    verify_payload_dlls(&norm_dst)?;
    Ok(copied)
}

fn default_program_files_install_dir() -> PathBuf {
    let base = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_string());
    PathBuf::from(base).join("Ocula")
}

fn print_status(scope: Scope) {
    let status = registry::query_status(scope);
    println!("scope={}", status.scope.as_str());
    println!(
        "shell={} path={}",
        if status.shell_registered {
            "registered"
        } else {
            "not_registered"
        },
        status.shell_dll_path.as_deref().unwrap_or("-")
    );
    println!(
        "wic={} path={}",
        if status.wic_registered {
            "registered"
        } else {
            "not_registered"
        },
        status.wic_dll_path.as_deref().unwrap_or("-")
    );
    println!(
        "mf={}",
        if status.mf_registered {
            "registered"
        } else {
            "not_registered"
        }
    );
}

fn notify_shell() {
    if let Err(err) = thumbcache::notify_shell_and_purge_thumbnails() {
        eprintln!("note: in-place thumbnail cache purge returned: {err}");
    }
}

fn execute_install(
    scope: Scope,
    dir: Option<PathBuf>,
    copy_to: Option<PathBuf>,
    dry_run: bool,
    no_refresh: bool,
) -> Result<(), String> {
    let source_dir = match dir {
        Some(p) => normalize_win32_path(p),
        None => normalize_win32_path(default_install_dir()?),
    };

    let target_dir = if let Some(dest) = copy_to {
        let norm_dest = normalize_win32_path(dest);
        if dry_run {
            println!(
                "[DRY-RUN] Would copy Ocula + FFmpeg DLLs from {} to {}",
                source_dir.display(),
                norm_dest.display()
            );
        } else {
            let copied = copy_package_to_dir(&source_dir, &norm_dest)?;
            if copied > 0 {
                println!("Copied {copied} package files to {}", norm_dest.display());
            }
        }
        norm_dest
    } else {
        source_dir
    };

    let abs_dir = if dry_run {
        target_dir
    } else {
        let canonical = std::fs::canonicalize(&target_dir).map_err(|err| {
            format!(
                "failed to resolve install directory {}: {err}",
                target_dir.display()
            )
        })?;
        normalize_win32_path(canonical)
    };

    if dry_run {
        let count = registry::install(scope, &abs_dir, true)?;
        println!(
            "[DRY-RUN] Would grant ALL APPLICATION PACKAGES (S-1-15-2-1) RX on {}",
            abs_dir.display()
        );
        println!(
            "[DRY-RUN] Would write {count} registry entries under {} ({})",
            scope.root_name(),
            if scope == Scope::Machine {
                "plus MFTRegister"
            } else {
                "no MFTRegister in user scope"
            }
        );
        return Ok(());
    }

    verify_payload_dlls(&abs_dir)?;
    acl::grant_app_container_read_execute(&abs_dir)?;
    let count = registry::install(scope, &abs_dir, false)?;
    if !no_refresh {
        notify_shell();
    }
    println!(
        "Installed Ocula ({count} entries, scope={}, dir={})",
        scope.as_str(),
        abs_dir.display()
    );
    print_status(scope);
    println!("\nIdle RAM usage: 0 MB.");
    println!(
        "Tip: Run Refresh-Thumbnails.cmd if previously opened folders still show blank icons."
    );
    Ok(())
}

fn execute_uninstall(scope: Scope, dry_run: bool, no_refresh: bool) -> Result<(), String> {
    let count = registry::uninstall(scope, dry_run)?;
    if dry_run {
        println!(
            "[DRY-RUN] Would inspect/remove {count} Ocula-owned registry items under {} ({})",
            scope.root_name(),
            if scope == Scope::Machine {
                "plus MFTUnregister"
            } else {
                "no MFTUnregister in user scope"
            }
        );
        return Ok(());
    }
    if !no_refresh {
        notify_shell();
    }
    println!(
        "Uninstalled Ocula ({count} items removed/restored, scope={})",
        scope.as_str()
    );
    print_status(scope);
    Ok(())
}

fn wait_for_enter() {
    print!("\nPress Enter to exit...");
    let _ = io::stdout().flush();
    let mut dummy = String::new();
    let _ = io::stdin().lock().read_line(&mut dummy);
}

fn run_interactive() -> Result<(), String> {
    let pf_dir = default_program_files_install_dir();
    let machine_status = registry::query_status(Scope::Machine);
    let user_status = registry::query_status(Scope::User);
    let active_path = machine_status
        .shell_dll_path
        .as_deref()
        .or(user_status.shell_dll_path.as_deref());

    println!("============================================================");
    println!("  Ocula — Native Windows Image & Video Codec Manager");
    println!("  Idle RAM: 0 MB | Offline | Zero Background Services");
    println!("============================================================\n");
    if let Some(dll_path) = active_path {
        println!("  STATUS: ALREADY INSTALLED & ACTIVE ({dll_path})");
        println!("  No app window is needed: thumbnails & previews work");
        println!("  automatically in File Explorer, Photos & Media Player.\n");
    } else {
        println!("  STATUS: Not installed.\n");
    }
    print_status(Scope::Machine);
    println!();
    print_status(Scope::User);
    println!("\nSelect an action:");
    println!(
        "  [1] Install for All Users -> {} (Recommended — Explorer, Photos & Media Player)",
        pf_dir.display()
    );
    println!("  [2] Install for Current User only (uses current folder — No Admin required)");
    println!("  [3] Uninstall (All Users — Restore original Windows settings)");
    println!("  [4] Uninstall (Current User)");
    println!("  [5] Refresh / Check Status");
    println!("  [Q] Quit");
    print!("\nChoice [1/2/3/4/5/Q]: ");
    let _ = io::stdout().flush();

    let mut choice = String::new();
    io::stdin()
        .lock()
        .read_line(&mut choice)
        .map_err(|err| format!("failed to read choice: {err}"))?;

    let result = match choice.trim().to_ascii_lowercase().as_str() {
        "1" => execute_install(Scope::Machine, None, Some(pf_dir), false, false),
        "2" => execute_install(Scope::User, None, None, false, false),
        "3" => execute_uninstall(Scope::Machine, false, false),
        "4" => execute_uninstall(Scope::User, false, false),
        "5" => {
            println!();
            print_status(Scope::Machine);
            println!();
            print_status(Scope::User);
            Ok(())
        }
        "" | "q" | "quit" => return Ok(()),
        other => Err(format!("unknown choice '{other}'")),
    };

    if let Err(ref err) = result {
        eprintln!("\nerror: {err}");
        eprintln!("Tip: For All Users [1]/[3], double-click Install-Ocula.cmd or right-click ocula-ctl.exe -> Run as administrator.");
    }
    wait_for_enter();
    result
}

fn run(cli: Cli) -> Result<(), String> {
    let Some(command) = cli.command else {
        return run_interactive();
    };
    match command {
        Commands::Install {
            scope,
            dir,
            copy_to,
            dry_run,
            no_refresh,
        } => execute_install(scope.into(), dir, copy_to, dry_run, no_refresh),
        Commands::Uninstall {
            scope,
            dry_run,
            no_refresh,
        } => execute_uninstall(scope.into(), dry_run, no_refresh),
        Commands::Status { scope } => {
            print_status(scope.into());
            Ok(())
        }
        Commands::Refresh => {
            thumbcache::notify_shell_and_purge_thumbnails()?;
            println!("Purged Windows thumbnail cache in-place (IEmptyVolumeCache) and notified Explorer.");
            Ok(())
        }
        Commands::ExportPlan { scope, dir, format } => {
            let clean_dir = normalize_win32_path(dir);
            let rendered = spec::export_plan(scope.into(), &clean_dir, format.into());
            print!("{rendered}");
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_win32_paths_for_com_registration() {
        assert_eq!(
            normalize_win32_path(PathBuf::from(r"\\?\C:\Program Files\Ocula\")),
            PathBuf::from(r"C:\Program Files\Ocula")
        );
        assert_eq!(
            normalize_win32_path(PathBuf::from(r"\\?\UNC\server\share\Ocula\")),
            PathBuf::from(r"\\server\share\Ocula")
        );
        assert_eq!(
            normalize_win32_path(PathBuf::from(r#""C:\Tools\Ocula\""#)),
            PathBuf::from(r"C:\Tools\Ocula")
        );
        assert_eq!(
            normalize_win32_path(PathBuf::from(r"C:\")),
            PathBuf::from(r"C:\")
        );
    }

    #[test]
    fn verifies_and_copies_all_eight_runtime_dlls() {
        let base = std::env::temp_dir().join(format!("ocula_ctl_test_{}", std::process::id()));
        let src = base.join("src");
        let dst = base.join("dst");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&src).expect("create src");

        // Missing FFmpeg DLLs must fail verification.
        for dll in REQUIRED_OCULA_DLLS {
            std::fs::write(src.join(dll), b"stub").expect("write ocula dll");
        }
        let err = verify_payload_dlls(&src).expect_err("must reject missing ffmpeg DLLs");
        assert!(err.contains("avcodec-*.dll"));

        // Add all 5 FFmpeg DLLs + ocula-ctl.exe + helper scripts.
        for f in [
            "avcodec-62.dll",
            "avformat-62.dll",
            "avutil-60.dll",
            "swscale-9.dll",
            "swresample-6.dll",
            "ocula-ctl.exe",
            "Uninstall-Ocula.cmd",
            "Refresh-Thumbnails.cmd",
            "README.txt",
            "THIRD_PARTY_NOTICES.md",
        ] {
            std::fs::write(src.join(f), b"stub").expect("write payload file");
        }
        verify_payload_dlls(&src).expect("all 8 DLLs present");

        let copied = copy_package_to_dir(&src, &dst).expect("copy package");
        assert_eq!(copied, 13);
        verify_payload_dlls(&dst).expect("destination has all 8 DLLs");
        assert!(dst.join("avcodec-62.dll").is_file());
        assert!(dst.join("ocula-ctl.exe").is_file());

        let _ = std::fs::remove_dir_all(&base);
    }
}
