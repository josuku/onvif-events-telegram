use app_core::domain::{
    config::CleanupMode,
    daily_report::DailyReportRecord,
    event::StoredEvent,
    object::ObjectClass,
    timelapse::{TimelapseCameraProgress, TimelapseTodayStatus},
};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct CameraResponse {
    pub id: i64,
    pub name: String,
    pub address: String,
    pub uri: String,
    pub has_credentials: bool,
    pub username: String,
    pub snapshot_method: String,
    pub snapshot_uri: Option<String>,
    pub rtsp_uri: Option<String>,
    pub multi_channel_detection: bool,
    pub timelapse_enabled: bool,
    pub subscriptors_count: usize,
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub firmware_version: Option<String>,
    pub serial_number: Option<String>,
}

impl From<app_services::CameraDto> for CameraResponse {
    fn from(dto: app_services::CameraDto) -> Self {
        Self {
            id: dto.id,
            name: dto.name,
            address: dto.address,
            uri: dto.uri,
            has_credentials: dto.has_credentials,
            username: dto.username,
            snapshot_method: dto.snapshot_method,
            snapshot_uri: dto.snapshot_uri,
            rtsp_uri: dto.rtsp_uri,
            multi_channel_detection: dto.multi_channel_detection,
            timelapse_enabled: dto.timelapse_enabled,
            subscriptors_count: dto.subscriptors_count,
            manufacturer: dto.manufacturer,
            model: dto.model,
            firmware_version: dto.firmware_version,
            serial_number: dto.serial_number,
        }
    }
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct AddCameraRequest {
    pub uri: String,
    pub username: String,
    pub password: String,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct SetCameraNameRequest {
    pub name: String,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct SetCredentialsRequest {
    pub username: String,
    pub password: String,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct SetSnapshotMethodRequest {
    pub method: String,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct SetMultiChannelDetectionRequest {
    pub enable: bool,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct SetCameraTimelapseRequest {
    pub enable: bool,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct DetectedObjectResponse {
    pub class: String,
    pub confidence: f32,
    pub x1: f32,
    pub y1: f32,
    pub x2: f32,
    pub y2: f32,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct DetectionResponse {
    pub camera_id: i64,
    pub camera_name: String,
    pub objects: Vec<DetectedObjectResponse>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snapshot_base64: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct UpdateDetectorConfigRequest {
    pub enable: Option<bool>,
    pub min_confidence: Option<f32>,
    pub types: Option<Vec<ObjectClass>>,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct UpdatePollingConfigRequest {
    pub polling_seconds: Option<u64>,
    pub between_seconds: Option<u64>,
    pub send_errors: Option<bool>,
    pub auto_renewal: Option<bool>,
    pub recording_clip: Option<u64>,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct GenericMessageResponse {
    pub success: bool,
    pub message: String,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct UpdateManualDetectionConfigRequest {
    pub enable: bool,
    pub interval_seconds: Option<u64>,
    pub types: Option<Vec<ObjectClass>>,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct UpdateEventsRetentionConfigRequest {
    pub max_storage_mb: Option<u64>,
    pub max_age_days: Option<u64>,
    pub cleanup_mode: Option<CleanupMode>,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct UpdateTimelapseConfigRequest {
    pub enable: Option<bool>,
    pub send_in_daily_report: Option<bool>,
    pub interval_minutes: Option<u64>,
    pub target_duration_per_camera_seconds: Option<u64>,
    pub retention_days: Option<u64>,
}

impl From<UpdateTimelapseConfigRequest> for app_core::domain::config::TimelapseConfigUpdate {
    fn from(req: UpdateTimelapseConfigRequest) -> Self {
        Self {
            enable: req.enable,
            send_in_daily_report: req.send_in_daily_report,
            interval_minutes: req.interval_minutes,
            target_duration_per_camera_seconds: req.target_duration_per_camera_seconds,
            retention_days: req.retention_days,
        }
    }
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone, Default)]
pub struct PurgeEventsRequest {
    #[serde(default)]
    pub all: bool,
}

#[derive(Deserialize, Debug, Clone)]
pub struct RecordingSummaryQuery {
    pub days: Option<i64>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct RecordingListQuery {
    pub date: Option<String>,
    pub clip_seconds: Option<u64>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct RecordingTimelineQuery {
    pub from: Option<String>,
    pub to: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct RecordingPlaybackQuery {
    pub segment_begin: Option<String>,
    pub segment_end: Option<String>,
    pub start: Option<String>,
    pub end: Option<String>,
    pub segment_name: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct RecordingPlaybackPrefetchRequest {
    pub segment_begin: String,
    pub segment_end: String,
    pub start: String,
    pub end: String,
    #[serde(default)]
    pub segment_name: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct RecordingClipQuery {
    pub start: Option<String>,
    pub end: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
pub struct StreamQuery {
    pub quality: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct LoginRequest {
    #[schema(example = "admin")]
    pub username: String,
    #[schema(example = "admin")]
    pub password: String,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct LoginResponse {
    #[schema(example = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9...")]
    pub token: String,
    #[schema(example = "Bearer")]
    pub token_type: String,
    #[schema(example = 86400)]
    pub expires_in: u64,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct CurrentUserResponse {
    pub username: String,
    pub expires_at: usize,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct AuthErrorResponse {
    pub error: String,
    pub message: String,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsClientCommand {
    Play {
        camera_id: app_core::CameraId,
        quality: app_services::StreamQuality,
        #[serde(default)]
        yolo: bool,
    },
    Stop {
        camera_id: app_core::CameraId,
        quality: app_services::StreamQuality,
    },
    StopAll,
    SetYolo {
        camera_id: app_core::CameraId,
        quality: app_services::StreamQuality,
        enabled: bool,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WsDetectedObject {
    pub label: String,
    pub confidence: f32,
    pub bbox: [f32; 4],
}

impl From<app_core::domain::object::Object> for WsDetectedObject {
    fn from(obj: app_core::domain::object::Object) -> Self {
        Self {
            label: obj.class.to_string(),
            confidence: obj.confidence,
            bbox: [obj.bbox.x1, obj.bbox.y1, obj.bbox.x2, obj.bbox.y2],
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum WsServerEvent {
    Status {
        camera_id: app_core::CameraId,
        quality: app_services::StreamQuality,
        state: app_services::StreamStatusState,
        #[serde(skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    Detections {
        camera_id: app_core::CameraId,
        quality: app_services::StreamQuality,
        frame_width: u32,
        frame_height: u32,
        objects: Vec<WsDetectedObject>,
    },
}

impl From<app_services::StreamStatusEvent> for WsServerEvent {
    fn from(event: app_services::StreamStatusEvent) -> Self {
        Self::Status {
            camera_id: event.camera_id,
            quality: event.quality,
            state: event.state,
            message: event.message,
        }
    }
}

#[derive(Deserialize, Debug, Clone, Default)]
pub struct EventsQuery {
    pub page: Option<u32>,
    pub limit: Option<u32>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub camera_id: Option<String>,
    pub event_type: Option<String>,
    pub object_class: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct EventResponse {
    pub id: i64,
    pub camera_id: i64,
    pub camera_name: String,
    pub event_type: String,
    pub timestamp: DateTime<Utc>,
    pub has_snapshot: bool,
    pub snapshot_size_bytes: u64,
    pub objects: Vec<DetectedObjectResponse>,
}

impl From<StoredEvent> for EventResponse {
    fn from(event: StoredEvent) -> Self {
        Self {
            id: event.id,
            camera_id: event.camera_id,
            camera_name: event.camera_name,
            event_type: event.event_type.as_str().to_string(),
            timestamp: event.timestamp,
            has_snapshot: event.snapshot_path.is_some(),
            snapshot_size_bytes: event.snapshot_size_bytes,
            objects: event
                .objects
                .into_iter()
                .map(|obj| DetectedObjectResponse {
                    class: obj.class.to_string(),
                    confidence: obj.confidence,
                    x1: obj.bbox.x1,
                    y1: obj.bbox.y1,
                    x2: obj.bbox.x2,
                    y2: obj.bbox.y2,
                })
                .collect(),
        }
    }
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct EventListResponse {
    pub events: Vec<EventResponse>,
    pub total: u64,
    pub page: u32,
    pub limit: u32,
    pub total_pages: u32,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct DailyTimelapseResponse {
    pub date: String,
    pub camera_count: u32,
    pub frame_count: u32,
    pub duration_secs: f64,
    pub file_size_bytes: u64,
    pub report_sent_at: Option<DateTime<Utc>>,
}

impl From<DailyReportRecord> for DailyTimelapseResponse {
    fn from(record: DailyReportRecord) -> Self {
        Self {
            date: record.report_date,
            camera_count: record.camera_count,
            frame_count: record.frame_count,
            duration_secs: record.duration_secs,
            file_size_bytes: record.file_size_bytes,
            report_sent_at: record.report_sent_at,
        }
    }
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct TimelapseCameraProgressResponse {
    pub camera_id: i64,
    pub camera_name: String,
    pub timelapse_enabled: bool,
    pub frame_count: u32,
}

impl From<TimelapseCameraProgress> for TimelapseCameraProgressResponse {
    fn from(p: TimelapseCameraProgress) -> Self {
        Self {
            camera_id: p.camera_id,
            camera_name: p.camera_name,
            timelapse_enabled: p.timelapse_enabled,
            frame_count: p.frame_count,
        }
    }
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct TimelapseTodayResponse {
    pub date: String,
    pub enabled: bool,
    pub interval_minutes: u64,
    pub next_capture_at: Option<DateTime<Utc>>,
    pub total_frames: u32,
    pub cameras: Vec<TimelapseCameraProgressResponse>,
}

impl From<TimelapseTodayStatus> for TimelapseTodayResponse {
    fn from(status: TimelapseTodayStatus) -> Self {
        Self {
            date: status.date,
            enabled: status.enabled,
            interval_minutes: status.interval_minutes,
            next_capture_at: status.next_capture_at,
            total_frames: status.total_frames,
            cameras: status
                .cameras
                .into_iter()
                .map(TimelapseCameraProgressResponse::from)
                .collect(),
        }
    }
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone, Default)]
pub struct GenerateTimelapseRequest {
    #[serde(default)]
    pub date: Option<String>,
}

#[derive(Serialize, Deserialize, ToSchema, Debug, Clone)]
pub struct GenerateTimelapseResponse {
    pub generated: bool,
    pub date: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timelapse: Option<DailyTimelapseResponse>,
}

#[derive(Deserialize, Debug, Clone, Default)]
pub struct TimelapseVideoQuery {
    pub download: Option<bool>,
}
