use crate::{
    CameraId,
    domain::{camera::CameraEventType, object::ObjectClass},
};
use chrono::{DateTime, Duration, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Aggregated event and detected-object counts for one camera over a local calendar day.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyCameraEventSummary {
    pub camera_id: CameraId,
    pub total_events: u64,
    pub by_event_type: BTreeMap<CameraEventType, u64>,
    pub by_object_class: Vec<(ObjectClass, u64)>,
}

/// Persisted daily report & timelapse ledger entry keyed by local calendar date (`YYYY-MM-DD`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DailyReportRecord {
    pub report_date: String,
    pub report_sent_at: Option<DateTime<Utc>>,
    pub timelapse_video_path: Option<String>,
    pub camera_count: u32,
    pub frame_count: u32,
    pub duration_secs: f64,
    pub file_size_bytes: u64,
}

/// Computes the half-open UTC window `[start_utc, end_utc)` for a local calendar `date` in `tz`.
pub fn local_day_utc_window<Tz: TimeZone>(
    date: NaiveDate,
    tz: &Tz,
) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let start_local = resolve_day_start(date, tz)?;
    let next_date = date.succ_opt()?;
    let end_local = resolve_day_start(next_date, tz)?;
    Some((start_local.with_timezone(&Utc), end_local.with_timezone(&Utc)))
}

fn resolve_day_start<Tz: TimeZone>(date: NaiveDate, tz: &Tz) -> Option<DateTime<Tz>> {
    let midnight = date.and_hms_opt(0, 0, 0)?;
    if let Some(dt) = tz.from_local_datetime(&midnight).earliest() {
        return Some(dt);
    }
    // Handle rare DST spring-forward transitions occurring right at 00:00 local time.
    for offset_mins in 1..=180 {
        let candidate = midnight + Duration::minutes(offset_mins);
        if let Some(dt) = tz.from_local_datetime(&candidate).earliest() {
            return Some(dt);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    #[test]
    fn local_day_utc_window_converts_positive_and_negative_offsets_to_half_open_utc() {
        let plus_two = FixedOffset::east_opt(2 * 3600).unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        let (start, end) = local_day_utc_window(date, &plus_two).unwrap();
        assert_eq!(
            start,
            Utc.with_ymd_and_hms(2026, 12, 5, 22, 0, 0).unwrap()
        );
        assert_eq!(
            end,
            Utc.with_ymd_and_hms(2026, 12, 6, 22, 0, 0).unwrap()
        );
        assert_eq!(end - start, Duration::hours(24));

        let minus_five = FixedOffset::west_opt(5 * 3600).unwrap();
        let (start_neg, end_neg) = local_day_utc_window(date, &minus_five).unwrap();
        assert_eq!(
            start_neg,
            Utc.with_ymd_and_hms(2026, 12, 6, 5, 0, 0).unwrap()
        );
        assert_eq!(
            end_neg,
            Utc.with_ymd_and_hms(2026, 12, 7, 5, 0, 0).unwrap()
        );
    }

    #[test]
    fn daily_camera_event_summary_and_record_round_trip_serde() {
        let mut by_event_type = BTreeMap::new();
        by_event_type.insert(CameraEventType::Motion, 4);
        by_event_type.insert(CameraEventType::ManualDetection, 2);
        let summary = DailyCameraEventSummary {
            camera_id: 3,
            total_events: 6,
            by_event_type,
            by_object_class: vec![(ObjectClass::Person, 5), (ObjectClass::Car, 1)],
        };
        let json = serde_json::to_string(&summary).unwrap();
        let parsed: DailyCameraEventSummary = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, summary);

        let record = DailyReportRecord {
            report_date: "2026-12-06".to_string(),
            report_sent_at: Some(Utc.with_ymd_and_hms(2026, 12, 7, 0, 0, 2).unwrap()),
            timelapse_video_path: None,
            camera_count: 0,
            frame_count: 0,
            duration_secs: 0.0,
            file_size_bytes: 0,
        };
        let json_rec = serde_json::to_string(&record).unwrap();
        let parsed_rec: DailyReportRecord = serde_json::from_str(&json_rec).unwrap();
        assert_eq!(parsed_rec, record);
    }
}
