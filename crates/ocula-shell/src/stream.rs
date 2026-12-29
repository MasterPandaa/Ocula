use std::ffi::c_void;
use std::io::SeekFrom;

use ocula_core::{OculaError, Result};
use ocula_decoders_video::VideoStreamSource;
use windows::Win32::Foundation::{S_FALSE, S_OK};
use windows::Win32::System::Com::{
    IStream, STATFLAG_NONAME, STATSTG, STREAM_SEEK_CUR, STREAM_SEEK_END, STREAM_SEEK_SET,
};

/// 256 KiB streaming read chunk matching FFmpeg's `AVIOContext` buffer size.
pub const STREAM_CHUNK_SIZE: usize = 256 * 1024;

/// Reads up to `max_bytes` from the start of a COM `IStream` for container sniffing
/// and rewinds the stream back to offset 0.
pub fn read_istream_prefix(stream: &IStream, max_bytes: usize) -> Result<Vec<u8>> {
    // SAFETY: `stream` is a valid COM `IStream` reference provided by the caller.
    let _ = unsafe { stream.Seek(0, STREAM_SEEK_SET, None) };

    let mut out = Vec::new();
    let mut chunk = vec![0u8; STREAM_CHUNK_SIZE.min(max_bytes.max(1))];

    while out.len() < max_bytes {
        let to_read = (max_bytes - out.len()).min(chunk.len());
        let mut bytes_read: u32 = 0;

        // SAFETY: `chunk` has length `>= to_read` and `bytes_read` is a valid stack slot.
        let hr = unsafe {
            stream.Read(
                chunk.as_mut_ptr().cast::<c_void>(),
                to_read as u32,
                Some(&mut bytes_read),
            )
        };
        if hr != S_OK && hr != S_FALSE {
            return Err(OculaError::Io(std::io::Error::other(format!(
                "IStream::Read failed with HRESULT 0x{:08X}",
                hr.0 as u32
            ))));
        }

        let read_len = bytes_read as usize;
        if read_len == 0 {
            break;
        }
        if read_len > to_read {
            return Err(OculaError::InvalidData(
                "IStream::Read reported more bytes than requested".to_string(),
            ));
        }

        let new_len = out
            .len()
            .checked_add(read_len)
            .ok_or(OculaError::InvalidData(
                "prefix length overflow".to_string(),
            ))?;
        out.try_reserve(read_len)
            .map_err(|_| OculaError::AllocationFailed {
                requested_bytes: new_len,
            })?;
        if let Some(slice) = chunk.get(..read_len) {
            out.extend_from_slice(slice);
        }

        if hr == S_FALSE && read_len < to_read {
            break;
        }
    }

    // SAFETY: Rewind back to offset 0 so the decoder reads from the beginning.
    let _ = unsafe { stream.Seek(0, STREAM_SEEK_SET, None) };
    Ok(out)
}

/// Reads an image COM `IStream` in 256 KiB chunks using fallible allocation.
///
/// Container file size is intentionally not capped at `MAX_BUFFER_BYTES` (512 MiB);
/// pixel buffer limits remain strictly enforced inside every decoder before allocation.
pub fn read_istream_streaming(stream: &IStream) -> Result<Vec<u8>> {
    // SAFETY: `stream` is a valid COM `IStream` reference provided by the caller.
    let _ = unsafe { stream.Seek(0, STREAM_SEEK_SET, None) };

    let mut out = Vec::new();
    let mut chunk = ocula_core::try_alloc_buffer(STREAM_CHUNK_SIZE)?;

    loop {
        let mut bytes_read: u32 = 0;

        // SAFETY: `chunk` has length `STREAM_CHUNK_SIZE` and `bytes_read` is a valid stack slot.
        let hr = unsafe {
            stream.Read(
                chunk.as_mut_ptr().cast::<c_void>(),
                STREAM_CHUNK_SIZE as u32,
                Some(&mut bytes_read),
            )
        };
        if hr != S_OK && hr != S_FALSE {
            return Err(OculaError::Io(std::io::Error::other(format!(
                "IStream::Read failed with HRESULT 0x{:08X}",
                hr.0 as u32
            ))));
        }

        let read_len = bytes_read as usize;
        if read_len == 0 {
            break;
        }
        if read_len > STREAM_CHUNK_SIZE {
            return Err(OculaError::InvalidData(
                "IStream::Read reported more bytes than requested".to_string(),
            ));
        }

        let new_len = out
            .len()
            .checked_add(read_len)
            .ok_or(OculaError::AllocationFailed {
                requested_bytes: usize::MAX,
            })?;
        out.try_reserve(read_len)
            .map_err(|_| OculaError::AllocationFailed {
                requested_bytes: new_len,
            })?;
        if let Some(slice) = chunk.get(..read_len) {
            out.extend_from_slice(slice);
        }

        if hr == S_FALSE && read_len < STREAM_CHUNK_SIZE {
            break;
        }
    }

    Ok(out)
}

/// Borrowed COM `IStream` adapter feeding FFmpeg's 256 KiB streaming `AVIOContext`.
pub struct IStreamVideoSource<'a> {
    stream: &'a IStream,
}

impl<'a> IStreamVideoSource<'a> {
    pub fn new(stream: &'a IStream) -> Self {
        Self { stream }
    }
}

impl VideoStreamSource for IStreamVideoSource<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let to_read = buf.len().min(u32::MAX as usize) as u32;
        let mut bytes_read: u32 = 0;

        // SAFETY: `buf` is a live writable byte slice of at least `to_read` bytes.
        let hr = unsafe {
            self.stream.Read(
                buf.as_mut_ptr().cast::<c_void>(),
                to_read,
                Some(&mut bytes_read),
            )
        };
        if hr != S_OK && hr != S_FALSE {
            return Err(std::io::Error::other(format!(
                "IStream::Read failed with HRESULT 0x{:08X}",
                hr.0 as u32
            )));
        }
        Ok((bytes_read as usize).min(buf.len()))
    }

    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let (move_by, origin) = match pos {
            SeekFrom::Start(offset) => {
                let signed = i64::try_from(offset).map_err(|_| {
                    std::io::Error::new(std::io::ErrorKind::InvalidInput, "seek offset overflow")
                })?;
                (signed, STREAM_SEEK_SET)
            }
            SeekFrom::Current(delta) => (delta, STREAM_SEEK_CUR),
            SeekFrom::End(delta) => (delta, STREAM_SEEK_END),
        };
        let mut new_pos: u64 = 0;
        // SAFETY: `new_pos` is a valid writable stack slot matching `IStream::Seek`.
        unsafe { self.stream.Seek(move_by, origin, Some(&mut new_pos)) }
            .map_err(|err| std::io::Error::other(format!("IStream::Seek failed: {err}")))?;
        Ok(new_pos)
    }

    fn byte_len(&mut self) -> Option<u64> {
        let mut stat = STATSTG::default();
        // SAFETY: `stat` is a valid writable `STATSTG` stack struct and `STATFLAG_NONAME` skips name allocation.
        if unsafe { self.stream.Stat(&mut stat, STATFLAG_NONAME) }.is_ok() {
            return Some(stat.cbSize);
        }

        let mut cur: u64 = 0;
        // SAFETY: Queries current position to restore after measuring end offset.
        if unsafe { self.stream.Seek(0, STREAM_SEEK_CUR, Some(&mut cur)) }.is_err() {
            return None;
        }
        let mut end: u64 = 0;
        // SAFETY: Queries end-of-stream byte offset.
        let end_res = unsafe { self.stream.Seek(0, STREAM_SEEK_END, Some(&mut end)) };
        if let Ok(signed) = i64::try_from(cur) {
            // SAFETY: Restores original seek position recorded above.
            let _ = unsafe { self.stream.Seek(signed, STREAM_SEEK_SET, None) };
        }
        end_res.ok().map(|()| end)
    }
}
