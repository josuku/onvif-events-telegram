use crate::{
    CameraId, ChatId,
    domain::object::Object,
    traits::{api_camera_client::ApiCameraClient, onvif_camera_client::OnvifCameraClient},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, fmt, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotMethod {
    Api,
    Rtsp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SnapshotSource {
    Api,
    Rtsp,
    RtspFallback,
}

impl fmt::Display for SnapshotMethod {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            SnapshotMethod::Api => write!(f, "api"),
            SnapshotMethod::Rtsp => write!(f, "rtsp"),
        }
    }
}

impl std::str::FromStr for SnapshotMethod {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "api" => Ok(SnapshotMethod::Api),
            "rtsp" => Ok(SnapshotMethod::Rtsp),
            other => Err(format!(
                "unknown snapshot method: {other} (expected api|rtsp)"
            )),
        }
    }
}

#[derive(Clone, Debug, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
#[serde(rename_all = "snake_case")]
pub enum CameraEventType {
    Motion,
    Tamper,
    ManualDetection,
}

impl CameraEventType {
    pub fn as_str(&self) -> &'static str {
        match self {
            CameraEventType::Motion => "motion",
            CameraEventType::Tamper => "tamper",
            CameraEventType::ManualDetection => "manual_detection",
        }
    }

    pub fn bypasses_notification_throttle(&self) -> bool {
        matches!(self, CameraEventType::Tamper)
    }
}

impl std::str::FromStr for CameraEventType {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "motion" => Ok(CameraEventType::Motion),
            "tamper" => Ok(CameraEventType::Tamper),
            "manual_detection" | "manual detection" => Ok(CameraEventType::ManualDetection),
            other => Err(format!("unknown camera event type: {other}")),
        }
    }
}

impl fmt::Display for CameraEventType {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            CameraEventType::Motion => write!(f, "Motion"),
            CameraEventType::Tamper => write!(f, "Tamper"),
            CameraEventType::ManualDetection => write!(f, "Manual Detection"),
        }
    }
}

pub struct OnvifCameraEvent {
    pub r#type: CameraEventType,
    pub timestamp: DateTime<Utc>,
}

#[derive(Clone)]
pub struct CameraEvent {
    pub r#type: CameraEventType,
    pub timestamp: DateTime<Utc>,
    pub camera: CameraData,
    pub snapshot: Vec<u8>, // TODO try with Arc<Vec<u8>> less memory
    pub objects: Vec<Object>,
    pub bypass_notification_throttle: bool,
}

impl CameraEvent {
    pub fn should_bypass_notification_throttle(&self) -> bool {
        self.bypass_notification_throttle || self.r#type.bypasses_notification_throttle()
    }
}

#[derive(Clone, PartialEq)]
pub struct CameraConnectionData {
    pub uri: String,
    pub username: String,
    pub password: String,
}

#[derive(Clone)]
pub struct CameraData {
    pub id: CameraId,
    pub name: String,
    pub address: String,
    pub snapshot_uri: Option<String>,
    pub snapshot_method: SnapshotMethod,
    pub rtsp_uri: Option<String>,
    pub multi_channel_detection: bool, // only works with rtsp snapshot
    pub timelapse_enabled: bool,
    pub device_info: Option<DeviceInfo>,
    pub onvif_client: Arc<dyn OnvifCameraClient>,
    pub api_camera_client: Option<Arc<dyn ApiCameraClient>>,
    pub subscriptors: Vec<ChatId>,
    pub status: CameraStatus,
}

impl CameraData {
    pub fn display_short(&self) -> String {
        let conn_data = self.onvif_client.get_connection_data();
        let credentials = if !conn_data.username.is_empty() && !conn_data.password.is_empty() {
            format!("yes ({})", conn_data.username)
        } else {
            "no".to_string()
        };
        format!(
            r#"Camera id:{}
- Name: {}
- Uri: {:?}
- Credentials: {}
- Multi-channel detection: {}
- Timelapse enabled: {}
- Subscriptors: {}"#,
            self.id,
            self.name,
            conn_data.uri,
            credentials,
            self.multi_channel_detection,
            self.timelapse_enabled,
            self.subscriptors.len(),
        )
    }

    pub async fn display_full(&self) -> String {
        let conn_data = self.onvif_client.get_connection_data();
        let credentials = if !conn_data.username.is_empty() && !conn_data.password.is_empty() {
            format!("yes ({})", conn_data.username)
        } else {
            "no".to_string()
        };
        if let Some(device_info) = self.get_device_info().await {
            format!(
                r#"Camera {}
    - Name: {}
    - Uri: {:?}
    - Credentials: {}
    - Subscriptors: {}
    - Manufacturer: {}
    - Model: {}
    - Firmware_version: {}
    - Serial Number: {}
    - Address: {}
    - SnapshotMethod: {}
    - SnapshotUri: {}
    - RtspUri: {}
    - Multi-channel detection: {}
    - Timelapse enabled: {}
    "#,
                self.id,
                self.name,
                conn_data.uri,
                credentials,
                self.subscriptors.len(),
                device_info.manufacturer,
                device_info.model,
                device_info.firmware_version,
                device_info.serial_number,
                self.address,
                self.snapshot_method,
                self.snapshot_uri.as_deref().unwrap_or_default(),
                self.rtsp_uri.as_deref().unwrap_or_default(),
                self.multi_channel_detection,
                self.timelapse_enabled,
            )
        } else {
            format!(
                r#"Camera {}
    - Name: {}
    - Uri: {:?}
    - Credentials: {}
    - Address: {}
    - SnapshotMethod: {}
    - SnapshotUri: {}
    - RtspUri: {}
    - Multi-channel detection: {}
    - Timelapse enabled: {}
    - Subscriptors: {}"#,
                self.id,
                self.name,
                conn_data.uri,
                !conn_data.username.is_empty() && !conn_data.password.is_empty(),
                self.address,
                self.snapshot_method,
                self.snapshot_uri.as_deref().unwrap_or_default(),
                self.rtsp_uri.as_deref().unwrap_or_default(),
                self.multi_channel_detection,
                self.timelapse_enabled,
                self.subscriptors.len(),
            )
        }
    }
}

#[derive(Clone)]
pub struct CameraStatus {
    pub last_polling: Option<DateTime<Utc>>,
    pub last_error: Option<DateTime<Utc>>,
    pub last_error_notified: bool,
    pub last_notification_by_chat_id: HashMap<ChatId, chrono::DateTime<Utc>>,
    pub today_notifications: Vec<DateTime<Utc>>,
    pub event_subscription_failures: u32,
    pub api_snapshot_failures: u32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct Recording {
    pub name: String,
    pub size_mb: f64,
    pub begin: String,
    pub end: String,
}

/// Normalized camera recording interval with canonical UTC timestamps.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct RecordingSegment {
    pub name: String,
    pub begin: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub duration_secs: u64,
    pub size_mb: f64,
}

impl RecordingSegment {
    /// Creates a normalized UTC recording segment, computing `duration_secs` from `end - begin`.
    pub fn new(
        name: impl Into<String>,
        begin: DateTime<Utc>,
        end: DateTime<Utc>,
        size_mb: f64,
    ) -> Self {
        let duration_secs = (end - begin).num_seconds().max(0) as u64;
        Self {
            name: name.into(),
            begin,
            end,
            duration_secs,
            size_mb,
        }
    }

    /// Returns `true` when `timestamp` falls within `[begin, end)` (half-open match).
    pub fn contains(&self, timestamp: DateTime<Utc>) -> bool {
        self.begin <= timestamp && timestamp < self.end
    }

    /// Returns `true` when this segment overlaps the half-open query interval `[from, to)`.
    pub fn intersects(&self, from: DateTime<Utc>, to: DateTime<Utc>) -> bool {
        self.begin < to && self.end > from
    }

    /// Clamps this segment to `[from, to)`, returning `None` if the intersection is empty.
    pub fn clamp_to(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        let clamped_begin = self.begin.max(from);
        let clamped_end = self.end.min(to);
        (clamped_begin < clamped_end).then_some((clamped_begin, clamped_end))
    }
}

/// Result of downloading a raw vendor recording file for playback or clipping.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawRecordingDownload {
    /// Filesystem path to the downloaded raw file.
    pub file_path: String,
    /// `true` when the raw file covers the entire `RecordingSegment` (Dahua `.dav`,
    /// Hikvision ISAPI raw `.mp4`) and can be cached/sliced locally; `false` when it
    /// covers only the requested bounded `[window_start, window_end]` slice (XMeye `.h265x`).
    pub covers_full_segment: bool,
    /// Optional FFmpeg input demuxer format hint (e.g. `"hevc"` for XMeye raw `.h265x`).
    pub input_format: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct RecordingSummary {
    pub total_files: usize,
    pub total_size_mb: f64,
    pub first_begin: Option<String>,
    pub last_end: Option<String>,
}

#[derive(Clone)]
pub struct DeviceInfo {
    pub manufacturer: String,
    pub model: String,
    pub firmware_version: String,
    pub serial_number: String,
}

impl CameraData {
    pub fn host(&self) -> String {
        self.onvif_client.get_connection_data().uri
    }

    pub fn username(&self) -> String {
        self.onvif_client.get_connection_data().username
    }

    pub fn password(&self) -> String {
        self.onvif_client.get_connection_data().password
    }

    /// Captures a snapshot and reports which transport produced it.
    pub async fn get_snapshot_with_source(&self) -> anyhow::Result<(Vec<u8>, SnapshotSource)> {
        match self.snapshot_method {
            SnapshotMethod::Rtsp => self
                .onvif_client
                .snapshot_via_rtsp()
                .await
                .map(|bytes| (bytes, SnapshotSource::Rtsp)),
            SnapshotMethod::Api => match self.onvif_client.snapshot().await {
                Ok(bytes) => Ok((bytes, SnapshotSource::Api)),
                Err(err) => {
                    tracing::warn!(
                        "snapshot via api failed for camera {} ({}), falling back to rtsp",
                        self.id,
                        err
                    );
                    self.onvif_client
                        .snapshot_via_rtsp()
                        .await
                        .map(|bytes| (bytes, SnapshotSource::RtspFallback))
                }
            },
        }
    }

    pub async fn get_snapshot(&self) -> anyhow::Result<Vec<u8>> {
        self.get_snapshot_with_source()
            .await
            .map(|(bytes, _)| bytes)
    }

    // Captures a snapshot from every rtsp channel the camera exposes sequentially
    pub async fn get_snapshots_all_channels(&self) -> anyhow::Result<Vec<(String, Vec<u8>)>> {
        let channels = self.onvif_client.get_rtsp_channels().await?;
        let multi_channel = channels.len() > 1;

        let mut snapshots = Vec::new();
        for (label, uri) in channels {
            match self.onvif_client.snapshot_via_rtsp_uri(&uri).await {
                Ok(bytes) => snapshots.push((label, bytes)),
                Err(err) => tracing::warn!(
                    "cannot capture snapshot for channel '{}' of camera {} ({}): {}",
                    label,
                    self.id,
                    self.name,
                    err
                ),
            }
            if multi_channel {
                tokio::time::sleep(std::time::Duration::from_millis(400)).await;
            }
        }

        if snapshots.is_empty() {
            anyhow::bail!(
                "cannot capture any channel snapshot for camera {} ({})",
                self.id,
                self.name
            );
        }

        Ok(snapshots)
    }

    pub async fn get_device_info(&self) -> Option<DeviceInfo> {
        if let Some(device_info) = &self.device_info {
            return Some(device_info.clone());
        }

        match self.onvif_client.get_device_info().await {
            Ok(info) => Some(info),
            Err(err) => {
                tracing::error!("Error getting device info. {}", err);
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};

    #[test]
    fn recording_segment_computes_duration_and_bounds_semantics() {
        let begin = Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap();
        let end = Utc.with_ymd_and_hms(2026, 12, 4, 10, 15, 30).unwrap();
        let seg = RecordingSegment::new("/mnt/sd/clip.dav", begin, end, 42.5);

        assert_eq!(seg.name, "/mnt/sd/clip.dav");
        assert_eq!(seg.begin, begin);
        assert_eq!(seg.end, end);
        assert_eq!(seg.duration_secs, 930);
        assert!((seg.size_mb - 42.5).abs() < f64::EPSILON);

        // Half-open [begin, end) containment
        assert!(seg.contains(begin));
        assert!(seg.contains(begin + Duration::seconds(1)));
        assert!(!seg.contains(end));
        assert!(!seg.contains(begin - Duration::seconds(1)));

        // Intersection checks
        assert!(seg.intersects(begin - Duration::minutes(5), begin + Duration::seconds(1)));
        assert!(seg.intersects(end - Duration::seconds(1), end + Duration::minutes(5)));
        assert!(!seg.intersects(begin - Duration::minutes(5), begin));
        assert!(!seg.intersects(end, end + Duration::minutes(5)));

        // Clamping to a narrower window
        let win_start = begin - Duration::minutes(2);
        let win_end = begin + Duration::minutes(5);
        assert_eq!(seg.clamp_to(win_start, win_end), Some((begin, win_end)));
        assert_eq!(seg.clamp_to(end, end + Duration::minutes(1)), None);
    }

    #[test]
    fn recording_segment_clamps_negative_duration_to_zero() {
        let t = Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap();
        let seg = RecordingSegment::new("bad", t, t - Duration::seconds(10), 0.0);
        assert_eq!(seg.duration_secs, 0);
        assert!(!seg.contains(t));
    }

    #[test]
    fn recording_segment_serializes_utc_rfc3339() {
        let begin = Utc.with_ymd_and_hms(2026, 12, 4, 8, 0, 0).unwrap();
        let end = Utc.with_ymd_and_hms(2026, 12, 4, 8, 5, 0).unwrap();
        let seg = RecordingSegment::new("seg1", begin, end, 12.0);
        let json = serde_json::to_value(&seg).unwrap();
        assert_eq!(json["begin"], "2026-12-04T08:00:00Z");
        assert_eq!(json["end"], "2026-12-04T08:05:00Z");
        assert_eq!(json["duration_secs"], 300);
    }

    struct DummyOnvifClient;

    #[async_trait::async_trait]
    impl OnvifCameraClient for DummyOnvifClient {
        async fn get_snapshot_uri(&self) -> anyhow::Result<String> {
            unimplemented!()
        }
        async fn get_rtsp_uri(&self) -> anyhow::Result<String> {
            unimplemented!()
        }
        async fn get_rtsp_channels(&self) -> anyhow::Result<Vec<(String, String)>> {
            unimplemented!()
        }
        async fn snapshot(&self) -> anyhow::Result<Vec<u8>> {
            unimplemented!()
        }
        async fn snapshot_via_rtsp(&self) -> anyhow::Result<Vec<u8>> {
            unimplemented!()
        }
        async fn snapshot_via_rtsp_uri(&self, _rtsp_uri: &str) -> anyhow::Result<Vec<u8>> {
            unimplemented!()
        }
        async fn get_event_message(&self) -> anyhow::Result<Option<OnvifCameraEvent>> {
            unimplemented!()
        }
        fn connected(&self) -> bool {
            true
        }
        fn get_connection_data(&self) -> CameraConnectionData {
            CameraConnectionData {
                uri: "http://127.0.0.1".to_string(),
                username: String::new(),
                password: String::new(),
            }
        }
        async fn create_user_and_fix_snapshot_uri(
            &self,
            _camera_uri: &str,
            _orig_snapshot_uri: &str,
        ) -> anyhow::Result<String> {
            unimplemented!()
        }
        async fn unsubscribe(&self) {}
        async fn renew_subscription(&self, _termination_time: &str) {}
        async fn get_device_info(&self) -> anyhow::Result<DeviceInfo> {
            unimplemented!()
        }
    }

    fn make_camera_event(
        event_type: CameraEventType,
        bypass_notification_throttle: bool,
    ) -> CameraEvent {
        CameraEvent {
            r#type: event_type,
            timestamp: Utc::now(),
            camera: CameraData {
                id: 1,
                name: "Cam".to_string(),
                address: "uuid:1".to_string(),
                snapshot_uri: None,
                snapshot_method: SnapshotMethod::Api,
                rtsp_uri: None,
                multi_channel_detection: false,
                timelapse_enabled: true,
                device_info: None,
                onvif_client: Arc::new(DummyOnvifClient),
                api_camera_client: None,
                subscriptors: vec![123],
                status: CameraStatus {
                    last_polling: None,
                    last_error: None,
                    last_error_notified: false,
                    last_notification_by_chat_id: HashMap::new(),
                    today_notifications: Vec::new(),
                    event_subscription_failures: 0,
                    api_snapshot_failures: 0,
                },
            },
            snapshot: Vec::new(),
            objects: Vec::new(),
            bypass_notification_throttle,
        }
    }

    #[test]
    fn tamper_bypasses_notification_throttle_policy() {
        assert!(CameraEventType::Tamper.bypasses_notification_throttle());
        assert!(!CameraEventType::Motion.bypasses_notification_throttle());
        assert!(!CameraEventType::ManualDetection.bypasses_notification_throttle());

        assert!(make_camera_event(CameraEventType::Tamper, false).should_bypass_notification_throttle());
        assert!(make_camera_event(CameraEventType::Motion, true).should_bypass_notification_throttle());
        assert!(!make_camera_event(CameraEventType::Motion, false).should_bypass_notification_throttle());
        assert!(!make_camera_event(CameraEventType::ManualDetection, false).should_bypass_notification_throttle());
    }
}
