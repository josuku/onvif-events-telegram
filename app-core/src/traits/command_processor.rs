use crate::{CameraId, ChatId, MessageId, domain::object::ObjectClass};
use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use thiserror::Error;

#[async_trait]
pub trait CommandProcessor: Send + Sync {
    async fn help_cmd(&self, chat_id: ChatId, help_text: &str) -> anyhow::Result<()>;
    async fn get_cameras_cmd(&self, chat_id: ChatId, extended: bool) -> anyhow::Result<()>;
    async fn set_camera_name_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        camera_name: &str,
    ) -> anyhow::Result<()>;
    async fn subscribe_cmd(&self, chat_id: ChatId, camera_id: CameraId) -> anyhow::Result<()>;
    async fn unsubscribe_cmd(&self, chat_id: ChatId, camera_id: CameraId) -> anyhow::Result<()>;
    async fn get_snapshot_cmd(
        &self,
        chat_id: ChatId,
        camera_id: Option<CameraId>,
    ) -> anyhow::Result<()>;
    async fn config_polling_time_cmd(&self, chat_id: ChatId, seconds: u64) -> anyhow::Result<()>;
    async fn config_between_time_cmd(&self, chat_id: ChatId, seconds: u64) -> anyhow::Result<()>;
    async fn config_send_errors_cmd(
        &self,
        chat_id: ChatId,
        send_errors: bool,
    ) -> anyhow::Result<()>;
    async fn config_auto_renewal_cmd(&self, chat_id: ChatId, enable: bool) -> anyhow::Result<()>;
    async fn config_recording_clip_cmd(&self, chat_id: ChatId, seconds: u64) -> anyhow::Result<()>;
    async fn config_detector_enable_cmd(&self, chat_id: ChatId, enable: bool)
    -> anyhow::Result<()>;
    async fn config_detector_min_confidence_cmd(
        &self,
        chat_id: ChatId,
        confidence: f32,
    ) -> anyhow::Result<()>;
    async fn config_detector_types_cmd(
        &self,
        chat_id: ChatId,
        types: Vec<ObjectClass>,
    ) -> anyhow::Result<()>;
    async fn get_config(&self, chat_id: ChatId);
    async fn reset_config(&self, chat_id: ChatId);
    async fn fix_snapshot_uri_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
    ) -> anyhow::Result<()>;
    async fn set_snapshot_method_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        method: &str,
    ) -> anyhow::Result<()>;
    async fn set_multi_channel_detection_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        enable: bool,
    ) -> anyhow::Result<()>;
    async fn enable_daily_report_cmd(&self, chat_id: ChatId, enable: bool) -> anyhow::Result<()>;
    async fn add_camera_cmd(
        &self,
        chat_id: ChatId,
        uri: &str,
        username: &str,
        password: &str,
    ) -> anyhow::Result<()>;
    async fn delete_camera_cmd(&self, chat_id: ChatId, camera_id: CameraId) -> anyhow::Result<()>;
    async fn set_credentials_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        username: &str,
        password: &str,
    ) -> anyhow::Result<()>;
    async fn download_recording(
        &self,
        chat_id: ChatId,
        message_id: MessageId,
        camera_id: CameraId,
        event_time: DateTime<Utc>,
        clip_seconds: Duration,
    ) -> Result<(), DownloadRecordingError>;
    async fn set_camera_zoom(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        zoom_level: u8,
    ) -> anyhow::Result<()>;
    async fn reboot_camera_cmd(&self, chat_id: ChatId, camera_id: CameraId) -> anyhow::Result<()>;
    async fn get_recording_summary_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        days: Option<u32>,
    ) -> anyhow::Result<()>;
    async fn get_recording_list_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        date: DateTime<Utc>,
        clip_seconds: Option<Duration>,
        page: usize,
    ) -> anyhow::Result<()>;
    async fn download_recording_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        date: DateTime<Utc>,
        clip_seconds: Option<Duration>,
    ) -> anyhow::Result<()>;
    async fn manual_detection_cmd(
        &self,
        chat_id: ChatId,
        camera_id: Option<CameraId>,
    ) -> anyhow::Result<()>;
    async fn config_manual_detection_cmd(
        &self,
        chat_id: ChatId,
        enable: bool,
        interval_seconds: Option<u64>,
        types: Option<Vec<ObjectClass>>,
    ) -> anyhow::Result<()>;
    async fn get_manual_detection_status_cmd(&self, chat_id: ChatId) -> anyhow::Result<()>;
    async fn timelapse_status_cmd(&self, chat_id: ChatId) -> anyhow::Result<()>;
    async fn config_timelapse_cmd(
        &self,
        chat_id: ChatId,
        enable: Option<bool>,
        send_in_daily_report: Option<bool>,
        interval_minutes: Option<u64>,
        target_duration_secs: Option<u64>,
        retention_days: Option<u64>,
    ) -> anyhow::Result<()>;
    async fn set_camera_timelapse_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        enable: bool,
    ) -> anyhow::Result<()>;
    async fn generate_timelapse_cmd(
        &self,
        chat_id: ChatId,
        date: Option<String>,
    ) -> anyhow::Result<()>;
}

#[derive(Error, Debug)]
pub enum DownloadRecordingError {
    #[error("Camera not found")]
    CameraNotFound,
    #[error("Max file size reached")]
    MaxFileSize,
    #[error("No recordings")]
    NoRecordings,
    #[error("No recordings yet")]
    NoRecordingsYet,
    #[error("Recording download not available")]
    RecordingDownloadNotAvailable,
    #[error("Error sending video")]
    ErrorSendingVideo,
    #[error("Other error")]
    Other,
}
