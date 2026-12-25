//! Concurrency helpers shared by the UI and background workers:
//! repaint notification callback, per-device request tracking and refresh scheduling.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Callback used by background workers to wake the egui event loop immediately.
pub type NotifyFn = Arc<dyn Fn() + Send + Sync>;

/// Tracks in-flight requests per device address.
///
/// * Prevents duplicate requests for the same key while one is running or
///   within the retry cooldown window.
/// * Assigns a monotonically increasing generation per request so stale/late
///   results can be rejected after cancellation or a newer request.
/// * Expires hung requests after a timeout so the UI never spins forever.
#[derive(Default, Debug)]
pub struct RequestTracker {
    next_generation: u64,
    in_flight: HashMap<String, (u64, Instant)>,
    last_attempt: HashMap<String, Instant>,
}

impl RequestTracker {
    /// Starts a tracked request for `key`.
    ///
    /// Returns `None` when a request for `key` is already in flight, or when
    /// `force` is false and the last attempt happened within `cooldown`.
    pub fn begin(
        &mut self,
        key: &str,
        now: Instant,
        cooldown: Duration,
        force: bool,
    ) -> Option<u64> {
        if self.in_flight.contains_key(key) {
            return None;
        }
        if !force
            && let Some(last) = self.last_attempt.get(key)
            && now.saturating_duration_since(*last) < cooldown
        {
            return None;
        }

        self.next_generation = self.next_generation.wrapping_add(1);
        let generation = self.next_generation.max(1);
        self.in_flight.insert(key.to_string(), (generation, now));
        self.last_attempt.insert(key.to_string(), now);
        Some(generation)
    }

    /// Accepts a worker result only if it belongs to the currently tracked request.
    pub fn accept(&mut self, key: &str, generation: u64) -> bool {
        match self.in_flight.get(key) {
            Some((current, _)) if *current == generation => {
                self.in_flight.remove(key);
                true
            }
            _ => false,
        }
    }

    /// Cancels a single in-flight request (any late result is then rejected).
    pub fn cancel(&mut self, key: &str) {
        self.in_flight.remove(key);
    }

    /// Cancels every in-flight request (used when the device list is replaced).
    pub fn cancel_all(&mut self) {
        self.in_flight.clear();
    }

    /// Allows an immediate retry for `key` (used by explicit refresh buttons).
    pub fn clear_cooldown(&mut self, key: &str) {
        self.last_attempt.remove(key);
    }

    pub fn is_in_flight(&self, key: &str) -> bool {
        self.in_flight.contains_key(key)
    }

    pub fn in_flight_count(&self) -> usize {
        self.in_flight.len()
    }

    /// Removes and returns requests that have been running longer than `timeout`.
    pub fn expire(&mut self, now: Instant, timeout: Duration) -> Vec<String> {
        let expired: Vec<String> = self
            .in_flight
            .iter()
            .filter(|(_, (_, started))| now.saturating_duration_since(*started) >= timeout)
            .map(|(key, _)| key.clone())
            .collect();
        for key in &expired {
            self.in_flight.remove(key);
        }
        expired
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DueWork {
    pub status: bool,
    pub battery: bool,
}

/// Periodic refresh schedule for device status (5 s) and battery data (60 s).
#[derive(Debug)]
pub struct RefreshSchedule {
    status_interval: Duration,
    battery_interval: Duration,
    next_status: Instant,
    next_battery: Instant,
}

impl RefreshSchedule {
    pub fn new(now: Instant, status_interval: Duration, battery_interval: Duration) -> Self {
        Self {
            status_interval,
            battery_interval,
            next_status: now + status_interval,
            next_battery: now + battery_interval,
        }
    }

    /// Consumes due work at `now`, advancing each periodic deadline past `now`.
    pub fn take_due(&mut self, now: Instant) -> DueWork {
        let mut due = DueWork::default();

        if now >= self.next_status {
            due.status = true;
            while self.next_status <= now {
                self.next_status += self.status_interval;
            }
        }

        if now >= self.next_battery {
            due.battery = true;
            while self.next_battery <= now {
                self.next_battery += self.battery_interval;
            }
        }

        due
    }

    /// How long until the next scheduled refresh (for `request_repaint_after`).
    pub fn next_due_in(&self, now: Instant) -> Duration {
        let status_in = self.next_status.saturating_duration_since(now);
        let battery_in = self.next_battery.saturating_duration_since(now);
        status_in.min(battery_in)
    }

    #[cfg(test)]
    pub fn next_status_deadline(&self) -> Instant {
        self.next_status
    }

    #[cfg(test)]
    pub fn next_battery_deadline(&self) -> Instant {
        self.next_battery
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracker_rejects_duplicate_in_flight_requests() {
        let now = Instant::now();
        let mut tracker = RequestTracker::default();
        let first = tracker.begin("AA:BB", now, Duration::from_secs(5), false);
        assert!(first.is_some());
        let second = tracker.begin(
            "AA:BB",
            now + Duration::from_millis(100),
            Duration::from_secs(5),
            false,
        );
        assert!(second.is_none());
        assert!(tracker.is_in_flight("AA:BB"));
        assert_eq!(tracker.in_flight_count(), 1);
    }

    #[test]
    fn tracker_allows_parallel_requests_for_different_devices() {
        let now = Instant::now();
        let mut tracker = RequestTracker::default();
        assert!(
            tracker
                .begin("A", now, Duration::from_secs(5), false)
                .is_some()
        );
        assert!(
            tracker
                .begin("B", now, Duration::from_secs(5), false)
                .is_some()
        );
        assert_eq!(tracker.in_flight_count(), 2);
    }

    #[test]
    fn tracker_rejects_stale_results_after_new_request() {
        let now = Instant::now();
        let mut tracker = RequestTracker::default();
        let old_generation = tracker
            .begin("A", now, Duration::from_secs(5), true)
            .unwrap();
        tracker.cancel("A");
        let new_generation = tracker
            .begin("A", now, Duration::from_secs(5), true)
            .unwrap();
        assert_ne!(old_generation, new_generation);
        assert!(!tracker.accept("A", old_generation));
        assert!(tracker.is_in_flight("A"));
        assert!(tracker.accept("A", new_generation));
        assert!(!tracker.is_in_flight("A"));
    }

    #[test]
    fn tracker_rejects_results_after_cancel_all() {
        let now = Instant::now();
        let mut tracker = RequestTracker::default();
        let generation = tracker
            .begin("A", now, Duration::from_secs(5), false)
            .unwrap();
        tracker.cancel_all();
        assert!(!tracker.accept("A", generation));
        assert_eq!(tracker.in_flight_count(), 0);
    }

    #[test]
    fn tracker_enforces_cooldown_unless_forced() {
        let now = Instant::now();
        let mut tracker = RequestTracker::default();
        assert!(
            tracker
                .begin("A", now, Duration::from_secs(10), false)
                .is_some()
        );
        assert!(tracker.accept("A", 1));
        assert!(
            tracker
                .begin(
                    "A",
                    now + Duration::from_secs(1),
                    Duration::from_secs(10),
                    false
                )
                .is_none()
        );
        assert!(
            tracker
                .begin(
                    "A",
                    now + Duration::from_secs(1),
                    Duration::from_secs(10),
                    true
                )
                .is_some()
        );
    }

    #[test]
    fn tracker_expires_hung_requests_and_allows_retry_after_timeout() {
        let now = Instant::now();
        let mut tracker = RequestTracker::default();
        let generation = tracker
            .begin("A", now, Duration::from_secs(5), false)
            .unwrap();
        assert!(
            tracker
                .expire(now + Duration::from_secs(10), Duration::from_secs(15))
                .is_empty()
        );
        let expired = tracker.expire(now + Duration::from_secs(16), Duration::from_secs(15));
        assert_eq!(expired, vec!["A".to_string()]);
        assert!(!tracker.is_in_flight("A"));
        // Late result from the expired request is rejected.
        assert!(!tracker.accept("A", generation));
    }

    #[test]
    fn schedule_triggers_status_every_five_seconds_and_battery_every_sixty() {
        let start = Instant::now();
        let mut schedule =
            RefreshSchedule::new(start, Duration::from_secs(5), Duration::from_secs(60));

        assert_eq!(schedule.take_due(start), DueWork::default());
        assert_eq!(schedule.next_due_in(start), Duration::from_secs(5));

        let at_5 = schedule.take_due(start + Duration::from_secs(5));
        assert!(at_5.status);
        assert!(!at_5.battery);

        let at_10 = schedule.take_due(start + Duration::from_secs(10));
        assert!(at_10.status);
        assert!(!at_10.battery);

        let at_60 = schedule.take_due(start + Duration::from_secs(60));
        assert!(at_60.status);
        assert!(at_60.battery);

        // One call after a long idle period consumes only one cycle of each.
        let at_130 = schedule.take_due(start + Duration::from_secs(130));
        assert!(at_130.status);
        assert!(at_130.battery);
        assert!(schedule.next_status_deadline() > start + Duration::from_secs(130));
        assert!(schedule.next_battery_deadline() > start + Duration::from_secs(130));
        assert!(schedule.next_due_in(start + Duration::from_secs(130)) <= Duration::from_secs(5));
    }
}
