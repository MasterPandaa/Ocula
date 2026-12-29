use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use ocula_mf::source::OculaMediaSource;
use windows::core::{implement, Error, Interface, Result, HRESULT};
use windows::Win32::Foundation::{E_NOTIMPL, E_POINTER, STG_E_ACCESSDENIED, S_FALSE, S_OK};
use windows::Win32::Media::MediaFoundation::{
    IMFMediaEventGenerator, IMFMediaStream, MEEndOfStream, MEMediaSample, MENewStream,
    MESourceStarted, MEStreamStarted, MFCreateMFByteStreamOnStream, MFShutdown, MFStartup,
    MFSTARTUP_FULL, MF_EVENT_FLAG_NO_WAIT, MF_VERSION,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Com::{
    CoInitializeEx, CoUninitialize, ISequentialStream_Impl, IStream, IStream_Impl,
    COINIT_MULTITHREADED, LOCKTYPE, STATFLAG, STATSTG, STGC, STREAM_SEEK, STREAM_SEEK_CUR,
    STREAM_SEEK_END, STREAM_SEEK_SET,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::GetCurrentProcess;

const SPARSE_VIRTUAL_LEN: u64 = 640 * 1024 * 1024; // 640 MiB (> 600 MiB)
const MAX_ALLOWED_RSS_BYTES: usize = 64 * 1024 * 1024; // 64 MiB
const MAX_ALLOWED_BYTES_READ: u64 = 8 * 1024 * 1024; // 8 MiB

struct ComGuard;
impl Drop for ComGuard {
    fn drop(&mut self) {
        // SAFETY: Pairs with successful `CoInitializeEx` in test.
        unsafe {
            CoUninitialize();
        }
    }
}

struct MfGuard;
impl Drop for MfGuard {
    fn drop(&mut self) {
        // SAFETY: Pairs with successful `MFStartup` in test.
        unsafe {
            let _ = MFShutdown();
        }
    }
}

#[implement(IStream)]
struct SparseVideoStream {
    prefix: Arc<Vec<u8>>,
    total_len: u64,
    pos: AtomicU64,
    bytes_read: Arc<AtomicU64>,
}

impl SparseVideoStream {
    fn new(valid_mp4: Vec<u8>, total_len: u64, bytes_read: Arc<AtomicU64>) -> Self {
        let mut prefix = valid_mp4;
        let free_size = total_len.saturating_sub(prefix.len() as u64);
        assert!(free_size >= 16);
        prefix.extend_from_slice(&1u32.to_be_bytes());
        prefix.extend_from_slice(b"free");
        prefix.extend_from_slice(&free_size.to_be_bytes());
        Self {
            prefix: Arc::new(prefix),
            total_len,
            pos: AtomicU64::new(0),
            bytes_read,
        }
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl ISequentialStream_Impl for SparseVideoStream_Impl {
    fn Read(&self, pv: *mut c_void, cb: u32, pcbread: *mut u32) -> HRESULT {
        if pv.is_null() {
            return E_POINTER;
        }
        let cur = self.pos.load(Ordering::Acquire);
        let remaining = self.total_len.saturating_sub(cur);
        let to_read = remaining.min(u64::from(cb)) as usize;
        if to_read > 0 {
            // SAFETY: Caller guarantees `pv` is writable for `cb >= to_read` bytes.
            let dst = unsafe { std::slice::from_raw_parts_mut(pv.cast::<u8>(), to_read) };
            let prefix_len = self.prefix.len() as u64;
            if cur < prefix_len {
                let copy_n = (prefix_len - cur).min(to_read as u64) as usize;
                let start = cur as usize;
                dst[..copy_n].copy_from_slice(&self.prefix[start..start + copy_n]);
                if copy_n < to_read {
                    dst[copy_n..].fill(0);
                }
            } else {
                dst.fill(0);
            }
            self.pos.store(cur + to_read as u64, Ordering::Release);
            self.bytes_read.fetch_add(to_read as u64, Ordering::AcqRel);
        }
        if !pcbread.is_null() {
            // SAFETY: `pcbread` was validated non-null above.
            unsafe {
                *pcbread = to_read as u32;
            }
        }
        if (to_read as u32) < cb {
            S_FALSE
        } else {
            S_OK
        }
    }

    fn Write(&self, _pv: *const c_void, _cb: u32, _pcbwritten: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

#[allow(clippy::not_unsafe_ptr_arg_deref)]
impl IStream_Impl for SparseVideoStream_Impl {
    fn Seek(&self, dlibmove: i64, dworigin: STREAM_SEEK, plibnewposition: *mut u64) -> Result<()> {
        let cur = self.pos.load(Ordering::Acquire);
        let base = if dworigin == STREAM_SEEK_SET {
            0i128
        } else if dworigin == STREAM_SEEK_CUR {
            i128::from(cur)
        } else if dworigin == STREAM_SEEK_END {
            i128::from(self.total_len)
        } else {
            return Err(Error::from(E_NOTIMPL));
        };
        let target = base + i128::from(dlibmove);
        if target < 0 || target > i128::from(self.total_len) {
            return Err(Error::from(windows::Win32::Foundation::E_INVALIDARG));
        }
        let next = target as u64;
        self.pos.store(next, Ordering::Release);
        if !plibnewposition.is_null() {
            // SAFETY: `plibnewposition` was validated non-null above.
            unsafe {
                *plibnewposition = next;
            }
        }
        Ok(())
    }

    fn SetSize(&self, _libnewsize: u64) -> Result<()> {
        Err(Error::from(STG_E_ACCESSDENIED))
    }

    fn CopyTo(
        &self,
        _pstm: windows_core::Ref<IStream>,
        _cb: u64,
        _pcbread: *mut u64,
        _pcbwritten: *mut u64,
    ) -> Result<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn Commit(&self, _grfcommitflags: &STGC) -> Result<()> {
        Ok(())
    }

    fn Revert(&self) -> Result<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn LockRegion(&self, _liboffset: u64, _cb: u64, _dwlocktype: &LOCKTYPE) -> Result<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn UnlockRegion(&self, _liboffset: u64, _cb: u64, _dwlocktype: u32) -> Result<()> {
        Err(Error::from(E_NOTIMPL))
    }

    fn Stat(&self, pstatstg: *mut STATSTG, _grfstatflag: &STATFLAG) -> Result<()> {
        if pstatstg.is_null() {
            return Err(Error::from(E_POINTER));
        }
        // SAFETY: `pstatstg` was validated non-null above.
        unsafe {
            *pstatstg = STATSTG {
                cbSize: self.total_len,
                ..Default::default()
            };
        }
        Ok(())
    }

    fn Clone(&self) -> Result<IStream> {
        Err(Error::from(E_NOTIMPL))
    }
}

fn current_rss_bytes() -> usize {
    let mut pmc = PROCESS_MEMORY_COUNTERS {
        cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        ..Default::default()
    };
    // SAFETY: `GetCurrentProcess()` returns a valid pseudo-handle and `pmc` matches `sizeof`.
    let res = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            &mut pmc,
            std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
        )
    };
    assert!(res.is_ok(), "GetProcessMemoryInfo failed: {res:?}");
    pmc.WorkingSetSize
}

fn fixture_bytes(name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("tests")
        .join("fixtures")
        .join(name);
    std::fs::read(path).unwrap()
}

#[test]
fn mf_streams_640mb_sparse_video_with_low_rss() {
    // SAFETY: Initializes COM MTA and Media Foundation for this test thread.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap() };
    let _com = ComGuard;
    // SAFETY: Initializes Media Foundation platform.
    unsafe { MFStartup(MF_VERSION, MFSTARTUP_FULL).unwrap() };
    let _mf = MfGuard;

    let mp4 = fixture_bytes("valid_hevc.mp4");
    let bytes_read = Arc::new(AtomicU64::new(0));
    let sparse_istream: IStream =
        SparseVideoStream::new(mp4, SPARSE_VIRTUAL_LEN, Arc::clone(&bytes_read)).into();
    // SAFETY: Wraps custom sparse `IStream` in an `IMFByteStream`.
    let mf_stream = unsafe { MFCreateMFByteStreamOnStream(&sparse_istream) }.unwrap();

    let rss_before = current_rss_bytes();
    let source = OculaMediaSource::from_byte_stream(mf_stream).unwrap();
    let source_gen: IMFMediaEventGenerator = source.cast().unwrap();
    // SAFETY: Creates presentation descriptor and starts playback from offset 0.
    let pd = unsafe { source.CreatePresentationDescriptor().unwrap() };
    let empty_pv = PROPVARIANT::default();
    // SAFETY: Starts the media source from beginning.
    unsafe { source.Start(&pd, std::ptr::null(), &empty_pv).unwrap() };

    // SAFETY: Pulls `MENewStream` and `MESourceStarted` queued synchronously.
    let new_stream_ev = unsafe { source_gen.GetEvent(MF_EVENT_FLAG_NO_WAIT).unwrap() };
    // SAFETY: Verifies event type.
    let ev_type = unsafe { new_stream_ev.GetType().unwrap() };
    assert_eq!(ev_type, MENewStream.0 as u32);
    // SAFETY: `MENewStream` carries `VT_UNKNOWN` holding `IMFMediaStream`.
    let stream: IMFMediaStream = unsafe {
        new_stream_ev
            .GetValue()
            .unwrap()
            .Anonymous
            .Anonymous
            .Anonymous
            .punkVal
            .as_ref()
            .cloned()
            .unwrap()
    }
    .cast()
    .unwrap();
    let stream_gen: IMFMediaEventGenerator = stream.cast().unwrap();
    // SAFETY: Checks `MESourceStarted`.
    let src_started = unsafe {
        source_gen
            .GetEvent(MF_EVENT_FLAG_NO_WAIT)
            .unwrap()
            .GetType()
            .unwrap()
    };
    assert_eq!(src_started, MESourceStarted.0 as u32);
    // SAFETY: Checks `MEStreamStarted`.
    let stm_started = unsafe {
        stream_gen
            .GetEvent(MF_EVENT_FLAG_NO_WAIT)
            .unwrap()
            .GetType()
            .unwrap()
    };
    assert_eq!(stm_started, MEStreamStarted.0 as u32);

    // SAFETY: Requests first decoded NV12 sample directly from the 640 MiB sparse stream.
    unsafe { stream.RequestSample(None).unwrap() };
    // SAFETY: Retrieves sample event.
    let ev = unsafe { stream_gen.GetEvent(MF_EVENT_FLAG_NO_WAIT).unwrap() };
    // SAFETY: Checks event type is sample (or EOS).
    let met = unsafe { ev.GetType().unwrap() };
    assert!(
        met == MEMediaSample.0 as u32 || met == MEEndOfStream.0 as u32,
        "unexpected event {met}"
    );
    assert_eq!(met, MEMediaSample.0 as u32);

    // SAFETY: Cleanly shuts down the media source and releases stream bridge.
    unsafe { source.Shutdown().unwrap() };

    let rss_after = current_rss_bytes();
    let read_total = bytes_read.load(Ordering::Acquire);
    println!(
        "mf_sparse_640mb: bytes_read={} KiB, rss_before={:.2} MiB, rss_after={:.2} MiB",
        read_total / 1024,
        rss_before as f64 / (1024.0 * 1024.0),
        rss_after as f64 / (1024.0 * 1024.0),
    );

    assert!(
        read_total < MAX_ALLOWED_BYTES_READ,
        "expected streaming read < 8 MiB on 640 MiB sparse stream, read {read_total} bytes"
    );
    assert!(
        rss_after < MAX_ALLOWED_RSS_BYTES,
        "expected RSS < 64 MiB after streaming 640 MiB sparse stream, got {} bytes",
        rss_after
    );
}
