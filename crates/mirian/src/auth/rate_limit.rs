//! Login throttling with a growing delay, per client IP and per account.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

#[derive(Debug)]
struct Entry {
    failures: u32,
    blocked_until: Option<Instant>,
    last_failure: Instant,
}

/// Counts failures per key. After `free_attempts` failures, each further failure blocks
/// the key for 1 s, 2 s, 4 s, … up to `max_delay`. Success clears the key.
#[derive(Debug)]
pub struct RateLimiter {
    entries: Mutex<HashMap<String, Entry>>,
    free_attempts: u32,
    max_delay: Duration,
    forget_after: Duration,
    /// The panel is reachable from the internet: one free attempt, blocks up to an hour.
    strict: AtomicBool,
}

/// Limits while the panel is public.
const STRICT_FREE_ATTEMPTS: u32 = 1;
const STRICT_MAX_DELAY: Duration = Duration::from_hours(1);

impl Default for RateLimiter {
    fn default() -> Self {
        Self::new(3, Duration::from_mins(15))
    }
}

impl RateLimiter {
    pub fn new(free_attempts: u32, max_delay: Duration) -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            free_attempts,
            max_delay,
            forget_after: Duration::from_hours(24),
            strict: AtomicBool::new(false),
        }
    }

    /// Switches the stricter limits for a publicly reachable panel on or off.
    pub fn set_strict(&self, strict: bool) {
        self.strict.store(strict, Ordering::Relaxed);
    }

    fn limits(&self) -> (u32, Duration) {
        if self.strict.load(Ordering::Relaxed) {
            (
                STRICT_FREE_ATTEMPTS.min(self.free_attempts),
                STRICT_MAX_DELAY.max(self.max_delay),
            )
        } else {
            (self.free_attempts, self.max_delay)
        }
    }

    /// Checks whether any of `keys` is blocked.
    ///
    /// # Errors
    /// Returns the longest remaining wait among the blocked keys.
    pub fn check(&self, keys: &[String]) -> Result<(), Duration> {
        let now = Instant::now();
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        let wait = keys
            .iter()
            .filter_map(|k| entries.get(k)?.blocked_until)
            .filter(|until| *until > now)
            .map(|until| until - now)
            .max();
        wait.map_or(Ok(()), Err)
    }

    /// Records a failed attempt for every key.
    pub fn failure(&self, keys: &[String]) {
        let now = Instant::now();
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if entries.len() > 10_000 {
            let forget_after = self.forget_after;
            entries.retain(|_, e| now.duration_since(e.last_failure) < forget_after);
        }
        let (free_attempts, max_delay) = self.limits();
        for key in keys {
            let entry = entries.entry(key.clone()).or_insert(Entry {
                failures: 0,
                blocked_until: None,
                last_failure: now,
            });
            entry.failures = entry.failures.saturating_add(1);
            entry.last_failure = now;
            if entry.failures > free_attempts {
                let exponent = (entry.failures - free_attempts - 1).min(22);
                let delay = Duration::from_secs(1u64 << exponent).min(max_delay);
                entry.blocked_until = Some(now + delay);
            }
        }
    }

    /// Clears the keys after a successful attempt.
    pub fn success(&self, keys: &[String]) {
        let mut entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        for key in keys {
            entries.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_attempts_then_growing_delay() {
        let limiter = RateLimiter::new(2, Duration::from_secs(60));
        let keys = vec!["ip:1.2.3.4".to_owned()];
        limiter.failure(&keys);
        limiter.failure(&keys);
        assert!(limiter.check(&keys).is_ok());
        limiter.failure(&keys);
        let first = limiter.check(&keys).unwrap_err();
        assert!(first <= Duration::from_secs(1));
        limiter.failure(&keys);
        let second = limiter.check(&keys).unwrap_err();
        assert!(second > Duration::from_secs(1) && second <= Duration::from_secs(2));
    }

    #[test]
    fn delay_is_capped() {
        let limiter = RateLimiter::new(0, Duration::from_secs(5));
        let keys = vec!["user:alice".to_owned()];
        for _ in 0..40 {
            limiter.failure(&keys);
        }
        assert!(limiter.check(&keys).unwrap_err() <= Duration::from_secs(5));
    }

    #[test]
    fn strict_mode_blocks_sooner_and_longer() {
        let limiter = RateLimiter::default();
        limiter.set_strict(true);
        let keys = vec!["ip:203.0.113.9".to_owned()];
        limiter.failure(&keys);
        assert!(limiter.check(&keys).is_ok());
        limiter.failure(&keys);
        assert!(limiter.check(&keys).is_err());
        for _ in 0..30 {
            limiter.failure(&keys);
        }
        let wait = limiter.check(&keys).unwrap_err();
        assert!(wait > Duration::from_mins(15) && wait <= Duration::from_hours(1));
        limiter.set_strict(false);
        limiter.success(&keys);
        assert!(limiter.check(&keys).is_ok());
    }

    #[test]
    fn any_blocked_key_blocks_and_success_clears() {
        let limiter = RateLimiter::new(0, Duration::from_secs(60));
        let ip = "ip:1.2.3.4".to_owned();
        let user = "user:alice".to_owned();
        limiter.failure(std::slice::from_ref(&user));
        assert!(limiter.check(&[ip.clone(), user.clone()]).is_err());
        assert!(limiter.check(std::slice::from_ref(&ip)).is_ok());
        limiter.success(&[ip.clone(), user.clone()]);
        assert!(limiter.check(&[ip, user]).is_ok());
    }
}
