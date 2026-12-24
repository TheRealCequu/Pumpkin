use std::sync::Mutex;
use std::time::Duration;

use pumpkin_config::PacketLimiterConfig;
use tokio::time::Instant;

/// How long a client may stay over the limit. While it does, its packets wait: after a server that
/// hung, everything it did meanwhile arrives at once.
const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Debug)]
struct LimiterState {
    tokens: f64,
    last_update: Instant,
    /// Since when the client is over the limit.
    over_since: Option<Instant>,
}

/// Token bucket based rate limiter for incoming client packets.
#[derive(Debug)]
pub struct PacketRateLimiter {
    enabled: bool,
    max_rate: f64,
    burst_capacity: f64,
    state: Mutex<LimiterState>,
}

impl PacketRateLimiter {
    #[must_use]
    pub fn new(enabled: bool, max_rate: f64, burst_capacity: f64) -> Self {
        Self {
            enabled,
            max_rate,
            burst_capacity,
            state: Mutex::new(LimiterState {
                tokens: burst_capacity,
                last_update: Instant::now(),
                over_since: None,
            }),
        }
    }

    #[must_use]
    pub fn from_config(config: &PacketLimiterConfig) -> Self {
        Self::new(
            config.enabled,
            config.max_packet_rate,
            config.burst_capacity,
        )
    }

    /// Checks whether an incoming packet is allowed under the rate limit.
    ///
    /// Returns `true` if the packet is within limits, or `false` if the rate limit is exceeded.
    #[must_use]
    pub fn check_packet(&self) -> bool {
        self.take(1.0)
    }

    /// Takes `amount` from the limit, or returns `false` if less is left.
    #[must_use]
    pub fn take(&self, amount: f64) -> bool {
        if !self.enabled || self.max_rate <= 0.0 {
            return true;
        }

        let now = Instant::now();
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let elapsed = now.duration_since(state.last_update).as_secs_f64();
        state.last_update = now;

        state.tokens = (state.tokens + elapsed * self.max_rate).min(self.burst_capacity);

        if state.tokens >= self.burst_capacity / 2.0 {
            state.over_since = None;
        }

        if state.tokens >= amount {
            state.tokens -= amount;
            true
        } else {
            false
        }
    }

    /// Like [`Self::check_packet`], but makes the packet wait until it is allowed.
    ///
    /// Returns `false` if the client is over the limit for longer than [`PATIENCE`].
    pub async fn wait_for_packet(&self) -> bool {
        while !self.check_packet() {
            let wait = {
                let mut state = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let now = state.last_update;
                let over_since = *state.over_since.get_or_insert(now);
                if over_since.elapsed() >= PATIENCE {
                    return false;
                }
                Duration::try_from_secs_f64((1.0 - state.tokens) / self.max_rate)
                    .map_or(PATIENCE, |wait| wait.min(PATIENCE))
            };
            tokio::time::sleep(wait).await;
        }
        true
    }

    #[must_use]
    pub const fn max_rate(&self) -> f64 {
        self.max_rate
    }

    #[must_use]
    pub const fn is_enabled(&self) -> bool {
        self.enabled
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn limiter_allows_packets_within_capacity() {
        let limiter = PacketRateLimiter::new(true, 10.0, 5.0);
        for _ in 0..5 {
            assert!(limiter.check_packet());
        }
        // Burst exhausted
        assert!(!limiter.check_packet());
    }

    #[tokio::test(start_paused = true)]
    async fn what_piled_up_while_the_server_hung_is_let_through() {
        let limiter = PacketRateLimiter::new(true, 500.0, 500.0);
        // 12 seconds of a busy client, and what it sends meanwhile.
        for _ in 0..12 * 90 + 300 {
            assert!(limiter.wait_for_packet().await);
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_client_that_never_stops_is_refused() {
        let limiter = PacketRateLimiter::new(true, 500.0, 500.0);
        let start = Instant::now();
        let mut passed = 0;
        while limiter.wait_for_packet().await {
            passed += 1;
            assert!(passed < 10_000);
        }
        assert!(start.elapsed() < 2 * PATIENCE);
    }

    #[test]
    fn limiter_disabled() {
        let limiter = PacketRateLimiter::new(false, 10.0, 1.0);
        for _ in 0..100 {
            assert!(limiter.check_packet());
        }
    }

    #[test]
    fn limiter_zero_rate() {
        let limiter = PacketRateLimiter::new(true, 0.0, 1.0);
        for _ in 0..100 {
            assert!(limiter.check_packet());
        }
    }
}
