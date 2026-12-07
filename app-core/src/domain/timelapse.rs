use crate::{CameraId, domain::config::TimelapseConfig};
use chrono::{DateTime, Duration, LocalResult, NaiveTime, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};

pub const MIN_FRAME_HOLD_SECS: f64 = 0.05;
pub const MAX_FRAME_HOLD_SECS: f64 = 2.0;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelapseCameraProgress {
    pub camera_id: CameraId,
    pub camera_name: String,
    pub timelapse_enabled: bool,
    pub frame_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TimelapseTodayStatus {
    pub date: String,
    pub enabled: bool,
    pub interval_minutes: u64,
    pub next_capture_at: Option<DateTime<Utc>>,
    pub total_frames: u32,
    pub cameras: Vec<TimelapseCameraProgress>,
}

/// Computes per-frame hold duration in seconds, clamped to `[0.05, 2.0]`,
/// for a camera's target segment duration and captured frame count.
pub fn frame_hold_duration_secs(target_duration_secs: u64, frame_count: usize) -> f64 {
    if frame_count == 0 {
        return 0.0;
    }
    let clamped_target = target_duration_secs.clamp(
        TimelapseConfig::MIN_TARGET_DURATION_SECONDS,
        TimelapseConfig::MAX_TARGET_DURATION_SECONDS,
    ) as f64;
    (clamped_target / frame_count as f64).clamp(MIN_FRAME_HOLD_SECS, MAX_FRAME_HOLD_SECS)
}

/// Computes the next local clock-aligned capture timestamp strictly after `now`.
pub fn next_aligned_capture_slot<Tz: TimeZone>(
    now: DateTime<Tz>,
    interval_minutes: u64,
) -> DateTime<Tz> {
    let clamped_minutes = interval_minutes.clamp(
        TimelapseConfig::MIN_INTERVAL_MINUTES,
        TimelapseConfig::MAX_INTERVAL_MINUTES,
    );
    let interval_secs = (clamped_minutes as u32) * 60;
    let secs_since_midnight = now.num_seconds_from_midnight();
    let next_secs = ((secs_since_midnight / interval_secs) + 1) * interval_secs;

    let (target_date, target_time) = if next_secs >= 86_400 {
        (
            now.date_naive() + Duration::days(1),
            NaiveTime::from_hms_opt(0, 0, 0).expect("valid midnight"),
        )
    } else {
        (
            now.date_naive(),
            NaiveTime::from_num_seconds_from_midnight_opt(next_secs, 0)
                .expect("valid time of day"),
        )
    };

    let tz = now.timezone();
    let mut candidate = target_date.and_time(target_time);
    for _ in 0..180 {
        match tz.from_local_datetime(&candidate) {
            LocalResult::Single(dt) if dt > now => return dt,
            LocalResult::Ambiguous(dt1, dt2) => {
                if dt1 > now {
                    return dt1;
                }
                if dt2 > now {
                    return dt2;
                }
            }
            _ => {}
        }
        candidate += Duration::minutes(1);
    }

    now + Duration::minutes(clamped_minutes as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    fn fixed_dt(year: i32, month: u32, day: u32, h: u32, m: u32, s: u32) -> DateTime<FixedOffset> {
        let tz = FixedOffset::east_opt(3600).unwrap();
        tz.with_ymd_and_hms(year, month, day, h, m, s).unwrap()
    }

    #[test]
    fn next_aligned_capture_slot_aligns_to_30_minute_boundaries() {
        assert_eq!(
            next_aligned_capture_slot(fixed_dt(2026, 12, 7, 10, 0, 0), 30),
            fixed_dt(2026, 12, 7, 10, 30, 0)
        );
        assert_eq!(
            next_aligned_capture_slot(fixed_dt(2026, 12, 7, 10, 7, 12), 30),
            fixed_dt(2026, 12, 7, 10, 30, 0)
        );
        assert_eq!(
            next_aligned_capture_slot(fixed_dt(2026, 12, 7, 10, 30, 0), 30),
            fixed_dt(2026, 12, 7, 11, 0, 0)
        );
        assert_eq!(
            next_aligned_capture_slot(fixed_dt(2026, 12, 7, 10, 59, 59), 30),
            fixed_dt(2026, 12, 7, 11, 0, 0)
        );
    }

    #[test]
    fn next_aligned_capture_slot_aligns_to_15_and_60_minute_boundaries() {
        assert_eq!(
            next_aligned_capture_slot(fixed_dt(2026, 12, 7, 14, 14, 59), 15),
            fixed_dt(2026, 12, 7, 14, 15, 0)
        );
        assert_eq!(
            next_aligned_capture_slot(fixed_dt(2026, 12, 7, 14, 15, 0), 15),
            fixed_dt(2026, 12, 7, 14, 30, 0)
        );
        assert_eq!(
            next_aligned_capture_slot(fixed_dt(2026, 12, 7, 14, 46, 0), 15),
            fixed_dt(2026, 12, 7, 15, 0, 0)
        );
        assert_eq!(
            next_aligned_capture_slot(fixed_dt(2026, 12, 7, 14, 22, 10), 60),
            fixed_dt(2026, 12, 7, 15, 0, 0)
        );
    }

    #[test]
    fn next_aligned_capture_slot_rolls_over_midnight_cleanly() {
        assert_eq!(
            next_aligned_capture_slot(fixed_dt(2026, 12, 7, 23, 45, 10), 30),
            fixed_dt(2026, 12, 8, 0, 0, 0)
        );
        // Non-divisor interval rolls to midnight 00:00:00 of next day
        assert_eq!(
            next_aligned_capture_slot(fixed_dt(2026, 12, 7, 23, 50, 0), 50),
            fixed_dt(2026, 12, 8, 0, 0, 0)
        );
    }

    #[test]
    fn next_aligned_capture_slot_clamps_out_of_range_intervals() {
        assert_eq!(
            next_aligned_capture_slot(fixed_dt(2026, 12, 7, 10, 1, 0), 1),
            fixed_dt(2026, 12, 7, 10, 5, 0)
        );
        assert_eq!(
            next_aligned_capture_slot(fixed_dt(2026, 12, 7, 10, 1, 0), 500),
            fixed_dt(2026, 12, 7, 12, 0, 0)
        );
    }

    #[test]
    fn frame_hold_duration_secs_clamps_within_bounds_and_handles_zero() {
        assert_eq!(frame_hold_duration_secs(10, 0), 0.0);
        assert!((frame_hold_duration_secs(10, 1) - 2.0).abs() < 1e-9);
        assert!((frame_hold_duration_secs(10, 5) - 2.0).abs() < 1e-9);
        assert!((frame_hold_duration_secs(10, 20) - 0.5).abs() < 1e-9);
        assert!((frame_hold_duration_secs(10, 500) - 0.05).abs() < 1e-9);
        assert!((frame_hold_duration_secs(60, 10) - 2.0).abs() < 1e-9);
        assert!((frame_hold_duration_secs(3, 10) - 0.3).abs() < 1e-9);
        assert!((frame_hold_duration_secs(0, 10) - 0.3).abs() < 1e-9);
    }
}
