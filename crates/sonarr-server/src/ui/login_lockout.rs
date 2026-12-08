//! Failed sign-in attempts per address: upstream's `AuthenticationService`
//! locks an address out for 5 minutes after 5 failures (D29). Kept in memory;
//! a restart forgets it, which only shortens a lockout.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::time::Duration;
use std::time::Instant;

const MAX_FAILED_ATTEMPTS: u32 = 5;
const LOCKOUT_DURATION: Duration = Duration::from_secs(5 * 60);

#[derive(Debug, Default)]
pub struct LoginLockout {
    attempts: Mutex<HashMap<Option<IpAddr>, Attempts>>,
}

#[derive(Debug, Clone, Copy)]
struct Attempts {
    failures: u32,
    locked_until: Option<Instant>,
}

impl LoginLockout {
    /// When the address may try again, if it is locked out at `now`.
    pub fn locked_until(&self, address: Option<IpAddr>, now: Instant) -> Option<Instant> {
        let attempts = self.attempts.lock().ok()?;
        attempts
            .get(&address)
            .and_then(|entry| entry.locked_until)
            .filter(|until| *until > now)
    }

    /// Counts a failure; the fifth in a row locks the address out and starts
    /// the count again.
    pub fn record_failure(&self, address: Option<IpAddr>, now: Instant) {
        let Ok(mut attempts) = self.attempts.lock() else {
            return;
        };
        // Forget lockouts that ended, so the map doesn't grow without bound.
        attempts.retain(|_, entry| {
            entry.failures > 0 || entry.locked_until.is_some_and(|until| until > now)
        });
        let entry = attempts.entry(address).or_insert(Attempts {
            failures: 0,
            locked_until: None,
        });
        entry.failures += 1;
        if entry.failures >= MAX_FAILED_ATTEMPTS {
            entry.failures = 0;
            entry.locked_until = Some(now + LOCKOUT_DURATION);
        }
    }

    pub fn record_success(&self, address: Option<IpAddr>) {
        if let Ok(mut attempts) = self.attempts.lock() {
            attempts.remove(&address);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn five_failures_lock_an_address_for_five_minutes() {
        let lockout = LoginLockout::default();
        let address = Some(IpAddr::from([192, 0, 2, 1]));
        let other = Some(IpAddr::from([192, 0, 2, 2]));
        let start = Instant::now();
        for _ in 0..4 {
            lockout.record_failure(address, start);
        }
        assert_eq!(
            lockout.locked_until(address, start),
            None,
            "four failures are allowed"
        );
        lockout.record_failure(address, start);
        assert_eq!(
            lockout.locked_until(address, start),
            Some(start + LOCKOUT_DURATION)
        );
        assert_eq!(lockout.locked_until(other, start), None, "per address");
        let later = start + LOCKOUT_DURATION;
        assert_eq!(
            lockout.locked_until(address, later),
            None,
            "the lockout ends"
        );
        lockout.record_failure(address, later);
        lockout.record_success(address);
        for _ in 0..4 {
            lockout.record_failure(address, later);
        }
        assert_eq!(
            lockout.locked_until(address, later),
            None,
            "a success resets the count"
        );
    }
}
