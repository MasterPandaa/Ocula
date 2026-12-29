use std::panic::AssertUnwindSafe;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::decoder::{DecodeOptions, ImageDecoder};
use crate::error::{OculaError, Result};
use crate::frame::DecodedFrame;
use crate::guard::catch_panic;

/// Maximum concurrent decode worker threads permitted in the global pool.
pub const MAX_DECODE_WORKERS: usize = 4;

/// Default timeout for image thumbnail decoding (2 seconds).
pub const DEFAULT_IMAGE_THUMBNAIL_TIMEOUT: Duration = Duration::from_secs(2);

/// Default timeout for full-resolution image decoding (10 seconds).
pub const DEFAULT_IMAGE_DECODE_TIMEOUT: Duration = Duration::from_secs(10);

/// Default timeout for video probe and thumbnail extraction (2 seconds).
pub const DEFAULT_VIDEO_THUMBNAIL_TIMEOUT: Duration = Duration::from_secs(2);

/// Default timeout for opening a video playback session (10 seconds).
pub const DEFAULT_VIDEO_OPEN_TIMEOUT: Duration = Duration::from_secs(10);

struct PoolState {
    active: Mutex<usize>,
    cvar: Condvar,
}

impl PoolState {
    fn new() -> Self {
        Self {
            active: Mutex::new(0),
            cvar: Condvar::new(),
        }
    }
}

struct PermitGuard(Arc<PoolState>);

impl Drop for PermitGuard {
    fn drop(&mut self) {
        if let Ok(mut active) = self.0.active.lock() {
            *active = active.saturating_sub(1);
            self.0.cvar.notify_one();
        }
    }
}

/// Bounded worker pool enforcing a hard concurrency cap and per-call deadline.
///
/// Timed-out workers stay counted in `active` until they finish so detached threads
/// can never pile up past `max_workers` and COM `DllCanUnloadNow` waits safely.
pub struct BoundedDecodePool {
    state: Arc<PoolState>,
    max_workers: usize,
}

impl BoundedDecodePool {
    pub fn new(max_workers: usize) -> Self {
        Self {
            state: Arc::new(PoolState::new()),
            max_workers: max_workers.max(1),
        }
    }

    pub fn max_workers(&self) -> usize {
        self.max_workers
    }

    pub fn active_workers(&self) -> usize {
        self.state.active.lock().map(|g| *g).unwrap_or(0)
    }

    pub fn run_with_timeout<T, F>(&self, timeout: Duration, job: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        let timeout_ms = timeout.as_millis().min(u64::MAX as u128) as u64;
        let deadline = Instant::now() + timeout;

        {
            let mut active = self
                .state
                .active
                .lock()
                .map_err(|_| OculaError::InternalPanic)?;
            while *active >= self.max_workers {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(OculaError::Timeout { timeout_ms });
                }
                let (guard, wait_res) = self
                    .state
                    .cvar
                    .wait_timeout(active, remaining)
                    .map_err(|_| OculaError::InternalPanic)?;
                active = guard;
                if wait_res.timed_out() && *active >= self.max_workers {
                    return Err(OculaError::Timeout { timeout_ms });
                }
            }
            *active += 1;
        }

        let state_for_thread = Arc::clone(&self.state);
        let (tx, rx) = mpsc::sync_channel::<Result<T>>(1);

        let handle = match std::thread::Builder::new()
            .name("ocula-decode".to_string())
            .spawn(move || {
                let _permit = PermitGuard(state_for_thread);
                let result = catch_panic(AssertUnwindSafe(job));
                let _ = tx.send(result);
            }) {
            Ok(h) => h,
            Err(err) => {
                // Release the slot immediately if OS thread creation failed.
                let _permit = PermitGuard(Arc::clone(&self.state));
                return Err(OculaError::Io(err));
            }
        };

        let remaining = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(remaining) {
            Ok(res) => {
                // Wait briefly for the worker thread to exit DLL code pages before returning.
                let _ = handle.join();
                res
            }
            Err(RecvTimeoutError::Timeout) => {
                // Detach intentionally; PermitGuard keeps the slot occupied until exit.
                drop(handle);
                Err(OculaError::Timeout { timeout_ms })
            }
            Err(RecvTimeoutError::Disconnected) => {
                let _ = handle.join();
                Err(OculaError::InternalPanic)
            }
        }
    }
}

static GLOBAL_POOL: OnceLock<BoundedDecodePool> = OnceLock::new();

/// Returns the process-wide bounded decode worker pool (`MAX_DECODE_WORKERS = 4`).
pub fn global_decode_pool() -> &'static BoundedDecodePool {
    GLOBAL_POOL.get_or_init(|| BoundedDecodePool::new(MAX_DECODE_WORKERS))
}

/// Returns the number of currently active (including detached timed-out) decode workers.
pub fn active_decode_workers() -> usize {
    GLOBAL_POOL
        .get()
        .map(BoundedDecodePool::active_workers)
        .unwrap_or(0)
}

/// Executes `job` on the global bounded decode pool with a hard `timeout`.
pub fn run_with_timeout<T, F>(timeout: Duration, job: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T> + Send + 'static,
{
    global_decode_pool().run_with_timeout(timeout, job)
}

/// Runs an [`ImageDecoder::decode`] call on the global bounded worker pool with `timeout`.
pub fn decode_with_timeout<D>(
    decoder: D,
    data: Vec<u8>,
    options: DecodeOptions,
    timeout: Duration,
) -> Result<DecodedFrame>
where
    D: ImageDecoder + 'static,
{
    run_with_timeout(timeout, move || decoder.decode(&data, &options))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ExifOrientation, ImageFormat, ImageInfo};
    use std::sync::Barrier;

    struct SlowStubDecoder {
        delay: Duration,
    }

    impl ImageDecoder for SlowStubDecoder {
        fn format(&self) -> ImageFormat {
            ImageFormat::WebP
        }

        fn can_decode(&self, _header: &[u8]) -> bool {
            true
        }

        fn probe(&self, _data: &[u8]) -> Result<ImageInfo> {
            std::thread::sleep(self.delay);
            Ok(ImageInfo {
                format: ImageFormat::WebP,
                width: 1,
                height: 1,
                has_alpha: true,
                orientation: ExifOrientation::Normal,
            })
        }

        fn decode(&self, _data: &[u8], _options: &DecodeOptions) -> Result<DecodedFrame> {
            std::thread::sleep(self.delay);
            DecodedFrame::new_bgra8(1, 1, vec![0, 0, 0, 255])
        }
    }

    #[test]
    fn fast_job_completes_successfully() {
        let pool = BoundedDecodePool::new(2);
        let value = pool
            .run_with_timeout(Duration::from_secs(1), || Ok(42u32))
            .unwrap();
        assert_eq!(value, 42);
        assert_eq!(pool.active_workers(), 0);
    }

    #[test]
    fn slow_decoder_stub_times_out_promptly() {
        let start = Instant::now();
        let err = decode_with_timeout(
            SlowStubDecoder {
                delay: Duration::from_millis(400),
            },
            vec![0u8; 16],
            DecodeOptions::default(),
            Duration::from_millis(50),
        )
        .unwrap_err();
        let elapsed = start.elapsed();

        assert!(
            matches!(err, OculaError::Timeout { timeout_ms: 50 }),
            "unexpected error: {err:?}"
        );
        assert!(
            elapsed < Duration::from_millis(250),
            "timeout took too long: {elapsed:?}"
        );
    }

    #[test]
    fn enforces_max_four_worker_concurrency_cap() {
        let pool = Arc::new(BoundedDecodePool::new(MAX_DECODE_WORKERS));
        let release = Arc::new(Barrier::new(MAX_DECODE_WORKERS + 1));
        let started = Arc::new(Barrier::new(MAX_DECODE_WORKERS + 1));

        let mut waiters = Vec::new();
        for _ in 0..MAX_DECODE_WORKERS {
            let p = Arc::clone(&pool);
            let s = Arc::clone(&started);
            let r = Arc::clone(&release);
            waiters.push(std::thread::spawn(move || {
                p.run_with_timeout(Duration::from_secs(5), move || {
                    s.wait();
                    r.wait();
                    Ok(())
                })
            }));
        }

        // Wait until all 4 workers are actively inside their jobs.
        started.wait();
        assert_eq!(pool.active_workers(), MAX_DECODE_WORKERS);

        // A 5th job must time out waiting for a slot without exceeding the cap.
        let fifth_err = pool
            .run_with_timeout(Duration::from_millis(40), || Ok(99u8))
            .unwrap_err();
        assert!(matches!(fifth_err, OculaError::Timeout { timeout_ms: 40 }));
        assert_eq!(pool.active_workers(), MAX_DECODE_WORKERS);

        // Unblock the 4 workers and confirm pool returns to 0 active.
        release.wait();
        for w in waiters {
            w.join().unwrap().unwrap();
        }
        assert_eq!(pool.active_workers(), 0);
    }
}
