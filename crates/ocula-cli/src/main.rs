#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

mod com_harness;
mod mf_harness;
mod stress_test;
mod wic_harness;

use std::fs::File;
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use clap::{Parser, Subcommand};
use ocula_core::{
    read_bounded, DecodeOptions, DecodedFrame, ImageFormat, VideoDecoder, VideoThumbnailOptions,
    MAX_BUFFER_BYTES,
};
use ocula_decoders_image::decode_auto;
use ocula_decoders_video::FfmpegVideoDecoder;

const THUMBNAIL_TARGET_MS: f64 = 150.0;
const VIDEO_THUMBNAIL_TARGET_MS: f64 = 400.0;

#[derive(Debug, Parser)]
#[command(
    name = "ocula-cli",
    about = "Ocula image/video decoder CLI, benchmark, and isolated COM DLL test harness"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Decode an image file to BGRA8 and optionally write a PNG output.
    Decode {
        /// Input image path.
        input: PathBuf,

        /// Optional output PNG file path.
        #[arg(long)]
        out: Option<PathBuf>,

        /// Print decode timing and PRD thumbnail target status.
        #[arg(long)]
        bench: bool,

        /// Optional maximum edge size hint in pixels.
        #[arg(long)]
        max_edge: Option<u32>,

        /// Disable embedded thumbnail/preview fast-path and force full decode.
        #[arg(long)]
        full: bool,
    },

    /// Probe video metadata using FFmpeg (LGPL).
    VideoProbe {
        /// Input video path.
        input: PathBuf,
    },

    /// Extract a representative video keyframe thumbnail using FFmpeg (LGPL).
    VideoThumb {
        /// Input video path.
        input: PathBuf,

        /// Optional output PNG file path.
        #[arg(long)]
        out: Option<PathBuf>,

        /// Optional maximum edge length in pixels.
        #[arg(long)]
        max_edge: Option<u32>,

        /// Print decode timing and PRD video thumbnail target status.
        #[arg(long)]
        bench: bool,
    },

    /// Verify ocula_shell.dll in isolation via LoadLibraryExW + DllGetClassObject.
    TestCom {
        /// Path to ocula_shell.dll.
        #[arg(long)]
        dll: PathBuf,

        /// Input image or video file path.
        #[arg(long)]
        file: PathBuf,

        /// Requested thumbnail edge size in pixels.
        #[arg(long, default_value_t = 256)]
        size: u32,

        /// Optional PNG path to save the thumbnail returned by IThumbnailProvider.
        #[arg(long)]
        out: Option<PathBuf>,

        /// Expect graceful COM failure (e.g., corrupt/malformed files) while still verifying clean unload.
        #[arg(long)]
        expect_fail: bool,
    },

    /// Verify ocula_wic.dll in isolation via LoadLibraryExW + DllGetClassObject.
    TestWic {
        /// Path to ocula_wic.dll.
        #[arg(long)]
        dll: PathBuf,

        /// Input image file path.
        #[arg(long)]
        file: PathBuf,

        /// Optional PNG path to save the frame decoded via IWICBitmapFrameDecode::CopyPixels.
        #[arg(long)]
        out: Option<PathBuf>,

        /// Expect graceful WIC failure (e.g., corrupt/malformed files) while still verifying clean unload.
        #[arg(long)]
        expect_fail: bool,
    },

    /// Verify ocula_mf.dll in isolation via LoadLibraryExW + DllGetClassObject.
    TestMf {
        /// Path to ocula_mf.dll.
        #[arg(long)]
        dll: PathBuf,

        /// Input video file path.
        #[arg(long)]
        file: PathBuf,

        /// Seek target in milliseconds for playback seek verification.
        #[arg(long, default_value_t = 500)]
        seek_ms: u64,

        /// Expect graceful MF failure (e.g., corrupt/malformed files) while still verifying clean unload.
        #[arg(long)]
        expect_fail: bool,
    },

    /// Verify ocula_mf.dll WinRT activation (DllGetActivationFactory -> IMediaExtension + IMFTransform).
    TestMfWinrt {
        /// Path to ocula_mf.dll.
        #[arg(long)]
        dll: PathBuf,
    },

    /// Run high-iteration decode and COM DLL load/unload stress test for memory/handle leak checks.
    StressTest {
        /// Total stress iterations to execute.
        #[arg(long, default_value_t = 10_000)]
        iterations: usize,

        /// Unload and reload COM DLLs every N iterations, asserting DllCanUnloadNow == S_OK.
        #[arg(long, default_value_t = 250)]
        unload_every: usize,

        /// Directory containing valid and corrupt test fixtures.
        #[arg(long, default_value = "tests/fixtures")]
        fixtures_dir: PathBuf,

        /// Optional path to ocula_shell.dll.
        #[arg(long)]
        shell_dll: Option<PathBuf>,

        /// Optional path to ocula_wic.dll.
        #[arg(long)]
        wic_dll: Option<PathBuf>,

        /// Optional path to ocula_mf.dll.
        #[arg(long)]
        mf_dll: Option<PathBuf>,

        /// Maximum allowed memory growth in MiB after warm-up.
        #[arg(long, default_value_t = 24)]
        max_mem_growth_mb: usize,

        /// Maximum allowed OS handle count delta after warm-up.
        #[arg(long, default_value_t = 4)]
        max_handle_delta: i64,
    },
}

fn write_png(path: &Path, frame: &DecodedFrame) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)
                .map_err(|err| format!("failed to create output directory: {err}"))?;
        }
    }

    let rgba = frame
        .to_rgba8()
        .map_err(|err| format!("failed to convert BGRA8 to RGBA8: {err}"))?;
    let file = File::create(path).map_err(|err| format!("failed to create PNG file: {err}"))?;
    let writer = BufWriter::new(file);

    let mut encoder = png::Encoder::new(writer, frame.width(), frame.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut png_writer = encoder
        .write_header()
        .map_err(|err| format!("failed to write PNG header: {err}"))?;
    png_writer
        .write_image_data(&rgba)
        .map_err(|err| format!("failed to write PNG pixel data: {err}"))?;
    Ok(())
}

fn format_status(format: ImageFormat, elapsed_ms: f64) -> &'static str {
    let target = match format {
        ImageFormat::Raw => VIDEO_THUMBNAIL_TARGET_MS,
        _ => THUMBNAIL_TARGET_MS,
    };
    if elapsed_ms <= target {
        "PASS"
    } else {
        "SLOW"
    }
}

fn run_decode(
    input: &Path,
    out: Option<&Path>,
    bench: bool,
    max_edge: Option<u32>,
    full: bool,
) -> Result<(), String> {
    let mut file =
        File::open(input).map_err(|err| format!("failed to open {}: {err}", input.display()))?;
    let data = read_bounded(&mut file, MAX_BUFFER_BYTES)
        .map_err(|err| format!("failed to read {}: {err}", input.display()))?;

    let options = DecodeOptions {
        max_edge,
        prefer_thumbnail_fast_path: !full,
    };

    let start = Instant::now();
    let (format, frame) = decode_auto(&data, &options)
        .map_err(|err| format!("decode failed for {}: {err}", input.display()))?;
    let elapsed = start.elapsed();

    if let Some(out_path) = out {
        write_png(out_path, &frame)?;
    }

    if bench {
        let elapsed_ms = elapsed.as_secs_f64() * 1000.0;
        let elapsed_us = elapsed.as_micros();
        let status = format_status(format, elapsed_ms);
        println!(
            "format={} dims={}x{} bytes={} decode_ms={elapsed_ms:.3} decode_us={elapsed_us} target={status}",
            format.name(),
            frame.width(),
            frame.height(),
            frame.byte_len()
        );
    } else {
        println!(
            "Decoded {} ({}x{}, {} bytes BGRA8)",
            format.name(),
            frame.width(),
            frame.height(),
            frame.byte_len()
        );
    }

    Ok(())
}

fn run_video_probe(input: &Path) -> Result<(), String> {
    let mut file =
        File::open(input).map_err(|err| format!("failed to open {}: {err}", input.display()))?;
    let data = read_bounded(&mut file, MAX_BUFFER_BYTES)
        .map_err(|err| format!("failed to read {}: {err}", input.display()))?;
    let meta = FfmpegVideoDecoder
        .probe(&data)
        .map_err(|err| format!("video probe failed for {}: {err}", input.display()))?;
    println!(
        "container={} codec={}({}) dims={}x{} duration_us={:?} fps={}/{} bit_rate={:?}",
        meta.container_name,
        meta.codec.name(),
        meta.codec_name,
        meta.width,
        meta.height,
        meta.duration_us,
        meta.frame_rate_num,
        meta.frame_rate_den,
        meta.bit_rate
    );
    Ok(())
}

fn run_video_thumb(
    input: &Path,
    out: Option<&Path>,
    max_edge: Option<u32>,
    bench: bool,
) -> Result<(), String> {
    let mut file =
        File::open(input).map_err(|err| format!("failed to open {}: {err}", input.display()))?;
    let data = read_bounded(&mut file, MAX_BUFFER_BYTES)
        .map_err(|err| format!("failed to read {}: {err}", input.display()))?;
    let options = VideoThumbnailOptions {
        max_edge,
        seek_percent: 10,
    };

    let start = Instant::now();
    let frame = FfmpegVideoDecoder
        .decode_thumbnail(&data, &options)
        .map_err(|err| format!("video thumbnail failed for {}: {err}", input.display()))?;
    let elapsed = start.elapsed();

    if let Some(out_path) = out {
        write_png(out_path, &frame)?;
    }

    if bench {
        let elapsed_ms = elapsed.as_secs_f64() * 1000.0;
        let elapsed_us = elapsed.as_micros();
        let status = if elapsed_ms <= VIDEO_THUMBNAIL_TARGET_MS {
            "PASS"
        } else {
            "SLOW"
        };
        println!(
            "dims={}x{} bytes={} decode_ms={elapsed_ms:.3} decode_us={elapsed_us} target={status}",
            frame.width(),
            frame.height(),
            frame.byte_len()
        );
    } else {
        println!(
            "Extracted video thumbnail ({}x{}, {} bytes BGRA8)",
            frame.width(),
            frame.height(),
            frame.byte_len()
        );
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        Commands::Decode {
            input,
            out,
            bench,
            max_edge,
            full,
        } => run_decode(&input, out.as_deref(), bench, max_edge, full),
        Commands::VideoProbe { input } => run_video_probe(&input),
        Commands::VideoThumb {
            input,
            out,
            max_edge,
            bench,
        } => run_video_thumb(&input, out.as_deref(), max_edge, bench),
        Commands::TestCom {
            dll,
            file,
            size,
            out,
            expect_fail,
        } => com_harness::run_test_com(&dll, &file, size, out.as_deref(), expect_fail, write_png),
        Commands::TestWic {
            dll,
            file,
            out,
            expect_fail,
        } => wic_harness::run_test_wic(&dll, &file, out.as_deref(), expect_fail, write_png),
        Commands::TestMf {
            dll,
            file,
            seek_ms,
            expect_fail,
        } => mf_harness::run_test_mf(&dll, &file, seek_ms, expect_fail),
        Commands::TestMfWinrt { dll } => mf_harness::run_test_mf_winrt(&dll),
        Commands::StressTest {
            iterations,
            unload_every,
            fixtures_dir,
            shell_dll,
            wic_dll,
            mf_dll,
            max_mem_growth_mb,
            max_handle_delta,
        } => stress_test::run_stress_test(
            iterations,
            unload_every,
            &fixtures_dir,
            shell_dll.as_deref(),
            wic_dll.as_deref(),
            mf_dll.as_deref(),
            max_mem_growth_mb,
            max_handle_delta,
        ),
    };

    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            ExitCode::FAILURE
        }
    }
}
