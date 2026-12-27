//! Failed sign-in attempts per address: upstream's `AuthenticationService`
//! locks an address out for 5 minutes after 5 failures (D29). Kept in memory;
//! a restart forgets it, which only shortens a lockout. An IPv6 address
//! counts by its /64, as one client usually holds a whole one.

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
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
    last: Instant,
}

/// The bucket an address's attempts count in: an IPv4 address (an
/// IPv4-mapped one read as such), or an IPv6 address's /64, so rotating
/// through one's own addresses doesn't escape the lockout.
fn bucket(address: Option<IpAddr>) -> Option<IpAddr> {
    let address = address?.to_canonical();
    Some(match address {
        IpAddr::V4(_) => address,
        IpAddr::V6(v6) => IpAddr::V6((u128::from(v6) & !u128::from(u64::MAX)).into()),
    })
}

/// Warns once that attempts from unknown addresses share one bucket: a
/// proxy on the Unix socket that doesn't send `X-Forwarded-For` makes
/// every client one, so one person's failures lock everyone out.
fn warn_unknown_address() {
    static WARNED: AtomicBool = AtomicBool::new(false);
    if !WARNED.swap(true, Ordering::Relaxed) {
        tracing::warn!(
            "a sign-in came without a client address (a proxy not sending X-Forwarded-For?): \
             such attempts share one lockout"
        );
    }
}

impl LoginLockout {
    /// When the address may try again, if it is locked out at `now`.
    pub fn locked_until(&self, address: Option<IpAddr>, now: Instant) -> Option<Instant> {
        let address = bucket(address);
        let attempts = self.attempts.lock().ok()?;
        attempts
            .get(&address)
            .and_then(|entry| entry.locked_until)
            .filter(|until| *until > now)
    }

    /// Starts an attempt: `Err` with when the address may try again if it
    /// is locked out, else the attempt counts as a failure until
    /// [`Self::record_success`] says otherwise. Counting before the
    /// password is checked means attempts sent side by side can't all
    /// pass the lockout before any has failed: the fifth in a row locks
    /// the address out and starts the count again.
    ///
    /// # Errors
    /// The address is locked out.
    pub fn begin_attempt(&self, address: Option<IpAddr>, now: Instant) -> Result<(), Instant> {
        let address = bucket(address);
        if address.is_none() {
            warn_unknown_address();
        }
        let Ok(mut attempts) = self.attempts.lock() else {
            return Ok(());
        };
        // Forget addresses quiet for a lockout's length and not locked
        // out, so the map doesn't grow without bound.
        attempts.retain(|_, entry| {
            entry.locked_until.is_some_and(|until| until > now)
                || now.saturating_duration_since(entry.last) < LOCKOUT_DURATION
        });
        let entry = attempts.entry(address).or_insert(Attempts {
            failures: 0,
            locked_until: None,
            last: now,
        });
        if let Some(until) = entry.locked_until.filter(|until| *until > now) {
            return Err(until);
        }
        entry.last = now;
        entry.failures += 1;
        if entry.failures >= MAX_FAILED_ATTEMPTS {
            entry.failures = 0;
            entry.locked_until = Some(now + LOCKOUT_DURATION);
        }
        Ok(())
    }

    /// A failure, counted as one attempt: [`Self::begin_attempt`] then
    /// no success.
    pub fn record_failure(&self, address: Option<IpAddr>, now: Instant) {
        let _ = self.begin_attempt(address, now);
    }

    pub fn record_success(&self, address: Option<IpAddr>) {
        let address = bucket(address);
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

    #[test]
    fn attempts_count_before_their_outcome() {
        let lockout = LoginLockout::default();
        let address = Some(IpAddr::from([192, 0, 2, 1]));
        let start = Instant::now();
        // Five sent at once, none finished: the sixth is refused.
        for _ in 0..5 {
            assert!(
                lockout.begin_attempt(address, start).is_ok(),
                "the first five attempts at once are let through"
            );
        }
        assert_eq!(
            lockout.begin_attempt(address, start),
            Err(start + LOCKOUT_DURATION)
        );
    }

    #[test]
    fn quiet_addresses_are_forgotten() {
        let lockout = LoginLockout::default();
        let start = Instant::now();
        lockout.record_failure(Some(IpAddr::from([192, 0, 2, 1])), start);
        lockout.record_failure(Some(IpAddr::from([192, 0, 2, 2])), start + LOCKOUT_DURATION);
        assert_eq!(lockout.attempts.lock().unwrap().len(), 1);
    }

    #[test]
    fn an_ipv6_address_counts_by_its_64() {
        let lockout = LoginLockout::default();
        let start = Instant::now();
        for host in 1..=5_u16 {
            let address = IpAddr::from([0x2001, 0xdb8, 0, 1, 0, 0, 0, host]);
            lockout.record_failure(Some(address), start);
        }
        let same_64 = Some(IpAddr::from([0x2001, 0xdb8, 0, 1, 9, 9, 9, 9]));
        assert!(
            lockout.locked_until(same_64, start).is_some(),
            "failures across one /64 lock its other addresses out"
        );
        let other_64 = Some(IpAddr::from([0x2001, 0xdb8, 0, 2, 0, 0, 0, 1]));
        assert_eq!(lockout.locked_until(other_64, start), None);
        let mapped = "::ffff:192.0.2.1".parse().ok();
        lockout.record_failure(mapped, start);
        assert_eq!(
            lockout
                .attempts
                .lock()
                .unwrap()
                .get(&bucket(mapped))
                .map(|a| a.failures),
            Some(1)
        );
        assert_eq!(bucket(mapped), Some(IpAddr::from([192, 0, 2, 1])));
    }
}
