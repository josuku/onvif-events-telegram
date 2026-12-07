use chrono::{DateTime, Local, NaiveDate, NaiveDateTime, TimeZone, Utc};

pub mod auth_routes;
pub mod camera_routes;
pub mod config_routes;
pub mod event_routes;
pub mod media_routes;
pub mod stream_routes;
pub mod timelapse_routes;

pub(crate) fn local_naive_to_utc(naive: NaiveDateTime) -> DateTime<Utc> {
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|dt| dt.with_timezone(&Utc))
        .unwrap_or_else(|| naive.and_utc())
}

pub(crate) fn parse_flexible_datetime(
    raw: &str,
    end_of_unit: bool,
) -> Result<DateTime<Utc>, String> {
    let s = raw.trim();
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        let utc = dt.with_timezone(&Utc);
        // JS Date.toISOString() truncates .999999Z to .999Z; expand end-of-unit .999s to cover sub-ms events.
        if end_of_unit && utc.timestamp_subsec_nanos() == 999_000_000 {
            return Ok(utc.with_nanosecond(999_999_999).unwrap_or(utc));
        }
        return Ok(utc);
    }
    for fmt in ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M:%S"] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(s, fmt) {
            return Ok(local_naive_to_utc(dt));
        }
    }
    for fmt in ["%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M"] {
        if let Ok(dt) = NaiveDateTime::parse_from_str(s, fmt) {
            let adjusted = if end_of_unit {
                dt.date()
                    .and_hms_micro_opt(
                        dt.time().hour(),
                        dt.time().minute(),
                        59,
                        999_999,
                    )
                    .unwrap_or(dt)
            } else {
                dt
            };
            return Ok(local_naive_to_utc(adjusted));
        }
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let naive = if end_of_unit {
            d.and_hms_micro_opt(23, 59, 59, 999_999)
        } else {
            d.and_hms_opt(0, 0, 0)
        };
        if let Some(dt) = naive {
            return Ok(local_naive_to_utc(dt));
        }
    }
    Err(format!(
        "invalid datetime '{s}' (expected RFC3339 or YYYY-MM-DD[THH:MM[:SS]])"
    ))
}

use chrono::Timelike;
