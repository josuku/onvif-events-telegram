use crate::media_service::MediaService;
pub use api_camera::{TimelapseCameraInput, TimelapseEncodeResult, TimelapseFrameInput};
use app_core::{
    ChatId,
    domain::{
        daily_report::DailyReportRecord,
        timelapse::{TimelapseCameraProgress, TimelapseTodayStatus, next_aligned_capture_slot},
    },
    traits::notifier::Notifier,
};
use async_trait::async_trait;
use chrono::{DateTime, Duration as ChronoDuration, Local, NaiveDate, Utc};
use repository::memory_repository::MemoryRepository;
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::{sync::Mutex, task::JoinSet};
use tracing::{error, info, warn};

const CAPTURE_TIMEOUT_SECS: u64 = 30;

#[async_trait]
pub trait TimelapseEncoder: Send + Sync {
    async fn encode_timelapse(
        &self,
        cameras: &[TimelapseCameraInput],
        output_path: &Path,
        target_duration_per_camera_seconds: u64,
    ) -> anyhow::Result<TimelapseEncodeResult>;
}

pub struct FfmpegTimelapseEncoder;

#[async_trait]
impl TimelapseEncoder for FfmpegTimelapseEncoder {
    async fn encode_timelapse(
        &self,
        cameras: &[TimelapseCameraInput],
        output_path: &Path,
        target_duration_per_camera_seconds: u64,
    ) -> anyhow::Result<TimelapseEncodeResult> {
        api_camera::encode_timelapse_mp4(
            cameras,
            output_path,
            target_duration_per_camera_seconds,
        )
        .await
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelapseCaptureSummary {
    pub timestamp: DateTime<Local>,
    pub attempted: usize,
    pub captured: usize,
    pub failed: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TimelapseRetentionResult {
    pub deleted_videos: usize,
    pub deleted_snapshot_dirs: usize,
}

pub struct TimelapseService {
    repository: Arc<MemoryRepository>,
    media_service: Arc<MediaService>,
    storage_dir: PathBuf,
    encoder: Arc<dyn TimelapseEncoder>,
    date_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl TimelapseService {
    pub fn new(
        repository: Arc<MemoryRepository>,
        media_service: Arc<MediaService>,
        storage_dir: impl Into<PathBuf>,
    ) -> Self {
        Self::with_encoder(
            repository,
            media_service,
            storage_dir,
            Arc::new(FfmpegTimelapseEncoder),
        )
    }

    pub fn with_encoder(
        repository: Arc<MemoryRepository>,
        media_service: Arc<MediaService>,
        storage_dir: impl Into<PathBuf>,
        encoder: Arc<dyn TimelapseEncoder>,
    ) -> Self {
        Self {
            repository,
            media_service,
            storage_dir: storage_dir.into(),
            encoder,
            date_locks: Mutex::new(HashMap::new()),
        }
    }

    pub fn storage_dir(&self) -> &Path {
        &self.storage_dir
    }

    pub fn video_path_for_date(&self, date_str: &str) -> PathBuf {
        self.storage_dir
            .join("videos")
            .join(format!("{date_str}.mp4"))
    }

    pub fn snapshot_dir_for_date(&self, date_str: &str) -> PathBuf {
        self.storage_dir.join("snapshots").join(date_str)
    }

    async fn lock_for_date(&self, date_str: &str) -> Arc<Mutex<()>> {
        let mut locks = self.date_locks.lock().await;
        locks
            .entry(date_str.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }

    pub async fn capture_scheduled_snapshots(&self) -> TimelapseCaptureSummary {
        self.capture_scheduled_snapshots_at(Local::now()).await
    }

    pub async fn capture_scheduled_snapshots_at(
        &self,
        local_now: DateTime<Local>,
    ) -> TimelapseCaptureSummary {
        let cameras: Vec<_> = self
            .repository
            .get_sorted_cameras()
            .await
            .into_iter()
            .filter(|cam| cam.timelapse_enabled)
            .collect();

        let date_str = local_now.format("%Y-%m-%d").to_string();
        let time_str = local_now.format("%H%M%S").to_string();
        let attempted = cameras.len();

        let mut join_set = JoinSet::new();
        for cam in cameras {
            let media_service = self.media_service.clone();
            let cam_dir = self
                .storage_dir
                .join("snapshots")
                .join(&date_str)
                .join(cam.id.to_string());
            let file_name = format!("{time_str}.jpg");
            let tmp_name = format!("{time_str}.jpg.tmp");

            join_set.spawn(async move {
                let bytes = match tokio::time::timeout(
                    Duration::from_secs(CAPTURE_TIMEOUT_SECS),
                    media_service.get_snapshot(cam.id),
                )
                .await
                {
                    Ok(Ok(bytes)) if !bytes.is_empty() => bytes,
                    Ok(Ok(_)) => {
                        warn!(
                            "timelapse capture: empty snapshot returned for camera {} ({})",
                            cam.id, cam.name
                        );
                        return false;
                    }
                    Ok(Err(err)) => {
                        warn!(
                            "timelapse capture: failed for camera {} ({}): {}",
                            cam.id, cam.name, err
                        );
                        return false;
                    }
                    Err(_) => {
                        warn!(
                            "timelapse capture: timed out after {}s for camera {} ({})",
                            CAPTURE_TIMEOUT_SECS, cam.id, cam.name
                        );
                        return false;
                    }
                };

                if let Err(err) = tokio::fs::create_dir_all(&cam_dir).await {
                    warn!(
                        "timelapse capture: failed creating directory {:?} for camera {}: {}",
                        cam_dir, cam.id, err
                    );
                    return false;
                }

                let tmp_path = cam_dir.join(tmp_name);
                let final_path = cam_dir.join(file_name);
                if let Err(err) = tokio::fs::write(&tmp_path, &bytes).await {
                    warn!(
                        "timelapse capture: failed writing temp file {:?} for camera {}: {}",
                        tmp_path, cam.id, err
                    );
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    return false;
                }
                if let Err(err) = tokio::fs::rename(&tmp_path, &final_path).await {
                    warn!(
                        "timelapse capture: failed renaming {:?} -> {:?} for camera {}: {}",
                        tmp_path, final_path, cam.id, err
                    );
                    let _ = tokio::fs::remove_file(&tmp_path).await;
                    return false;
                }

                true
            });
        }

        let mut captured = 0usize;
        while let Some(res) = join_set.join_next().await {
            if matches!(res, Ok(true)) {
                captured += 1;
            }
        }
        let failed = attempted - captured;

        TimelapseCaptureSummary {
            timestamp: local_now,
            attempted,
            captured,
            failed,
        }
    }

    pub async fn generate_timelapse(&self, date: NaiveDate) -> anyhow::Result<Option<DailyReportRecord>> {
        self.generate_timelapse_with_today(date, Local::now().date_naive())
            .await
    }

    pub async fn generate_timelapse_with_today(
        &self,
        date: NaiveDate,
        today: NaiveDate,
    ) -> anyhow::Result<Option<DailyReportRecord>> {
        let date_str = date.format("%Y-%m-%d").to_string();
        let date_lock = self.lock_for_date(&date_str).await;
        let _guard = date_lock.lock().await;

        let cameras = self.repository.get_sorted_cameras().await;
        let date_snap_dir = self.snapshot_dir_for_date(&date_str);

        let mut camera_inputs = Vec::new();
        for cam in cameras.into_iter().filter(|c| c.timelapse_enabled) {
            let cam_dir = date_snap_dir.join(cam.id.to_string());
            let frames = collect_chronological_frames(&cam_dir, &date_str).await?;
            if frames.is_empty() {
                continue;
            }
            camera_inputs.push(TimelapseCameraInput {
                camera_id: cam.id,
                camera_name: cam.name,
                frames,
            });
        }

        if camera_inputs.is_empty() {
            if date < today {
                if tokio::fs::try_exists(&date_snap_dir).await.unwrap_or(false) {
                    let _ = tokio::fs::remove_dir_all(&date_snap_dir).await;
                }
                if let Some(existing) = self.repository.db_store().get_daily_report_record(&date_str)?
                    && let Some(ref existing_path) = existing.timelapse_video_path
                    && tokio::fs::try_exists(existing_path).await.unwrap_or(false)
                {
                    return Ok(Some(existing));
                }
            }
            return Ok(None);
        }

        let target_duration = self
            .repository
            .get_config()
            .await
            .timelapse
            .target_duration_per_camera_seconds;
        let output_path = self.video_path_for_date(&date_str);

        let encoded = self
            .encoder
            .encode_timelapse(&camera_inputs, &output_path, target_duration)
            .await?;

        let video_path_str = encoded.video_path.to_string_lossy().to_string();
        self.repository.db_store().upsert_daily_timelapse_metadata(
            &date_str,
            &video_path_str,
            encoded.camera_count,
            encoded.frame_count,
            encoded.duration_secs,
            encoded.file_size_bytes,
        )?;

        if date < today
            && tokio::fs::try_exists(&date_snap_dir).await.unwrap_or(false)
            && let Err(err) = tokio::fs::remove_dir_all(&date_snap_dir).await
        {
            warn!(
                "Failed cleaning up completed timelapse snapshots {:?}: {}",
                date_snap_dir, err
            );
        }

        let record = self
            .repository
            .db_store()
            .get_daily_report_record(&date_str)?
            .unwrap_or(DailyReportRecord {
                report_date: date_str,
                report_sent_at: None,
                timelapse_video_path: Some(video_path_str),
                camera_count: encoded.camera_count,
                frame_count: encoded.frame_count,
                duration_secs: encoded.duration_secs,
                file_size_bytes: encoded.file_size_bytes,
            });

        Ok(Some(record))
    }

    pub async fn delete_timelapse_video(&self, date_str: &str) -> anyhow::Result<bool> {
        let date_lock = self.lock_for_date(date_str).await;
        let _guard = date_lock.lock().await;

        let db = self.repository.db_store();
        let existing_path = db
            .get_daily_report_record(date_str)?
            .and_then(|r| r.timelapse_video_path)
            .map(PathBuf::from);
        let had_db_video = existing_path.is_some();

        let mut removed_file = false;
        let default_path = self.video_path_for_date(date_str);
        for path in existing_path.into_iter().chain(std::iter::once(default_path)) {
            match tokio::fs::remove_file(&path).await {
                Ok(()) => removed_file = true,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                Err(err) => {
                    warn!("Failed deleting timelapse video {:?}: {}", path, err);
                }
            }
        }

        db.clear_daily_timelapse_metadata(date_str)?;
        Ok(had_db_video || removed_file)
    }

    pub fn list_timelapses(&self) -> anyhow::Result<Vec<DailyReportRecord>> {
        self.repository.db_store().list_daily_timelapses()
    }

    pub async fn get_today_status(&self) -> anyhow::Result<TimelapseTodayStatus> {
        self.get_today_status_at(Local::now()).await
    }

    pub async fn get_today_status_at(
        &self,
        local_now: DateTime<Local>,
    ) -> anyhow::Result<TimelapseTodayStatus> {
        let config = self.repository.get_config().await.timelapse;
        let cameras = self.repository.get_sorted_cameras().await;
        let date_str = local_now.format("%Y-%m-%d").to_string();
        let date_snap_dir = self.snapshot_dir_for_date(&date_str);

        let next_capture_at = if config.enable {
            Some(
                next_aligned_capture_slot(local_now, config.interval_minutes)
                    .with_timezone(&Utc),
            )
        } else {
            None
        };

        let mut progress = Vec::with_capacity(cameras.len());
        let mut total_frames: u32 = 0;
        for cam in cameras {
            let cam_dir = date_snap_dir.join(cam.id.to_string());
            let frame_count = list_sorted_jpeg_files(&cam_dir).await?.len() as u32;
            total_frames = total_frames.saturating_add(frame_count);
            progress.push(TimelapseCameraProgress {
                camera_id: cam.id,
                camera_name: cam.name,
                timelapse_enabled: cam.timelapse_enabled,
                frame_count,
            });
        }

        Ok(TimelapseTodayStatus {
            date: date_str,
            enabled: config.enable,
            interval_minutes: config.interval_minutes,
            next_capture_at,
            total_frames,
            cameras: progress,
        })
    }

    pub async fn get_timelapse_video_path(&self, date_str: &str) -> anyhow::Result<Option<PathBuf>> {
        let Some(record) = self.repository.db_store().get_daily_report_record(date_str)? else {
            return Ok(None);
        };
        let Some(path_str) = record.timelapse_video_path else {
            return Ok(None);
        };
        let path = PathBuf::from(path_str);
        if tokio::fs::try_exists(&path).await.unwrap_or(false) {
            return Ok(Some(path));
        }
        let fallback_path = self.video_path_for_date(date_str);
        if fallback_path != path && tokio::fs::try_exists(&fallback_path).await.unwrap_or(false) {
            return Ok(Some(fallback_path));
        }
        Ok(None)
    }

    /// Splits a generated timelapse MP4 if it exceeds Telegram's 49 MB ceiling,
    /// sends all parts with descriptive captions to `chat_ids`, cleans up any temporary
    /// split part files, and deletes the original MP4 if `retention_days == 0`.
    pub async fn deliver_timelapse_video(
        &self,
        notifier: &dyn Notifier,
        record: &DailyReportRecord,
        chat_ids: &[ChatId],
        retention_days: u64,
    ) -> anyhow::Result<()> {
        let Some(video_path_str) = record.timelapse_video_path.as_deref() else {
            return Ok(());
        };
        let original_path = Path::new(video_path_str);

        let parts = match api_camera::split_video_if_needed(original_path).await {
            Ok(p) => p,
            Err(err) => {
                warn!("Timelapse video split failed, sending original: {}", err);
                vec![original_path.to_path_buf()]
            }
        };

        let total_parts = parts.len();
        for &chat_id in chat_ids {
            for (idx, part_path) in parts.iter().enumerate() {
                let part_str = part_path.to_string_lossy();
                let caption = format_timelapse_caption(record, idx, total_parts);
                if let Err(err) = notifier
                    .send_video_message(&part_str, chat_id, None, Some(&caption))
                    .await
                {
                    error!(
                        "Failed sending timelapse part {}/{} for {} to chat {}: {}",
                        idx + 1,
                        total_parts,
                        record.report_date,
                        chat_id,
                        err
                    );
                }
            }
        }

        if total_parts > 1 {
            for part_path in &parts {
                if part_path != original_path {
                    let _ = tokio::fs::remove_file(part_path).await;
                }
            }
        }

        if retention_days == 0
            && let Err(err) = self.delete_timelapse_video(&record.report_date).await
        {
            warn!(
                "Failed deleting immediate-retention timelapse for {}: {}",
                record.report_date, err
            );
        }

        Ok(())
    }

    pub async fn enforce_retention(&self, retention_days: u64) -> anyhow::Result<TimelapseRetentionResult> {
        self.enforce_retention_at(retention_days, Local::now().date_naive())
            .await
    }

    pub async fn enforce_retention_at(
        &self,
        retention_days: u64,
        today: NaiveDate,
    ) -> anyhow::Result<TimelapseRetentionResult> {
        let days = retention_days.min(365_000) as i64;
        let cutoff = today - ChronoDuration::days(days);
        let mut result = TimelapseRetentionResult::default();

        let records = self.repository.db_store().list_daily_timelapses()?;
        for record in records {
            let Ok(rec_date) = app_core::domain::timelapse::parse_timelapse_date(&record.report_date) else {
                continue;
            };
            if rec_date < cutoff {
                let mut deleted_file = false;
                if let Some(ref path_str) = record.timelapse_video_path {
                    match tokio::fs::remove_file(path_str).await {
                        Ok(()) => deleted_file = true,
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
                        Err(err) => {
                            warn!("Failed deleting expired timelapse {:?}: {}", path_str, err);
                        }
                    }
                }
                if self
                    .repository
                    .db_store()
                    .clear_daily_timelapse_metadata(&record.report_date)?
                    || deleted_file
                {
                    result.deleted_videos += 1;
                }
            }
        }

        let videos_dir = self.storage_dir.join("videos");
        if tokio::fs::try_exists(&videos_dir).await.unwrap_or(false)
            && let Ok(mut entries) = tokio::fs::read_dir(&videos_dir).await
        {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("mp4") {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                if let Ok(file_date) = app_core::domain::timelapse::parse_timelapse_date(stem)
                    && file_date < cutoff
                    && tokio::fs::remove_file(&path).await.is_ok()
                {
                    result.deleted_videos += 1;
                }
            }
        }

        let snapshots_root = self.storage_dir.join("snapshots");
        if tokio::fs::try_exists(&snapshots_root).await.unwrap_or(false)
            && let Ok(mut entries) = tokio::fs::read_dir(&snapshots_root).await
        {
            while let Ok(Some(entry)) = entries.next_entry().await {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if let Ok(dir_date) = app_core::domain::timelapse::parse_timelapse_date(name)
                    && dir_date < today
                    && dir_date < cutoff
                {
                    if let Err(err) = tokio::fs::remove_dir_all(&path).await {
                        warn!(
                            "Failed removing expired timelapse snapshot dir {:?}: {}",
                            path, err
                        );
                    } else {
                        result.deleted_snapshot_dirs += 1;
                    }
                }
            }
        }

        if result.deleted_videos > 0 || result.deleted_snapshot_dirs > 0 {
            info!(
                "Timelapse retention cleanup completed: deleted_videos={} deleted_snapshot_dirs={}",
                result.deleted_videos, result.deleted_snapshot_dirs
            );
        }

        Ok(result)
    }
}

async fn list_sorted_jpeg_files(cam_dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    if !tokio::fs::try_exists(cam_dir).await.unwrap_or(false) {
        return Ok(Vec::new());
    }

    let mut entries = tokio::fs::read_dir(cam_dir).await?;
    let mut files = Vec::new();
    while let Some(entry) = entries.next_entry().await? {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let is_jpg = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"))
            .unwrap_or(false);
        if is_jpg {
            files.push(path);
        }
    }

    files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    Ok(files)
}

async fn collect_chronological_frames(
    cam_dir: &Path,
    date_str: &str,
) -> anyhow::Result<Vec<TimelapseFrameInput>> {
    let files = list_sorted_jpeg_files(cam_dir).await?;

    let frames = files
        .into_iter()
        .map(|path| {
            let timestamp_label = format_frame_timestamp_label(date_str, &path);
            TimelapseFrameInput {
                path,
                timestamp_label,
            }
        })
        .collect();

    Ok(frames)
}

fn format_frame_timestamp_label(date_str: &str, path: &Path) -> String {
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    if stem.len() >= 4 && stem.as_bytes()[..4].iter().all(|b| b.is_ascii_digit()) {
        format!("{date_str} {}:{}", &stem[0..2], &stem[2..4])
    } else {
        date_str.to_string()
    }
}

pub fn format_timelapse_caption(
    record: &DailyReportRecord,
    part_index: usize,
    total_parts: usize,
) -> String {
    let cam_word = if record.camera_count == 1 {
        "camera"
    } else {
        "cameras"
    };
    let frame_word = if record.frame_count == 1 {
        "frame"
    } else {
        "frames"
    };
    let part_suffix = if total_parts > 1 {
        format!(" [Part {}/{}]", part_index + 1, total_parts)
    } else {
        String::new()
    };
    format!(
        "🎞️ Daily Timelapse {}{} ({} {}, {} {}, {:.0}s)",
        record.report_date,
        part_suffix,
        record.camera_count,
        cam_word,
        record.frame_count,
        frame_word,
        record.duration_secs
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use app_core::{
        domain::{
            camera::{
                CameraConnectionData, CameraData, CameraStatus, DeviceInfo, OnvifCameraEvent,
                SnapshotMethod,
            },
            config::{BotConfig, DetectorConfig, TimelapseConfig},
            object::{Object, ObjectClass},
        },
        traits::{object_detector::ObjectDetector, onvif_camera_client::OnvifCameraClient},
    };
    use async_trait::async_trait;
    use chrono::TimeZone;
    use repository::db_store::DbStore;
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::sync::Mutex;

    struct DummyDetector;
    impl ObjectDetector for DummyDetector {
        fn detect(&mut self, _: &[u8], _: f32, _: &[ObjectClass]) -> anyhow::Result<Vec<Object>> {
            Ok(vec![])
        }
    }

    struct MockOnvifCamera {
        api_result: Result<Vec<u8>, String>,
        rtsp_result: Result<Vec<u8>, String>,
        calls: AtomicUsize,
    }

    impl MockOnvifCamera {
        fn new(api_result: Result<Vec<u8>, String>, rtsp_result: Result<Vec<u8>, String>) -> Self {
            Self {
                api_result,
                rtsp_result,
                calls: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait]
    impl OnvifCameraClient for MockOnvifCamera {
        async fn get_snapshot_uri(&self) -> anyhow::Result<String> {
            Ok(String::new())
        }
        async fn get_rtsp_uri(&self) -> anyhow::Result<String> {
            Ok("rtsp://127.0.0.1:554/stream1".to_string())
        }
        async fn get_rtsp_channels(&self) -> anyhow::Result<Vec<(String, String)>> {
            Ok(vec![])
        }
        async fn snapshot(&self) -> anyhow::Result<Vec<u8>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.api_result.clone().map_err(|e| anyhow!(e))
        }
        async fn snapshot_via_rtsp(&self) -> anyhow::Result<Vec<u8>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            self.rtsp_result.clone().map_err(|e| anyhow!(e))
        }
        async fn snapshot_via_rtsp_uri(&self, _: &str) -> anyhow::Result<Vec<u8>> {
            Ok(vec![])
        }
        async fn get_event_message(&self) -> anyhow::Result<Option<OnvifCameraEvent>> {
            Ok(None)
        }
        fn connected(&self) -> bool {
            true
        }
        fn get_connection_data(&self) -> CameraConnectionData {
            CameraConnectionData {
                uri: "http://127.0.0.1/onvif".to_string(),
                username: String::new(),
                password: String::new(),
            }
        }
        async fn create_user_and_fix_snapshot_uri(&self, _: &str, _: &str) -> anyhow::Result<String> {
            Err(anyhow!("unused"))
        }
        async fn unsubscribe(&self) {}
        async fn renew_subscription(&self, _: &str) {}
        async fn get_device_info(&self) -> anyhow::Result<DeviceInfo> {
            Err(anyhow!("unused"))
        }
    }

    fn make_camera(
        id: i64,
        name: &str,
        timelapse_enabled: bool,
        client: Arc<MockOnvifCamera>,
    ) -> CameraData {
        CameraData {
            id,
            name: name.to_string(),
            address: format!("uuid:{id}"),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Api,
            rtsp_uri: Some("rtsp://127.0.0.1:554/stream1".to_string()),
            multi_channel_detection: false,
            timelapse_enabled,
            device_info: None,
            onvif_client: client,
            api_camera_client: None,
            subscriptors: vec![],
            status: CameraStatus {
                last_polling: None,
                last_error: None,
                last_error_notified: false,
                last_notification_by_chat_id: HashMap::new(),
                event_subscription_failures: 0,
                api_snapshot_failures: 0,
            },
        }
    }

    #[tokio::test]
    async fn capture_writes_enabled_cameras_skips_disabled_and_isolates_errors() {
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let repo = Arc::new(MemoryRepository::new(
            BotConfig {
                polling_seconds: 1,
                between_seconds: 600,
                send_errors: false,
                auto_renewal: false,
                recording_clip: 10,
                detector: DetectorConfig {
                    enable: false,
                    min_confidence: 0.5,
                    types: vec![],
                },
                manual_detection: Default::default(),
                events: Default::default(),
                timelapse: TimelapseConfig {
                    enable: true,
                    ..Default::default()
                },
            },
            store,
        ));

        let cam1_client = Arc::new(MockOnvifCamera::new(
            Err("api down".to_string()),
            Err("rtsp down".to_string()),
        ));
        let cam2_client = Arc::new(MockOnvifCamera::new(
            Ok(vec![0xFF, 0xD8, 0xAA, 0xFF, 0xD9]),
            Err("unused".to_string()),
        ));
        let cam3_client = Arc::new(MockOnvifCamera::new(
            Ok(vec![0xFF, 0xD8, 0xBB, 0xFF, 0xD9]),
            Err("unused".to_string()),
        ));
        // Camera 4 tests Api -> Rtsp fallback
        let cam4_client = Arc::new(MockOnvifCamera::new(
            Err("api timeout".to_string()),
            Ok(vec![0xFF, 0xD8, 0xCC, 0xFF, 0xD9]),
        ));

        repo.add_camera(make_camera(1, "BrokenCam", true, cam1_client.clone()))
            .await
            .unwrap();
        repo.add_camera(make_camera(2, "FrontCam", true, cam2_client.clone()))
            .await
            .unwrap();
        repo.add_camera(make_camera(3, "DisabledCam", false, cam3_client.clone()))
            .await
            .unwrap();
        repo.add_camera(make_camera(4, "FallbackCam", true, cam4_client.clone()))
            .await
            .unwrap();

        let media_service = Arc::new(MediaService::new(
            repo.clone(),
            Arc::new(Mutex::new(DummyDetector)),
        ));
        let temp_dir = std::env::temp_dir().join(format!(
            "oet_timelapse_capture_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let service = TimelapseService::new(repo, media_service, &temp_dir);

        let slot = Local.with_ymd_and_hms(2026, 12, 7, 14, 30, 0).unwrap();
        let summary = service.capture_scheduled_snapshots_at(slot).await;

        assert_eq!(summary.attempted, 3);
        assert_eq!(summary.captured, 2);
        assert_eq!(summary.failed, 1);

        // Disabled camera must not be called
        assert_eq!(cam3_client.calls.load(Ordering::SeqCst), 0);

        let cam2_path = temp_dir.join("snapshots/2026-12-07/2/143000.jpg");
        let cam4_path = temp_dir.join("snapshots/2026-12-07/4/143000.jpg");
        let cam1_path = temp_dir.join("snapshots/2026-12-07/1/143000.jpg");
        let cam3_path = temp_dir.join("snapshots/2026-12-07/3/143000.jpg");

        assert_eq!(
            std::fs::read(&cam2_path).unwrap(),
            vec![0xFF, 0xD8, 0xAA, 0xFF, 0xD9]
        );
        assert_eq!(
            std::fs::read(&cam4_path).unwrap(),
            vec![0xFF, 0xD8, 0xCC, 0xFF, 0xD9]
        );
        assert!(!cam1_path.exists());
        assert!(!cam3_path.exists());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    struct MockTimelapseEncoder {
        recorded_calls: Mutex<Vec<(Vec<api_camera::TimelapseCameraInput>, PathBuf, u64)>>,
        delay_ms: u64,
        active_calls: AtomicUsize,
        max_concurrent: AtomicUsize,
    }

    impl MockTimelapseEncoder {
        fn new(delay_ms: u64) -> Self {
            Self {
                recorded_calls: Mutex::new(Vec::new()),
                delay_ms,
                active_calls: AtomicUsize::new(0),
                max_concurrent: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait]
    impl TimelapseEncoder for MockTimelapseEncoder {
        async fn encode_timelapse(
            &self,
            cameras: &[api_camera::TimelapseCameraInput],
            output_path: &Path,
            target_duration_per_camera_seconds: u64,
        ) -> anyhow::Result<api_camera::TimelapseEncodeResult> {
            let current = self.active_calls.fetch_add(1, Ordering::SeqCst) + 1;
            self.max_concurrent.fetch_max(current, Ordering::SeqCst);
            if self.delay_ms > 0 {
                tokio::time::sleep(Duration::from_millis(self.delay_ms)).await;
            }
            self.recorded_calls.lock().await.push((
                cameras.to_vec(),
                output_path.to_path_buf(),
                target_duration_per_camera_seconds,
            ));
            if let Some(parent) = output_path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(output_path, b"fake-mp4-data").await?;
            let frame_count: u32 = cameras.iter().map(|c| c.frames.len() as u32).sum();
            let camera_count = cameras.len() as u32;
            self.active_calls.fetch_sub(1, Ordering::SeqCst);
            Ok(api_camera::TimelapseEncodeResult {
                video_path: output_path.to_path_buf(),
                camera_count,
                frame_count,
                duration_secs: (camera_count as f64) * 10.0,
                file_size_bytes: 13,
            })
        }
    }

    async fn make_service_with_mock_encoder(
        temp_dir: &Path,
        delay_ms: u64,
    ) -> (
        Arc<DbStore>,
        Arc<MemoryRepository>,
        Arc<MockTimelapseEncoder>,
        TimelapseService,
    ) {
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let repo = Arc::new(MemoryRepository::new(
            BotConfig {
                polling_seconds: 1,
                between_seconds: 600,
                send_errors: false,
                auto_renewal: false,
                recording_clip: 10,
                detector: DetectorConfig {
                    enable: false,
                    min_confidence: 0.5,
                    types: vec![],
                },
                manual_detection: Default::default(),
                events: Default::default(),
                timelapse: TimelapseConfig {
                    enable: true,
                    target_duration_per_camera_seconds: 12,
                    ..Default::default()
                },
            },
            store.clone(),
        ));
        let media_service = Arc::new(MediaService::new(
            repo.clone(),
            Arc::new(Mutex::new(DummyDetector)),
        ));
        let encoder = Arc::new(MockTimelapseEncoder::new(delay_ms));
        let service = TimelapseService::with_encoder(repo.clone(), media_service, temp_dir, encoder.clone());
        (store, repo, encoder, service)
    }

    static TEST_DIR_SEQ: AtomicUsize = AtomicUsize::new(0);

    fn unique_test_dir(prefix: &str) -> PathBuf {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "{prefix}_{}_{}_{}",
            std::process::id(),
            seq,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    #[tokio::test]
    async fn generate_timelapse_orders_by_camera_id_skips_empty_and_handles_zero_total_frames() {
        let temp_dir = unique_test_dir("oet_tl_gen_order");
        let (store, repo, encoder, service) = make_service_with_mock_encoder(&temp_dir, 0).await;
        let dummy = Arc::new(MockOnvifCamera::new(Ok(vec![]), Ok(vec![])));
        repo.add_camera(make_camera(5, "Gate", true, dummy.clone()))
            .await
            .unwrap();
        repo.add_camera(make_camera(2, "EmptyCam", true, dummy.clone()))
            .await
            .unwrap();
        repo.add_camera(make_camera(1, "Porch", true, dummy.clone()))
            .await
            .unwrap();
        repo.add_camera(make_camera(3, "Disabled", false, dummy))
            .await
            .unwrap();

        let date = chrono::NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();

        // 0 frames across all cameras returns None without calling encoder
        assert!(
            service
                .generate_timelapse_with_today(date, today)
                .await
                .unwrap()
                .is_none()
        );
        assert!(encoder.recorded_calls.lock().await.is_empty());

        // Populate frames for cam 5, cam 1, and disabled cam 3 (cam 2 stays empty)
        for (cam_id, files) in [
            (5, vec!["120000.jpg", "080000.jpg"]),
            (1, vec!["093000.jpg"]),
            (3, vec!["100000.jpg"]),
        ] {
            let dir = temp_dir.join(format!("snapshots/2026-12-06/{cam_id}"));
            std::fs::create_dir_all(&dir).unwrap();
            for f in files {
                std::fs::write(dir.join(f), b"jpg").unwrap();
            }
        }

        let record = service
            .generate_timelapse_with_today(date, today)
            .await
            .unwrap()
            .expect("expected generated timelapse record");

        assert_eq!(record.report_date, "2026-12-06");
        assert_eq!(record.camera_count, 2);
        assert_eq!(record.frame_count, 3);
        assert_eq!(record.file_size_bytes, 13);

        let calls = encoder.recorded_calls.lock().await;
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].2, 12);
        let input_cams = &calls[0].0;
        assert_eq!(input_cams.len(), 2);
        assert_eq!(input_cams[0].camera_id, 1);
        assert_eq!(input_cams[0].frames[0].timestamp_label, "2026-12-06 09:30");
        assert_eq!(input_cams[1].camera_id, 5);
        // Sorted chronologically by filename
        assert_eq!(input_cams[1].frames[0].timestamp_label, "2026-12-06 08:00");
        assert_eq!(input_cams[1].frames[1].timestamp_label, "2026-12-06 12:00");

        // DB persisted metadata
        let db_rec = store.get_daily_report_record("2026-12-06").unwrap().unwrap();
        assert_eq!(db_rec.frame_count, 3);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn generate_timelapse_cleans_past_snapshots_and_preserves_today_snapshots() {
        let temp_dir = unique_test_dir("oet_tl_gen_cleanup");
        let (_store, repo, _encoder, service) = make_service_with_mock_encoder(&temp_dir, 0).await;
        let dummy = Arc::new(MockOnvifCamera::new(Ok(vec![]), Ok(vec![])));
        repo.add_camera(make_camera(1, "Front", true, dummy))
            .await
            .unwrap();

        let past = chrono::NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();

        let past_dir = temp_dir.join("snapshots/2026-12-06/1");
        let today_dir = temp_dir.join("snapshots/2026-12-07/1");
        std::fs::create_dir_all(&past_dir).unwrap();
        std::fs::create_dir_all(&today_dir).unwrap();
        std::fs::write(past_dir.join("080000.jpg"), b"jpg").unwrap();
        std::fs::write(today_dir.join("090000.jpg"), b"jpg").unwrap();

        service
            .generate_timelapse_with_today(today, today)
            .await
            .unwrap()
            .unwrap();
        assert!(
            today_dir.join("090000.jpg").exists(),
            "today raw snapshots must be preserved"
        );

        service
            .generate_timelapse_with_today(past, today)
            .await
            .unwrap()
            .unwrap();
        assert!(
            !temp_dir.join("snapshots/2026-12-06").exists(),
            "completed past day raw snapshots must be deleted after MP4 build"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn generate_timelapse_serializes_concurrent_builds_per_date() {
        let temp_dir = unique_test_dir("oet_tl_gen_serial");
        let (_store, repo, encoder, service) = make_service_with_mock_encoder(&temp_dir, 50).await;
        let service = Arc::new(service);
        let dummy = Arc::new(MockOnvifCamera::new(Ok(vec![]), Ok(vec![])));
        repo.add_camera(make_camera(1, "Front", true, dummy))
            .await
            .unwrap();

        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let dir = temp_dir.join("snapshots/2026-12-07/1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("090000.jpg"), b"jpg").unwrap();

        let s1 = service.clone();
        let s2 = service.clone();
        let (r1, r2) = tokio::join!(
            s1.generate_timelapse_with_today(today, today),
            s2.generate_timelapse_with_today(today, today),
        );
        assert!(r1.unwrap().is_some());
        assert!(r2.unwrap().is_some());
        assert_eq!(encoder.max_concurrent.load(Ordering::SeqCst), 1);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn enforce_retention_deletes_expired_mp4s_and_orphaned_snapshots_preserving_sent_ledger() {
        let temp_dir = unique_test_dir("oet_tl_retention");
        let (store, _repo, _encoder, service) = make_service_with_mock_encoder(&temp_dir, 0).await;
        let sent_at = chrono::Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 1).unwrap();

        let videos_dir = temp_dir.join("videos");
        std::fs::create_dir_all(&videos_dir).unwrap();

        let old_mp4 = videos_dir.join("2026-12-01.mp4");
        let recent_mp4 = videos_dir.join("2026-12-05.mp4");
        std::fs::write(&old_mp4, b"old").unwrap();
        std::fs::write(&recent_mp4, b"recent").unwrap();

        store.mark_daily_report_sent("2026-12-01", sent_at).unwrap();
        store
            .upsert_daily_timelapse_metadata(
                "2026-12-01",
                &old_mp4.to_string_lossy(),
                1,
                10,
                5.0,
                3,
            )
            .unwrap();
        store
            .upsert_daily_timelapse_metadata(
                "2026-12-05",
                &recent_mp4.to_string_lossy(),
                1,
                10,
                5.0,
                6,
            )
            .unwrap();

        let orphan_old_snap = temp_dir.join("snapshots/2026-12-01/1");
        let today_snap = temp_dir.join("snapshots/2026-12-10/1");
        std::fs::create_dir_all(&orphan_old_snap).unwrap();
        std::fs::create_dir_all(&today_snap).unwrap();

        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        // retention_days = 7 => cutoff = 2026-12-03 -> 2026-12-01 expired, 2026-12-05 kept
        let res = service.enforce_retention_at(7, today).await.unwrap();
        assert_eq!(res.deleted_videos, 1);
        assert_eq!(res.deleted_snapshot_dirs, 1);
        assert!(!old_mp4.exists());
        assert!(recent_mp4.exists());
        assert!(!temp_dir.join("snapshots/2026-12-01").exists());
        assert!(today_snap.exists());

        // Sent-report ledger preserved for 2026-12-01 while video metadata cleared
        assert!(store.is_daily_report_sent("2026-12-01").unwrap());
        let rec = store.get_daily_report_record("2026-12-01").unwrap().unwrap();
        assert_eq!(rec.timelapse_video_path, None);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn today_status_list_video_lookup_and_delete_behave_accurately() {
        let temp_dir = unique_test_dir("oet_tl_status_list");
        let (store, repo, _encoder, service) = make_service_with_mock_encoder(&temp_dir, 0).await;
        let dummy = Arc::new(MockOnvifCamera::new(Ok(vec![]), Ok(vec![])));
        repo.add_camera(make_camera(2, "Backyard", false, dummy.clone()))
            .await
            .unwrap();
        repo.add_camera(make_camera(1, "Porch", true, dummy))
            .await
            .unwrap();

        let now = Local.with_ymd_and_hms(2026, 12, 7, 14, 12, 0).unwrap();
        let cam1_dir = temp_dir.join("snapshots/2026-12-07/1");
        let cam2_dir = temp_dir.join("snapshots/2026-12-07/2");
        std::fs::create_dir_all(&cam1_dir).unwrap();
        std::fs::create_dir_all(&cam2_dir).unwrap();
        std::fs::write(cam1_dir.join("090000.jpg"), b"jpg1").unwrap();
        std::fs::write(cam1_dir.join("093000.jpeg"), b"jpg2").unwrap();
        std::fs::write(cam1_dir.join("ignore.txt"), b"txt").unwrap();
        std::fs::write(cam2_dir.join("100000.jpg"), b"jpg3").unwrap();

        let status = service.get_today_status_at(now).await.unwrap();
        assert_eq!(status.date, "2026-12-07");
        assert!(status.enabled);
        assert_eq!(status.interval_minutes, 30);
        assert_eq!(
            status.next_capture_at,
            Some(
                Local
                    .with_ymd_and_hms(2026, 12, 7, 14, 30, 0)
                    .unwrap()
                    .with_timezone(&chrono::Utc)
            )
        );
        assert_eq!(status.total_frames, 3);
        assert_eq!(status.cameras.len(), 2);
        assert_eq!(status.cameras[0].camera_id, 1);
        assert_eq!(status.cameras[0].frame_count, 2);
        assert!(status.cameras[0].timelapse_enabled);
        assert_eq!(status.cameras[1].camera_id, 2);
        assert_eq!(status.cameras[1].frame_count, 1);
        assert!(!status.cameras[1].timelapse_enabled);

        // When disabled, next_capture_at is None
        let mut cfg = repo.get_config().await;
        cfg.timelapse.enable = false;
        repo.config_timelapse(cfg.timelapse, 0).await;
        let disabled_status = service.get_today_status_at(now).await.unwrap();
        assert!(!disabled_status.enabled);
        assert_eq!(disabled_status.next_capture_at, None);

        // Generate today's video and mark yesterday's report sent without video
        let today = chrono::NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        service
            .generate_timelapse_with_today(today, today)
            .await
            .unwrap()
            .unwrap();
        let sent_at = chrono::Utc.with_ymd_and_hms(2026, 12, 7, 0, 0, 2).unwrap();
        store.mark_daily_report_sent("2026-12-06", sent_at).unwrap();

        let listed = service.list_timelapses().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].report_date, "2026-12-07");

        assert!(service.get_timelapse_video_path("2026-12-07").await.unwrap().is_some());
        assert!(service.get_timelapse_video_path("2026-12-06").await.unwrap().is_none());

        // Deleting a date with only report_sent_at (no video) returns false and keeps sent_at
        assert!(!service.delete_timelapse_video("2026-12-06").await.unwrap());
        assert!(store.is_daily_report_sent("2026-12-06").unwrap());

        // Deleting a generated video removes the file, clears metadata, and returns true
        assert!(service.delete_timelapse_video("2026-12-07").await.unwrap());
        assert!(!service.video_path_for_date("2026-12-07").exists());
        assert!(service.get_timelapse_video_path("2026-12-07").await.unwrap().is_none());
        assert!(!service.delete_timelapse_video("2026-12-07").await.unwrap());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
