use std::panic::{catch_unwind, UnwindSafe};

use crate::error::{OculaError, Result};

/// Defense-in-depth panic barrier for decoder entry points and COM/FFI boundaries.
pub fn catch_panic<F, T>(f: F) -> Result<T>
where
    F: FnOnce() -> Result<T> + UnwindSafe,
{
    match catch_unwind(f) {
        Ok(res) => res,
        Err(_) => {
            tracing::error!("caught unexpected panic inside decoder boundary");
            Err(OculaError::InternalPanic)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_panic_to_internal_panic_error() {
        let res: Result<()> = catch_panic(|| panic!("boom"));
        assert!(matches!(res, Err(OculaError::InternalPanic)));
    }

    #[test]
    fn passes_ok_through() {
        let res = catch_panic(|| Ok(42));
        assert_eq!(res.unwrap(), 42);
    }
}
