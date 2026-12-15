//! Password hashing (Argon2id), strength policy (zxcvbn) and passphrase generation.

use std::sync::LazyLock;

use anyhow::Context;
use argon2::{Algorithm, Argon2, Params, PasswordHasher, PasswordVerifier, Version};
use serde::Serialize;

use crate::random;

/// OWASP Password Storage Cheat Sheet: Argon2id, m = 19 MiB, t = 2, p = 1.
const ARGON2_MEMORY_KIB: u32 = 19_456;
const ARGON2_ITERATIONS: u32 = 2;
const ARGON2_PARALLELISM: u32 = 1;

pub const MIN_CHARS: usize = 12;
/// Upper bound to keep hashing cheap for overly long input (denial of service).
pub const MAX_BYTES: usize = 1024;
/// Minimum zxcvbn score (0–4).
pub const MIN_SCORE: u8 = 3;

const WORDLIST: &str = include_str!("../../assets/eff_large_wordlist.txt");
static WORDS: LazyLock<Vec<&'static str>> = LazyLock::new(|| WORDLIST.lines().collect());
pub const PASSPHRASE_WORDS: usize = 6;

fn hasher() -> anyhow::Result<Argon2<'static>> {
    let params = Params::new(
        ARGON2_MEMORY_KIB,
        ARGON2_ITERATIONS,
        ARGON2_PARALLELISM,
        None,
    )
    .map_err(|e| anyhow::anyhow!("invalid Argon2 parameters: {e}"))?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

/// Hashes a password into a PHC string. CPU-heavy: runs on the blocking pool.
///
/// # Errors
/// Fails if hashing fails or the blocking task is cancelled.
pub async fn hash(password: String) -> anyhow::Result<String> {
    tokio::task::spawn_blocking(move || {
        let hash = hasher()?
            .hash_password(password.as_bytes())
            .map_err(|e| anyhow::anyhow!("password hashing failed: {e}"))?;
        Ok(hash.to_string())
    })
    .await
    .context("hashing task failed")?
}

/// Verifies a password against a PHC string. CPU-heavy: runs on the blocking pool.
///
/// # Errors
/// Fails only if the blocking task is cancelled; a wrong password returns `Ok(false)`.
pub async fn verify(password: String, phc: String) -> anyhow::Result<bool> {
    tokio::task::spawn_blocking(move || {
        Ok(hasher()?
            .verify_password(password.as_bytes(), phc.as_str())
            .is_ok())
    })
    .await
    .context("verification task failed")?
}

/// A hash of a random password, used to spend the same time when a username does not
/// exist, so response timing does not reveal which usernames exist.
pub static DUMMY_HASH: LazyLock<Option<String>> = LazyLock::new(|| {
    let password = random::token().ok()?;
    hasher()
        .ok()?
        .hash_password(password.as_bytes())
        .ok()
        .map(|h| h.to_string())
});

/// Result of a strength check, sent to the UI meter.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Strength {
    /// zxcvbn score 0 (weakest) to 4.
    pub score: u8,
    /// Whether the password passes the policy.
    pub acceptable: bool,
    /// Policy problem, if any: `too_short`, `too_long`, `too_weak`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<&'static str>,
    /// zxcvbn warning as a stable code (enum variant name), localized by the UI.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// zxcvbn suggestions as stable codes.
    pub suggestions: Vec<String>,
}

/// Checks a password against the policy: at least 12 characters, at most 1024 bytes and
/// a zxcvbn score of at least 3. zxcvbn includes lists of common passwords, names and
/// words, so common passwords score 0–1 and are rejected.
pub fn assess(password: &str, username: &str) -> Strength {
    if password.len() > MAX_BYTES {
        return Strength {
            score: 0,
            acceptable: false,
            problem: Some("too_long"),
            warning: None,
            suggestions: Vec::new(),
        };
    }
    let inputs = [username, "mirian", "bitcoin", "satoshi", "electrs"];
    let entropy = zxcvbn::zxcvbn(password, &inputs);
    let score = u8::from(entropy.score());
    let feedback = entropy.feedback();
    let warning = feedback
        .and_then(zxcvbn::feedback::Feedback::warning)
        .map(|w| format!("{w:?}"));
    let suggestions = feedback
        .map(|f| f.suggestions().iter().map(|s| format!("{s:?}")).collect())
        .unwrap_or_default();
    let problem = if password.chars().count() < MIN_CHARS {
        Some("too_short")
    } else if score < MIN_SCORE {
        Some("too_weak")
    } else {
        None
    };
    Strength {
        score,
        acceptable: problem.is_none(),
        problem,
        warning,
        suggestions,
    }
}

/// Generates a passphrase of six words from the EFF large wordlist (~77 bits).
///
/// # Errors
/// Fails only if the OS random source is unavailable.
pub fn passphrase() -> anyhow::Result<String> {
    let words = &*WORDS;
    let picked = (0..PASSPHRASE_WORDS)
        .map(|_| random::index(words.len()).map(|i| words[i]))
        .collect::<anyhow::Result<Vec<_>>>()?;
    Ok(picked.join("-"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn hash_and_verify_round_trip() {
        let phc = hash("correct horse battery staple".into()).await.unwrap();
        assert!(phc.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"));
        assert!(
            verify("correct horse battery staple".into(), phc.clone())
                .await
                .unwrap()
        );
        assert!(!verify("wrong password!!".into(), phc).await.unwrap());
    }

    #[tokio::test]
    async fn verify_rejects_garbage_hash() {
        assert!(
            !verify("anything".into(), "not-a-hash".into())
                .await
                .unwrap()
        );
    }

    #[test]
    fn short_passwords_are_rejected() {
        let s = assess("Tr0ub4dor&3", "alice");
        assert!(!s.acceptable);
        assert_eq!(s.problem, Some("too_short"));
    }

    #[test]
    fn common_passwords_are_rejected() {
        for pw in [
            "password1234",
            "qwertyuiop123",
            "123456789012",
            "bitcoinbitcoin",
        ] {
            let s = assess(pw, "alice");
            assert!(!s.acceptable, "{pw} should be rejected");
            assert_eq!(s.problem, Some("too_weak"), "{pw}");
        }
    }

    #[test]
    fn username_in_password_is_weak() {
        assert!(!assess("satoshinakamoto1", "satoshinakamoto").acceptable);
    }

    #[test]
    fn strong_passwords_are_accepted() {
        let s = assess("velvet-quarry-otter-lantern", "alice");
        assert!(s.acceptable, "{s:?}");
        assert!(s.score >= MIN_SCORE);
    }

    #[test]
    fn overlong_passwords_are_rejected() {
        let s = assess(&"a".repeat(MAX_BYTES + 1), "alice");
        assert_eq!(s.problem, Some("too_long"));
    }

    #[test]
    fn passphrases_have_six_words_and_pass_policy() {
        assert_eq!(WORDS.len(), 7776);
        let p = passphrase().unwrap();
        assert_eq!(p.split('-').count(), PASSPHRASE_WORDS);
        assert!(assess(&p, "alice").acceptable, "{p}");
        assert_ne!(p, passphrase().unwrap());
    }
}
