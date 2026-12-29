use std::ffi::c_void;

use ocula_core::{OculaError, Result};
use windows::Win32::Foundation::{S_FALSE, S_OK};
use windows::Win32::System::Com::{IStream, STREAM_SEEK_CUR, STREAM_SEEK_SET};

const CHUNK_SIZE: usize = 256 * 1024;

/// Reads a COM `IStream` in 256 KiB chunks using fallible allocation.
///
/// Container file size is intentionally not capped at `MAX_BUFFER_BYTES` (512 MiB);
/// pixel buffer limits remain strictly enforced inside every decoder before allocation.
pub fn read_istream_streaming(stream: &IStream) -> Result<Vec<u8>> {
    // SAFETY: `stream` is a valid COM `IStream` reference provided by the caller.
    let _ = unsafe { stream.Seek(0, STREAM_SEEK_SET, None) };

    let mut out = Vec::new();
    let mut chunk = ocula_core::try_alloc_buffer(CHUNK_SIZE)?;

    loop {
        let mut bytes_read: u32 = 0;

        // SAFETY: `chunk` has length `CHUNK_SIZE` and `bytes_read` is a valid stack slot.
        let hr = unsafe {
            stream.Read(
                chunk.as_mut_ptr().cast::<c_void>(),
                CHUNK_SIZE as u32,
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
        if read_len > CHUNK_SIZE {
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

        if hr == S_FALSE && read_len < CHUNK_SIZE {
            break;
        }
    }

    Ok(out)
}

/// Reads up to `max_bytes` from the start of a COM `IStream` for `QueryCapability`
/// and restores the original seek position before returning.
pub fn read_istream_prefix(stream: &IStream, max_bytes: usize) -> Result<Vec<u8>> {
    let mut original_pos: u64 = 0;
    // SAFETY: `original_pos` is a valid stack pointer for `IStream::Seek`.
    let has_pos = unsafe { stream.Seek(0, STREAM_SEEK_CUR, Some(&mut original_pos)) }.is_ok();
    // SAFETY: Rewinds seekable stream to offset 0 before sniffing.
    let _ = unsafe { stream.Seek(0, STREAM_SEEK_SET, None) };

    let mut out = Vec::new();
    let mut chunk = vec![0u8; CHUNK_SIZE.min(max_bytes.max(1))];

    while out.len() < max_bytes {
        let to_read = (max_bytes - out.len()).min(chunk.len());
        let mut bytes_read: u32 = 0;

        // SAFETY: `chunk.len() >= to_read` and `bytes_read` is a valid stack slot.
        let hr = unsafe {
            stream.Read(
                chunk.as_mut_ptr().cast::<c_void>(),
                to_read as u32,
                Some(&mut bytes_read),
            )
        };

        if hr != S_OK && hr != S_FALSE {
            break;
        }
        let read_len = (bytes_read as usize).min(to_read);
        if read_len == 0 {
            break;
        }
        let new_len = out
            .len()
            .checked_add(read_len)
            .ok_or(OculaError::MemoryLimitExceeded {
                requested_bytes: u64::MAX,
                max_bytes: max_bytes as u64,
            })?;
        if new_len > max_bytes {
            return Err(OculaError::MemoryLimitExceeded {
                requested_bytes: new_len as u64,
                max_bytes: max_bytes as u64,
            });
        }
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

    if has_pos {
        if let Ok(pos) = i64::try_from(original_pos) {
            // SAFETY: Restores original seek position recorded prior to prefix sniffing.
            let _ = unsafe { stream.Seek(pos, STREAM_SEEK_SET, None) };
        }
    }

    Ok(out)
}
