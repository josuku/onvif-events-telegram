use crate::{
    CameraId, EventId,
    domain::{
        camera::CameraEventType,
        config::EventRetentionConfig,
        object::{Object, ObjectClass},
    },
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// Persisted camera detection event record stored in SQLite and exposed by services.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct StoredEvent {
    pub id: EventId,
    pub camera_id: CameraId,
    pub camera_name: String,
    pub event_type: CameraEventType,
    pub timestamp: DateTime<Utc>,
    pub snapshot_path: Option<String>,
    pub snapshot_size_bytes: u64,
    pub objects: Vec<Object>,
}

/// New camera detection event payload prior to database insertion.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewStoredEvent {
    pub camera_id: CameraId,
    pub camera_name: String,
    pub event_type: CameraEventType,
    pub timestamp: DateTime<Utc>,
    pub snapshot_path: Option<String>,
    pub snapshot_size_bytes: u64,
    pub objects: Vec<Object>,
}

/// Paginated slice of stored events returned by repository and service queries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct EventPage {
    pub events: Vec<StoredEvent>,
    pub total: u64,
    pub page: u32,
    pub limit: u32,
}

/// Aggregated event history storage statistics and active retention policy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct EventStats {
    pub total_events: u64,
    pub total_snapshot_bytes: u64,
    pub snapshots_count: u64,
    pub retention: EventRetentionConfig,
}

/// Summary of a retention or manual purge execution.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct PurgeResult {
    pub deleted_events: u64,
    pub deleted_snapshots: u64,
    pub freed_bytes: u64,
}

/// Optional query filters for persisted camera event history.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct EventFilter {
    pub from: Option<DateTime<Utc>>,
    pub to: Option<DateTime<Utc>>,
    pub camera_id: Option<CameraId>,
    pub event_type: Option<CameraEventType>,
    pub object_class: Option<ObjectClass>,
}

#[cfg(test)]
mod tests {
    use crate::domain::{
        camera::CameraEventType,
        event::{EventFilter, StoredEvent},
        object::{BoundingBox, Object, ObjectClass},
    };
    use chrono::{TimeZone, Utc};

    #[test]
    fn test_event_filter_defaults_to_none_and_round_trips() {
        let empty = EventFilter::default();
        assert_eq!(empty.from, None);
        assert_eq!(empty.to, None);
        assert_eq!(empty.camera_id, None);
        assert_eq!(empty.event_type, None);
        assert_eq!(empty.object_class, None);

        let from = Utc.with_ymd_and_hms(2026, 12, 3, 8, 0, 0).unwrap();
        let to = Utc.with_ymd_and_hms(2026, 12, 3, 18, 0, 0).unwrap();
        let populated = EventFilter {
            from: Some(from),
            to: Some(to),
            camera_id: Some(7),
            event_type: Some(CameraEventType::ManualDetection),
            object_class: Some(ObjectClass::Person),
        };

        let json = serde_json::to_string(&populated).expect("EventFilter should serialize");
        let parsed: EventFilter =
            serde_json::from_str(&json).expect("EventFilter should deserialize");
        assert_eq!(parsed, populated);
    }

    #[test]
    fn test_stored_event_round_trips_with_objects_and_event_type() {
        let ts = Utc.with_ymd_and_hms(2026, 12, 3, 20, 15, 27).unwrap();
        let event = StoredEvent {
            id: 42,
            camera_id: 7,
            camera_name: "Front [CH2]".to_string(),
            event_type: CameraEventType::ManualDetection,
            timestamp: ts,
            snapshot_path: Some("2026-12-03/7_1.jpg".to_string()),
            snapshot_size_bytes: 12345,
            objects: vec![Object {
                class: ObjectClass::Person,
                confidence: 0.91,
                bbox: BoundingBox {
                    x1: 10.0,
                    y1: 20.0,
                    x2: 110.0,
                    y2: 220.0,
                },
            }],
        };

        let json = serde_json::to_string(&event).expect("StoredEvent should serialize");
        let parsed: StoredEvent =
            serde_json::from_str(&json).expect("StoredEvent should deserialize");
        assert_eq!(parsed, event);
        assert_eq!(
            "manual_detection".parse::<CameraEventType>().unwrap(),
            CameraEventType::ManualDetection
        );
        assert_eq!(
            "Manual Detection".parse::<CameraEventType>().unwrap(),
            CameraEventType::ManualDetection
        );
        assert_eq!(CameraEventType::Motion.as_str(), "motion");
        assert_eq!(CameraEventType::Tamper.as_str(), "tamper");
        assert_eq!(
            CameraEventType::ManualDetection.as_str(),
            "manual_detection"
        );
    }
}
