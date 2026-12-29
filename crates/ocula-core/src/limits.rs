use std::io::Read;

use crate::error::{OculaError, Result};

/// Maximum permitted image width or height in pixels.
pub const MAX_DIMENSION: u32 = 32_768;

/// Maximum permitted allocation for a single decoded buffer (512 MiB).
pub const MAX_BUFFER_BYTES: usize = 512 * 1024 * 1024;

/// Bytes per pixel for BGRA8 frames.
pub const BGRA8_BYTES_PER_PIXEL: usize = 4;

/// Validates image dimensions assuming BGRA8 (4 bytes per pixel) output.
pub fn validate_dimensions(width: u32, height: u32) -> Result<usize> {
    validate_dimensions_with_bpp(width, height, BGRA8_BYTES_PER_PIXEL)
}

/// Validates image dimensions and checks that `width * height * bytes_per_pixel`
/// does not overflow and stays within [`MAX_BUFFER_BYTES`].
pub fn validate_dimensions_with_bpp(
    width: u32,
    height: u32,
    bytes_per_pixel: usize,
) -> Result<usize> {
    if width == 0 || height == 0 {
        return Err(OculaError::ZeroDimensions { width, height });
    }
    if bytes_per_pixel == 0 {
        return Err(OculaError::InvalidData(
            "bytes_per_pixel must be greater than zero".to_string(),
        ));
    }
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(OculaError::DimensionsExceeded {
            width,
            height,
            max_dimension: MAX_DIMENSION,
        });
    }

    let max_bytes = MAX_BUFFER_BYTES as u64;
    let total = u64::from(width)
        .checked_mul(u64::from(height))
        .and_then(|pixels| pixels.checked_mul(bytes_per_pixel as u64))
        .ok_or(OculaError::MemoryLimitExceeded {
            requested_bytes: u64::MAX,
            max_bytes,
        })?;

    if total > max_bytes {
        return Err(OculaError::MemoryLimitExceeded {
            requested_bytes: total,
            max_bytes,
        });
    }

    usize::try_from(total).map_err(|_| OculaError::MemoryLimitExceeded {
        requested_bytes: total,
        max_bytes,
    })
}

/// Fallibly allocates a zero-initialized byte buffer bounded by [`MAX_BUFFER_BYTES`].
pub fn try_alloc_buffer(len: usize) -> Result<Vec<u8>> {
    if len > MAX_BUFFER_BYTES {
        return Err(OculaError::MemoryLimitExceeded {
            requested_bytes: len as u64,
            max_bytes: MAX_BUFFER_BYTES as u64,
        });
    }
    let mut buf = Vec::new();
    buf.try_reserve_exact(len)
        .map_err(|_| OculaError::AllocationFailed {
            requested_bytes: len,
        })?;
    buf.resize(len, 0);
    Ok(buf)
}

/// Reads a stream into memory while enforcing a hard upper bound of `max_bytes`
/// using fallible chunked allocation (`try_reserve`).
pub fn read_bounded<R: Read>(reader: &mut R, max_bytes: usize) -> Result<Vec<u8>> {
    const CHUNK_SIZE: usize = 64 * 1024;
    let mut out = Vec::new();
    let mut chunk = try_alloc_buffer(CHUNK_SIZE.min(max_bytes.saturating_add(1)).max(1))?;

    loop {
        let remaining = max_bytes.saturating_sub(out.len());
        let to_read = if remaining == 0 {
            1
        } else {
            remaining.min(chunk.len())
        };
        let Some(buf_slice) = chunk.get_mut(..to_read) else {
            return Err(OculaError::InvalidData(
                "bounded read buffer slice error".to_string(),
            ));
        };
        let read_len = reader.read(buf_slice)?;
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
        if let Some(data) = chunk.get(..read_len) {
            out.extend_from_slice(data);
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_zero_dimensions() {
        assert!(matches!(
            validate_dimensions(0, 10),
            Err(OculaError::ZeroDimensions { .. })
        ));
        assert!(matches!(
            validate_dimensions(10, 0),
            Err(OculaError::ZeroDimensions { .. })
        ));
    }

    #[test]
    fn checks_max_dimension_boundary() {
        assert_eq!(validate_dimensions(MAX_DIMENSION, 1).unwrap(), 131_072);
        assert_eq!(validate_dimensions(1, MAX_DIMENSION).unwrap(), 131_072);
        assert!(matches!(
            validate_dimensions(MAX_DIMENSION + 1, 1),
            Err(OculaError::DimensionsExceeded { .. })
        ));
        assert!(matches!(
            validate_dimensions(1, MAX_DIMENSION + 1),
            Err(OculaError::DimensionsExceeded { .. })
        ));
    }

    #[test]
    fn checks_max_buffer_bytes_boundary() {
        // 16384 * 8192 * 4 = 536_870_912 bytes (exact 512 MiB limit)
        assert_eq!(
            validate_dimensions(16_384, 8_192).unwrap(),
            MAX_BUFFER_BYTES
        );
        assert!(matches!(
            validate_dimensions(16_384, 8_193),
            Err(OculaError::MemoryLimitExceeded { .. })
        ));
    }

    #[test]
    fn rejects_u32_overflow() {
        assert!(matches!(
            validate_dimensions(u32::MAX, u32::MAX),
            Err(OculaError::DimensionsExceeded { .. })
        ));
        assert!(matches!(
            validate_dimensions_with_bpp(MAX_DIMENSION, MAX_DIMENSION, usize::MAX),
            Err(OculaError::MemoryLimitExceeded { .. })
        ));
    }

    #[test]
    fn try_alloc_buffer_enforces_limit() {
        let small = try_alloc_buffer(64).unwrap();
        assert_eq!(small.len(), 64);
        assert!(small.iter().all(|&b| b == 0));
        assert!(matches!(
            try_alloc_buffer(MAX_BUFFER_BYTES + 1),
            Err(OculaError::MemoryLimitExceeded { .. })
        ));
    }

    #[test]
    fn read_bounded_enforces_limit() {
        let payload = vec![0xABu8; 32];
        let ok = read_bounded(&mut payload.as_slice(), 32).unwrap();
        assert_eq!(ok.len(), 32);

        let err = read_bounded(&mut payload.as_slice(), 31);
        assert!(matches!(err, Err(OculaError::MemoryLimitExceeded { .. })));
    }
}
