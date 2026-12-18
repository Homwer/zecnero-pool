//! Variable difficulty: one share about every `target_share_secs` per
//! connection.
//!
//! A connection's difficulty is retargeted once it has sent
//! [`MIN_SHARES`] shares and [`MIN_INTERVAL`] has passed, or after
//! [`MAX_INTERVAL`] whatever it sent, so a miner whose difficulty is far too
//! high still comes down. A step is at most [`MAX_STEP`] either way, never
//! below the pool's minimum nor above the network difficulty, and a change
//! under [`HYSTERESIS_PERCENT`] is not made, so a steady miner is not sent a
//! new job every minute.

use std::time::{Duration, Instant};

use crate::job::u256::U256;

/// Shares a connection sends before its difficulty is retargeted.
pub const MIN_SHARES: u32 = 4;

/// The shortest time between retargets.
pub const MIN_INTERVAL: Duration = Duration::from_secs(60);

/// The longest time between retargets, however few shares came in.
pub const MAX_INTERVAL: Duration = Duration::from_secs(240);

/// The largest factor one retarget changes the difficulty by.
pub const MAX_STEP: u64 = 4;

/// The smallest change, in percent, that a retarget makes.
pub const HYSTERESIS_PERCENT: u64 = 10;

/// The stratum difficulty of a target: `2^256 / target`, the hashes a share
/// at that target takes on average, cut to 64 bits.
pub fn target_difficulty(target: U256) -> u64 {
    if target.is_zero() {
        return u64::MAX;
    }

    let difficulty = U256::MAX / target;

    if difficulty > U256::from(u64::MAX) {
        u64::MAX
    } else {
        difficulty.low_u64()
    }
}

/// The limits a difficulty is held to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Limits {
    /// The pool's `min_difficulty`.
    pub min: u64,

    /// The network difficulty of the current work.
    pub network: u64,
}

impl Limits {
    /// `difficulty` held to the limits: not below the minimum, and not above
    /// the network difficulty, which wins where the two cross (Regtest).
    pub fn clamp(self, difficulty: u64) -> u64 {
        difficulty.max(self.min).min(self.network.max(1))
    }
}

/// One connection's difficulty and the shares counted toward its next
/// retarget.
#[derive(Clone, Debug)]
pub struct Vardiff {
    difficulty: u64,
    fixed: bool,
    shares: u32,
    since: Instant,
    target_share_secs: u64,
}

impl Vardiff {
    /// A connection starting at `start`, held to `limits`. A `fixed`
    /// difficulty (the login's `+DIFFICULTY`) is held to the same limits and
    /// then never changes.
    pub fn new(
        start: u64,
        fixed: bool,
        target_share_secs: u64,
        limits: Limits,
        now: Instant,
    ) -> Self {
        Self {
            difficulty: limits.clamp(start),
            fixed,
            shares: 0,
            since: now,
            target_share_secs: target_share_secs.max(1),
        }
    }

    /// The difficulty the connection's jobs are issued at.
    pub fn difficulty(&self) -> u64 {
        self.difficulty
    }

    /// Whether the difficulty was fixed at login.
    pub fn is_fixed(&self) -> bool {
        self.fixed
    }

    /// Counts an accepted share.
    pub fn record_share(&mut self) {
        self.shares = self.shares.saturating_add(1);
    }

    /// Retargets if it is time to, and returns the new difficulty if it
    /// changed, so the caller sends the miner a job at it.
    pub fn retarget(&mut self, now: Instant, limits: Limits) -> Option<u64> {
        if self.fixed {
            return None;
        }

        let elapsed = now.saturating_duration_since(self.since);
        let due = (self.shares >= MIN_SHARES && elapsed >= MIN_INTERVAL) || elapsed >= MAX_INTERVAL;

        if !due {
            return None;
        }

        // The rate the miner showed, against the one aimed for:
        // difficulty * shares * target / elapsed.
        let current = u128::from(self.difficulty);
        let measured = current * u128::from(self.shares) * u128::from(self.target_share_secs) * 1000
            / elapsed.as_millis().max(1);

        let lowest = (current / u128::from(MAX_STEP)).max(1);
        let highest = current * u128::from(MAX_STEP);
        let stepped = measured.clamp(lowest, highest);
        let next = limits.clamp(u64::try_from(stepped).unwrap_or(u64::MAX));

        self.shares = 0;
        self.since = now;

        let change = u128::from(next.abs_diff(self.difficulty));

        if change * 100 < current * u128::from(HYSTERESIS_PERCENT) || next == self.difficulty {
            return None;
        }

        self.difficulty = next;

        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        min: 5_000,
        network: 1_000_000_000,
    };

    fn after(start: Instant, secs: u64) -> Instant {
        start + Duration::from_secs(secs)
    }

    #[test]
    fn the_difficulty_of_a_target_is_two_to_the_256_over_it() {
        assert_eq!(target_difficulty(U256::MAX), 1);
        assert_eq!(target_difficulty(U256::MAX / U256::from(20_000u64)), 20_000);
        assert_eq!(target_difficulty(U256::one()), u64::MAX);
        assert_eq!(target_difficulty(U256::zero()), u64::MAX);
    }

    #[test]
    fn the_start_is_held_to_the_minimum_and_the_network() {
        let now = Instant::now();

        assert_eq!(Vardiff::new(20_000, false, 15, LIMITS, now).difficulty(), 20_000);
        assert_eq!(Vardiff::new(10, false, 15, LIMITS, now).difficulty(), 5_000);

        // On a chain easier than the minimum (Regtest), the network wins.
        let easy = Limits { min: 5_000, network: 2 };
        assert_eq!(Vardiff::new(20_000, true, 15, easy, now).difficulty(), 2);
    }

    #[test]
    fn nothing_changes_before_four_shares_and_a_minute() {
        let start = Instant::now();
        let mut vardiff = Vardiff::new(20_000, false, 15, LIMITS, start);

        // Many shares, but not a minute yet.
        for _ in 0..40 {
            vardiff.record_share();
        }
        assert_eq!(vardiff.retarget(after(start, 59), LIMITS), None);

        // A minute, but three shares.
        let mut slow = Vardiff::new(20_000, false, 15, LIMITS, start);
        for _ in 0..3 {
            slow.record_share();
        }
        assert_eq!(slow.retarget(after(start, 100), LIMITS), None);
        assert_eq!(slow.difficulty(), 20_000);
    }

    #[test]
    fn a_fast_miner_goes_up_by_at_most_four_times() {
        let start = Instant::now();
        let mut vardiff = Vardiff::new(20_000, false, 15, LIMITS, start);

        // Twice the aimed rate: 8 shares in 60 s.
        for _ in 0..8 {
            vardiff.record_share();
        }
        assert_eq!(vardiff.retarget(after(start, 60), LIMITS), Some(40_000));

        // Far faster: clamped to four times.
        let start = after(start, 60);
        for _ in 0..1000 {
            vardiff.record_share();
        }
        assert_eq!(vardiff.retarget(after(start, 60), LIMITS), Some(160_000));
    }

    #[test]
    fn a_silent_miner_comes_down_after_four_minutes_to_the_minimum() {
        let start = Instant::now();
        let mut vardiff = Vardiff::new(80_000, false, 15, LIMITS, start);

        assert_eq!(vardiff.retarget(after(start, 239), LIMITS), None);
        assert_eq!(vardiff.retarget(after(start, 240), LIMITS), Some(20_000));

        let start = after(start, 240);
        assert_eq!(vardiff.retarget(after(start, 240), LIMITS), Some(5_000));

        // Not below the minimum, so nothing more changes.
        let start = after(start, 240);
        assert_eq!(vardiff.retarget(after(start, 240), LIMITS), None);
        assert_eq!(vardiff.difficulty(), 5_000);
    }

    #[test]
    fn small_changes_are_not_made_and_the_network_caps_the_rise() {
        let start = Instant::now();
        let mut vardiff = Vardiff::new(20_000, false, 15, LIMITS, start);

        // 4 shares in 63 s is 5 % slow: not worth a new job.
        for _ in 0..4 {
            vardiff.record_share();
        }
        assert_eq!(vardiff.retarget(after(start, 63), LIMITS), None);
        assert_eq!(vardiff.difficulty(), 20_000);

        // The count started again.
        let start = after(start, 63);
        assert_eq!(vardiff.retarget(after(start, 60), LIMITS), None);

        let low_network = Limits { min: 5_000, network: 30_000 };
        for _ in 0..100 {
            vardiff.record_share();
        }
        assert_eq!(vardiff.retarget(after(start, 61), low_network), Some(30_000));
    }

    #[test]
    fn a_fixed_difficulty_never_changes() {
        let start = Instant::now();
        let mut vardiff = Vardiff::new(50_000, true, 15, LIMITS, start);

        for _ in 0..100 {
            vardiff.record_share();
        }

        assert!(vardiff.is_fixed());
        assert_eq!(vardiff.retarget(after(start, 600), LIMITS), None);
        assert_eq!(vardiff.difficulty(), 50_000);
    }
}
