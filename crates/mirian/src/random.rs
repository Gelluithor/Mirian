//! Cryptographically secure randomness from the operating system.

use anyhow::Context;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

/// Fills an array with random bytes.
///
/// # Errors
/// Fails only if the OS random source is unavailable.
pub fn bytes<const N: usize>() -> anyhow::Result<[u8; N]> {
    let mut buf = [0u8; N];
    getrandom::fill(&mut buf).map_err(|e| anyhow::anyhow!("OS random source failed: {e}"))?;
    Ok(buf)
}

/// A 256-bit random token, base64url-encoded.
///
/// # Errors
/// Fails only if the OS random source is unavailable.
pub fn token() -> anyhow::Result<String> {
    Ok(URL_SAFE_NO_PAD.encode(bytes::<32>()?))
}

/// A uniformly distributed index in `0..n` (rejection sampling, no modulo bias).
///
/// # Errors
/// Fails if `n` is zero or the OS random source is unavailable.
pub fn index(n: usize) -> anyhow::Result<usize> {
    let n = u64::try_from(n).context("range too large")?;
    anyhow::ensure!(n > 0, "empty range");
    let zone = u64::MAX - (u64::MAX % n);
    loop {
        let value = u64::from_le_bytes(bytes::<8>()?);
        if value < zone {
            return usize::try_from(value % n).context("index out of range");
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn tokens_are_unique_and_long() {
        let a = super::token().unwrap();
        let b = super::token().unwrap();
        assert_ne!(a, b);
        assert_eq!(a.len(), 43);
    }

    #[test]
    fn index_stays_in_range() {
        for _ in 0..1000 {
            assert!(super::index(7).unwrap() < 7);
        }
        assert!(super::index(0).is_err());
    }
}
