use crate::playback_cache::PlaybackCache;
use anyhow::{Context, Result};
use api_camera::{
    dahua_rpc_api_client::DahuaRpcApiCameraClient, dvrip_xmeye_client::DvrIpXmeyeApiCameraClient,
    hikvision_isapi_client::HikvisionIsapiApiCameraClient,
};
use app_core::{
    CameraId,
    domain::{
        camera::{
            CameraData, Recording, RecordingSegment, RecordingSummary, SnapshotMethod,
            SnapshotSource,
        },
        config::RecordingPlaybackConfig,
        object::Object,
    },
    traits::{api_camera_client::ApiCameraClient, object_detector::ObjectDetector},
};
use chrono::{DateTime, Duration, Utc};
use repository::memory_repository::MemoryRepository;
use std::{path::PathBuf, sync::Arc};
use thiserror::Error;
use tokio::sync::Mutex;

pub const MAX_API_SNAPSHOT_FAILURES_BEFORE_RTSP_SWITCH: u32 = 5;
pub const MAX_TIMELINE_SPAN_HOURS: i64 = 48;

/// Typed errors returned by [`MediaService`] timeline/playback operations.
#[derive(Debug, Error)]
pub enum MediaServiceError {
    #[error("{0}")]
    InvalidRange(String),
    #[error("{0}")]
    NotFound(String),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

/// Request parameters for preparing or prefetching a bounded playback window inside a segment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackWindowRequest<'a> {
    pub segment_begin: DateTime<Utc>,
    pub segment_end: DateTime<Utc>,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub segment_name: Option<&'a str>,
}

/// Prepared browser-ready MP4 playback window on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaybackWindowFile {
    pub path: PathBuf,
    pub window_start: DateTime<Utc>,
    pub window_end: DateTime<Utc>,
}

/// Exported single-segment MP4 clip file on disk ready for download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportedClip {
    pub path: PathBuf,
    pub filename: String,
}

pub struct MediaService {
    repository: Arc<MemoryRepository>,
    object_detector: Arc<Mutex<dyn ObjectDetector>>,
    playback_cache: Arc<PlaybackCache>,
}

pub struct DetectionOutcome {
    pub camera_id: CameraId,
    pub camera_name: String,
    pub snapshot: Vec<u8>,
    pub objects: Vec<Object>,
}

impl MediaService {
    pub fn new(
        repository: Arc<MemoryRepository>,
        object_detector: Arc<Mutex<dyn ObjectDetector>>,
    ) -> Self {
        Self::with_playback_config(
            repository,
            object_detector,
            RecordingPlaybackConfig::default(),
        )
    }

    pub fn with_playback_config(
        repository: Arc<MemoryRepository>,
        object_detector: Arc<Mutex<dyn ObjectDetector>>,
        playback_config: RecordingPlaybackConfig,
    ) -> Self {
        let playback_cache = Arc::new(PlaybackCache::new(playback_config));
        Self::with_playback_cache(repository, object_detector, playback_cache)
    }

    pub fn with_playback_cache(
        repository: Arc<MemoryRepository>,
        object_detector: Arc<Mutex<dyn ObjectDetector>>,
        playback_cache: Arc<PlaybackCache>,
    ) -> Self {
        Self {
            repository,
            object_detector,
            playback_cache,
        }
    }

    pub fn playback_config(&self) -> &RecordingPlaybackConfig {
        self.playback_cache.config()
    }

    pub fn playback_cache(&self) -> &Arc<PlaybackCache> {
        &self.playback_cache
    }

    pub async fn get_api_camera_client(
        &self,
        camera_id: CameraId,
    ) -> Result<(CameraData, Arc<dyn ApiCameraClient>)> {
        let mut camera = self
            .repository
            .get_camera(camera_id)
            .await
            .context(format!("Camera with id {} not found", camera_id))?;

        if let Some(ref client) = camera.api_camera_client {
            return Ok((camera.clone(), client.clone()));
        }

        let device_info = camera
            .get_device_info()
            .await
            .context(format!("Cannot get device info for camera {}", camera.name))?;

        let client: Arc<dyn ApiCameraClient> = match device_info.manufacturer.as_str() {
            "Dahua" => Arc::new(DahuaRpcApiCameraClient::new(
                camera.host(),
                camera.username(),
                camera.password(),
            )),
            "H264" => Arc::new(DvrIpXmeyeApiCameraClient::new(
                camera.host(),
                camera.username(),
                camera.password(),
            )),
            "Interlogix" | "TVT" | "Hikvision" => {
                let fake_utc = device_info.model.contains("TVF-1103");
                Arc::new(HikvisionIsapiApiCameraClient::new(
                    camera.host(),
                    camera.username(),
                    camera.password(),
                    fake_utc,
                ))
            }
            manufacturer => {
                anyhow::bail!("Camera API not implemented for manufacturer: {manufacturer}");
            }
        };

        self.repository
            .set_api_camera_client(camera_id, Some(device_info.clone()), Some(client.clone()))
            .await;

        camera.device_info = Some(device_info);
        camera.api_camera_client = Some(client.clone());

        Ok((camera, client))
    }

    pub async fn get_snapshot(&self, camera_id: CameraId) -> Result<Vec<u8>> {
        let camera = self
            .repository
            .get_camera(camera_id)
            .await
            .context(format!("Camera with id {} not found", camera_id))?;

        let (bytes, source) = camera.get_snapshot_with_source().await?;
        match source {
            SnapshotSource::Api => {
                if camera.status.api_snapshot_failures > 0 {
                    self.repository
                        .reset_api_snapshot_failures(camera_id)
                        .await;
                }
            }
            SnapshotSource::RtspFallback => {
                let failures = self
                    .repository
                    .record_api_snapshot_failure(camera_id)
                    .await;
                if failures >= MAX_API_SNAPSHOT_FAILURES_BEFORE_RTSP_SWITCH {
                    tracing::warn!(
                        "camera {} ({}) failed API snapshot {} consecutive times while RTSP fallback succeeded; switching snapshot_method to 'rtsp'",
                        camera.id,
                        camera.name,
                        failures
                    );
                    if let Err(err) = self
                        .repository
                        .update_snapshot_method(camera_id, SnapshotMethod::Rtsp)
                        .await
                    {
                        tracing::error!(
                            "failed to persist snapshot_method='rtsp' for camera {}: {}",
                            camera_id,
                            err
                        );
                    }
                }
            }
            SnapshotSource::Rtsp => {}
        }

        Ok(bytes)
    }

    pub async fn detect_objects(&self, camera_id: CameraId) -> Result<DetectionOutcome> {
        let camera = self
            .repository
            .get_camera(camera_id)
            .await
            .context(format!("Camera with id {} not found", camera_id))?;

        let snapshot = self.get_snapshot(camera_id).await?;
        let config = self.repository.get_config().await;

        let objects = {
            let mut detector = self.object_detector.lock().await;
            match detector.detect(
                &snapshot,
                config.detector.min_confidence,
                &config.detector.types,
            ) {
                Ok(objs) => objs,
                Err(err) => {
                    tracing::error!("error detecting objects in camera {}: {}", camera.name, err);
                    Vec::new()
                }
            }
        };

        Ok(DetectionOutcome {
            camera_id,
            camera_name: camera.name,
            snapshot,
            objects,
        })
    }

    /// Runs non-blocking object detection on an already-decoded JPEG frame.
    /// Returns `None` immediately if the shared `ObjectDetector` mutex is currently held.
    pub async fn try_detect_frame(&self, jpeg_bytes: &[u8]) -> Option<Vec<Object>> {
        let config = self.repository.get_config().await;
        let Ok(mut detector) = self.object_detector.try_lock() else {
            return None;
        };

        match detector.detect(
            jpeg_bytes,
            config.detector.min_confidence,
            &config.detector.types,
        ) {
            Ok(objs) => Some(
                objs.into_iter()
                    .filter(|obj| {
                        obj.confidence >= config.detector.min_confidence
                            && config.detector.types.contains(&obj.class)
                    })
                    .collect(),
            ),
            Err(err) => {
                tracing::debug!("live YOLO detection error: {}", err);
                Some(Vec::new())
            }
        }
    }

    pub async fn get_recording_summary(
        &self,
        camera_id: CameraId,
        days: Option<i64>,
    ) -> Result<RecordingSummary> {
        let (_, api_client) = self.get_api_camera_client(camera_id).await?;

        let now = Utc::now();
        let start_time = days.map(|d| now - Duration::days(d));

        api_client
            .get_recording_summary(start_time, Some(now))
            .await
    }

    pub async fn get_recording_list(
        &self,
        camera_id: CameraId,
        date: DateTime<Utc>,
        clip_seconds: Option<u64>,
    ) -> Result<Vec<Recording>> {
        let (_, api_client) = self.get_api_camera_client(camera_id).await?;

        let clip = if let Some(s) = clip_seconds {
            Duration::seconds(s as i64)
        } else {
            let config = self.repository.get_config().await;
            Duration::seconds(config.recording_clip as i64)
        };

        api_client.get_recording_list(date, clip).await
    }

    pub async fn get_recording_timeline(
        &self,
        camera_id: CameraId,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> std::result::Result<Vec<RecordingSegment>, MediaServiceError> {
        if from >= to {
            return Err(MediaServiceError::InvalidRange(
                "`from` must be earlier than `to`".to_string(),
            ));
        }
        if to - from > Duration::hours(MAX_TIMELINE_SPAN_HOURS) {
            return Err(MediaServiceError::InvalidRange(format!(
                "timeline range cannot exceed {MAX_TIMELINE_SPAN_HOURS} hours"
            )));
        }

        if self.repository.get_camera(camera_id).await.is_none() {
            return Err(MediaServiceError::NotFound(format!(
                "Camera with id {camera_id} not found"
            )));
        }

        let (_, api_client) = self.get_api_camera_client(camera_id).await?;
        let mut segments = api_client.get_recordings_range(from, to).await?;
        segments.retain(|seg| seg.end > seg.begin && seg.intersects(from, to));
        segments.sort_by_key(|seg| seg.begin);
        Ok(segments)
    }

    pub async fn prepare_playback_window(
        &self,
        camera_id: CameraId,
        req: PlaybackWindowRequest<'_>,
    ) -> std::result::Result<PlaybackWindowFile, MediaServiceError> {
        let (win_start, win_end) =
            clamp_playback_window(&req, self.playback_cache.config().window_seconds)?;

        if self.repository.get_camera(camera_id).await.is_none() {
            return Err(MediaServiceError::NotFound(format!(
                "Camera with id {camera_id} not found"
            )));
        }

        let (_, api_client) = self.get_api_camera_client(camera_id).await?;

        let segment = if let Some(name) = req.segment_name.map(str::trim).filter(|s| !s.is_empty()) {
            RecordingSegment::new(name, req.segment_begin, req.segment_end, 0.0)
        } else {
            let candidates = api_client
                .get_recordings_range(req.segment_begin, req.segment_end)
                .await?;
            candidates
                .iter()
                .find(|s| s.begin == req.segment_begin && s.end == req.segment_end)
                .or_else(|| {
                    candidates
                        .iter()
                        .find(|s| s.begin <= win_start && win_end <= s.end)
                })
                .cloned()
                .ok_or_else(|| {
                    MediaServiceError::NotFound(format!(
                        "Recording segment [{}, {}) not found for camera {camera_id}",
                        req.segment_begin, req.segment_end
                    ))
                })?
        };

        let path = self
            .playback_cache
            .get_or_prepare_window(camera_id, &segment, win_start, win_end, &api_client)
            .await?;

        Ok(PlaybackWindowFile {
            path,
            window_start: win_start,
            window_end: win_end,
        })
    }

    /// Validates playback window bounds synchronously and spawns a deduplicated background
    /// warm-up task in [`PlaybackCache`].
    pub async fn prefetch_playback_window(
        self: &Arc<Self>,
        camera_id: CameraId,
        req: PlaybackWindowRequest<'_>,
    ) -> std::result::Result<(DateTime<Utc>, DateTime<Utc>), MediaServiceError> {
        let (win_start, win_end) =
            clamp_playback_window(&req, self.playback_cache.config().window_seconds)?;

        if self.repository.get_camera(camera_id).await.is_none() {
            return Err(MediaServiceError::NotFound(format!(
                "Camera with id {camera_id} not found"
            )));
        }

        let service = Arc::clone(self);
        let segment_begin = req.segment_begin;
        let segment_end = req.segment_end;
        let seg_name = req.segment_name.map(str::to_string);
        tokio::spawn(async move {
            if let Err(err) = service
                .prepare_playback_window(
                    camera_id,
                    PlaybackWindowRequest {
                        segment_begin,
                        segment_end,
                        start: win_start,
                        end: win_end,
                        segment_name: seg_name.as_deref(),
                    },
                )
                .await
            {
                tracing::debug!(
                    "Playback prefetch failed for camera {} [{}, {}): {}",
                    camera_id,
                    win_start,
                    win_end,
                    err
                );
            }
        });

        Ok((win_start, win_end))
    }

    /// Exports a single-segment faststart H.264/AAC MP4 clip for `[start, end]`, capped at
    /// `MAX_DOWNLOAD_SECONDS` (600 s), reusing cached raw segments from `PlaybackCache` when present.
    pub async fn export_recording_clip(
        &self,
        camera_id: CameraId,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> std::result::Result<ExportedClip, MediaServiceError> {
        if start >= end {
            return Err(MediaServiceError::InvalidRange(
                "`start` must be earlier than `end`".to_string(),
            ));
        }
        let max_seconds = api_camera::MAX_DOWNLOAD_SECONDS;
        if end - start > Duration::seconds(max_seconds) {
            return Err(MediaServiceError::InvalidRange(format!(
                "clip duration cannot exceed {max_seconds} seconds"
            )));
        }

        if self.repository.get_camera(camera_id).await.is_none() {
            return Err(MediaServiceError::NotFound(format!(
                "Camera with id {camera_id} not found"
            )));
        }

        let (_, api_client) = self.get_api_camera_client(camera_id).await?;
        let mut candidates = api_client.get_recordings_range(start, end).await?;
        candidates.retain(|seg| seg.end > seg.begin && seg.intersects(start, end));

        if candidates.is_empty() {
            return Err(MediaServiceError::NotFound(format!(
                "No recording found for camera {camera_id} in [{start}, {end})"
            )));
        }

        let segment = candidates
            .into_iter()
            .find(|seg| seg.begin <= start && end <= seg.end)
            .ok_or_else(|| {
                MediaServiceError::InvalidRange(
                    "Clip range must lie within a single continuous recording segment".to_string(),
                )
            })?;

        let path = self
            .playback_cache
            .export_clip_mp4(camera_id, &segment, start, end, &api_client)
            .await?;

        let filename = format!(
            "camera_{}_{}_{}.mp4",
            camera_id,
            start.format("%Y%m%d_%H%M%S"),
            end.format("%Y%m%d_%H%M%S")
        );

        Ok(ExportedClip { path, filename })
    }

    pub async fn download_recording(
        &self,
        camera_id: CameraId,
        date: DateTime<Utc>,
        clip_seconds: Option<u64>,
    ) -> Result<String> {
        let (_, api_client) = self.get_api_camera_client(camera_id).await?;

        let clip = if let Some(s) = clip_seconds {
            Duration::seconds(s as i64)
        } else {
            let config = self.repository.get_config().await;
            Duration::seconds(config.recording_clip as i64)
        };

        let recordings = api_client.get_recordings(date, clip).await?;
        if recordings.is_empty() {
            anyhow::bail!("No recordings found at requested date");
        }
        let target_name = format!("camera_{}_{}.mp4", camera_id, date.format("%Y%m%d_%H%M%S"));
        api_client
            .download_recording(&recordings, date, clip, target_name)
            .await
    }

    pub async fn set_optical_zoom(&self, camera_id: CameraId, zoom_level: u8) -> Result<()> {
        if !(1..=100).contains(&zoom_level) {
            anyhow::bail!("wrong zoom level value. must be between 1-100");
        }

        let (_, api_client) = self.get_api_camera_client(camera_id).await?;
        api_client.set_optical_zoom(zoom_level).await
    }

    pub async fn reboot_camera(&self, camera_id: CameraId) -> Result<(String, String)> {
        let (camera, api_client) = self.get_api_camera_client(camera_id).await?;
        api_client.reboot().await?;
        Ok((
            camera.name.clone(),
            camera.onvif_client.get_connection_data().uri,
        ))
    }
}

/// Validates and clamps a playback request `[start, end]` inside `[segment_begin, segment_end]`
/// capped to `max_window_seconds`.
pub fn clamp_playback_window(
    req: &PlaybackWindowRequest<'_>,
    max_window_seconds: u64,
) -> std::result::Result<(DateTime<Utc>, DateTime<Utc>), MediaServiceError> {
    if req.segment_begin >= req.segment_end {
        return Err(MediaServiceError::InvalidRange(
            "`segment_begin` must be earlier than `segment_end`".to_string(),
        ));
    }
    if req.start >= req.end {
        return Err(MediaServiceError::InvalidRange(
            "`start` must be earlier than `end`".to_string(),
        ));
    }

    let win_start = req.start.max(req.segment_begin);
    let max_secs = max_window_seconds.max(1) as i64;
    let win_end = req
        .end
        .min(req.segment_end)
        .min(win_start + Duration::seconds(max_secs));

    if win_start >= win_end {
        return Err(MediaServiceError::InvalidRange(
            "clamped playback window is empty or outside segment bounds".to_string(),
        ));
    }

    Ok((win_start, win_end))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::anyhow;
    use app_core::{
        domain::{
            camera::{
                CameraConnectionData, CameraStatus, DeviceInfo, OnvifCameraEvent, SnapshotMethod,
            },
            config::{BotConfig, DetectorConfig},
            object::ObjectClass,
        },
        traits::onvif_camera_client::OnvifCameraClient,
    };
    use async_trait::async_trait;
    use repository::db_store::DbStore;
    use std::{
        collections::HashMap,
        sync::atomic::{AtomicBool, AtomicU32, Ordering},
    };

    struct MockOnvifCameraClient {
        conn: CameraConnectionData,
        api_calls: AtomicU32,
        rtsp_calls: AtomicU32,
        api_succeeds: AtomicBool,
        rtsp_succeeds: AtomicBool,
    }

    impl MockOnvifCameraClient {
        fn new(api_succeeds: bool, rtsp_succeeds: bool) -> Self {
            Self {
                conn: CameraConnectionData {
                    uri: "http://127.0.0.1:80/onvif/device_service".to_string(),
                    username: "admin".to_string(),
                    password: "pass".to_string(),
                },
                api_calls: AtomicU32::new(0),
                rtsp_calls: AtomicU32::new(0),
                api_succeeds: AtomicBool::new(api_succeeds),
                rtsp_succeeds: AtomicBool::new(rtsp_succeeds),
            }
        }
    }

    #[async_trait]
    impl OnvifCameraClient for MockOnvifCameraClient {
        async fn get_snapshot_uri(&self) -> Result<String> {
            Ok("http://127.0.0.1/snapshot.jpg".to_string())
        }
        async fn get_rtsp_uri(&self) -> Result<String> {
            Ok("rtsp://127.0.0.1:554/stream1".to_string())
        }
        async fn get_rtsp_channels(&self) -> Result<Vec<(String, String)>> {
            Ok(vec![])
        }
        async fn snapshot(&self) -> Result<Vec<u8>> {
            self.api_calls.fetch_add(1, Ordering::SeqCst);
            if self.api_succeeds.load(Ordering::SeqCst) {
                Ok(vec![1, 2, 3])
            } else {
                Err(anyhow!("HTTP snapshot not supported"))
            }
        }
        async fn snapshot_via_rtsp(&self) -> Result<Vec<u8>> {
            self.rtsp_calls.fetch_add(1, Ordering::SeqCst);
            if self.rtsp_succeeds.load(Ordering::SeqCst) {
                Ok(vec![4, 5, 6])
            } else {
                Err(anyhow!("RTSP snapshot failed"))
            }
        }
        async fn snapshot_via_rtsp_uri(&self, _: &str) -> Result<Vec<u8>> {
            Ok(vec![])
        }
        async fn get_event_message(&self) -> Result<Option<OnvifCameraEvent>> {
            Ok(None)
        }
        fn connected(&self) -> bool {
            true
        }
        fn get_connection_data(&self) -> CameraConnectionData {
            self.conn.clone()
        }
        async fn create_user_and_fix_snapshot_uri(&self, _: &str, _: &str) -> Result<String> {
            Err(anyhow!("not implemented"))
        }
        async fn unsubscribe(&self) {}
        async fn renew_subscription(&self, _: &str) {}
        async fn get_device_info(&self) -> Result<DeviceInfo> {
            Ok(DeviceInfo {
                manufacturer: "Test".to_string(),
                model: "Cam".to_string(),
                firmware_version: "1.0".to_string(),
                serial_number: "123".to_string(),
            })
        }
    }

    struct DummyObjectDetector;

    impl ObjectDetector for DummyObjectDetector {
        fn detect(
            &mut self,
            _image: &[u8],
            _min_confidence: f32,
            _types: &[ObjectClass],
        ) -> Result<Vec<Object>> {
            Ok(vec![])
        }
    }

    async fn setup_media_service(
        api_succeeds: bool,
        rtsp_succeeds: bool,
    ) -> (
        Arc<DbStore>,
        Arc<MemoryRepository>,
        Arc<MockOnvifCameraClient>,
        MediaService,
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
                timelapse: Default::default(),
            },
            store.clone(),
        ));
        let client = Arc::new(MockOnvifCameraClient::new(api_succeeds, rtsp_succeeds));
        repo.add_camera(CameraData {
            id: 0,
            name: "NoSnapshotCam".to_string(),
            address: "127.0.0.1".to_string(),
            snapshot_uri: Some("http://127.0.0.1/snapshot.jpg".to_string()),
            snapshot_method: SnapshotMethod::Api,
            rtsp_uri: Some("rtsp://127.0.0.1:554/stream1".to_string()),
            multi_channel_detection: false,
            timelapse_enabled: true,
            device_info: None,
            onvif_client: client.clone(),
            api_camera_client: None,
            subscriptors: vec![],
            status: CameraStatus {
                last_polling: None,
                last_error: None,
                last_error_notified: false,
                last_notification_by_chat_id: HashMap::new(),
                today_notifications: vec![],
                event_subscription_failures: 0,
                api_snapshot_failures: 0,
            },
        })
        .await
        .unwrap();

        let detector = Arc::new(Mutex::new(DummyObjectDetector));
        let service = MediaService::new(repo.clone(), detector);
        (store, repo, client, service)
    }

    #[tokio::test]
    async fn get_snapshot_switches_to_rtsp_after_five_consecutive_api_failures() {
        let (store, repo, client, media_service) = setup_media_service(false, true).await;

        for _ in 0..5 {
            let bytes = media_service.get_snapshot(1).await.unwrap();
            assert_eq!(bytes, vec![4, 5, 6]);
        }

        assert_eq!(
            repo.get_camera(1).await.unwrap().snapshot_method,
            SnapshotMethod::Rtsp
        );
        let db_cameras = store.get_cameras().unwrap();
        let db_cam = db_cameras.iter().find(|c| c.id == 1).unwrap();
        assert_eq!(db_cam.snapshot_method, "rtsp");

        let bytes = media_service.get_snapshot(1).await.unwrap();
        assert_eq!(bytes, vec![4, 5, 6]);
        assert_eq!(client.api_calls.load(Ordering::SeqCst), 5);
        assert_eq!(client.rtsp_calls.load(Ordering::SeqCst), 6);
    }

    #[tokio::test]
    async fn get_snapshot_resets_failure_counter_on_api_success() {
        let (_store, repo, client, media_service) = setup_media_service(false, true).await;

        for _ in 0..4 {
            assert_eq!(media_service.get_snapshot(1).await.unwrap(), vec![4, 5, 6]);
        }
        assert_eq!(
            repo.get_camera(1).await.unwrap().status.api_snapshot_failures,
            4
        );

        client.api_succeeds.store(true, Ordering::SeqCst);
        assert_eq!(media_service.get_snapshot(1).await.unwrap(), vec![1, 2, 3]);
        assert_eq!(
            repo.get_camera(1).await.unwrap().status.api_snapshot_failures,
            0
        );

        client.api_succeeds.store(false, Ordering::SeqCst);
        for _ in 0..4 {
            assert_eq!(media_service.get_snapshot(1).await.unwrap(), vec![4, 5, 6]);
        }
        let cam = repo.get_camera(1).await.unwrap();
        assert_eq!(cam.snapshot_method, SnapshotMethod::Api);
        assert_eq!(cam.status.api_snapshot_failures, 4);
    }

    #[tokio::test]
    async fn get_snapshot_does_not_switch_when_rtsp_fallback_also_fails() {
        let (_store, repo, _client, media_service) = setup_media_service(false, false).await;

        for _ in 0..5 {
            assert!(media_service.get_snapshot(1).await.is_err());
        }

        let cam = repo.get_camera(1).await.unwrap();
        assert_eq!(cam.snapshot_method, SnapshotMethod::Api);
        assert_eq!(cam.status.api_snapshot_failures, 0);
    }

    #[tokio::test]
    async fn update_snapshot_method_back_to_api_resets_failure_counter() {
        let (_store, repo, _client, media_service) = setup_media_service(false, true).await;

        for _ in 0..4 {
            assert_eq!(media_service.get_snapshot(1).await.unwrap(), vec![4, 5, 6]);
        }
        assert_eq!(
            repo.get_camera(1).await.unwrap().status.api_snapshot_failures,
            4
        );

        repo.update_snapshot_method(1, SnapshotMethod::Api)
            .await
            .unwrap();
        assert_eq!(
            repo.get_camera(1).await.unwrap().status.api_snapshot_failures,
            0
        );

        for _ in 0..4 {
            assert_eq!(media_service.get_snapshot(1).await.unwrap(), vec![4, 5, 6]);
        }
        assert_eq!(
            repo.get_camera(1).await.unwrap().snapshot_method,
            SnapshotMethod::Api
        );

        assert_eq!(media_service.get_snapshot(1).await.unwrap(), vec![4, 5, 6]);
        assert_eq!(
            repo.get_camera(1).await.unwrap().snapshot_method,
            SnapshotMethod::Rtsp
        );
    }

    struct MockApiCameraClient {
        segments: Vec<app_core::domain::camera::RecordingSegment>,
    }

    #[async_trait]
    impl ApiCameraClient for MockApiCameraClient {
        async fn init(&mut self, _: Option<String>, _: Option<String>, _: Option<String>) {}
        async fn get_recordings(
            &self,
            _: DateTime<Utc>,
            _: Duration,
        ) -> Result<Vec<Recording>> {
            Ok(vec![])
        }
        async fn get_recordings_range(
            &self,
            _start: DateTime<Utc>,
            _end: DateTime<Utc>,
        ) -> Result<Vec<app_core::domain::camera::RecordingSegment>> {
            Ok(self.segments.clone())
        }
        async fn get_recording_summary(
            &self,
            _: Option<DateTime<Utc>>,
            _: Option<DateTime<Utc>>,
        ) -> Result<RecordingSummary> {
            Ok(RecordingSummary::default())
        }
        async fn get_recording_list(
            &self,
            _: DateTime<Utc>,
            _: Duration,
        ) -> Result<Vec<Recording>> {
            Ok(vec![])
        }
        async fn download_recording(
            &self,
            _: &[Recording],
            _: DateTime<Utc>,
            _: Duration,
            _: String,
        ) -> Result<String> {
            Err(anyhow!("not used"))
        }
        async fn download_recording_segment_raw(
            &self,
            _: &app_core::domain::camera::RecordingSegment,
            _: DateTime<Utc>,
            _: DateTime<Utc>,
            _: &str,
        ) -> Result<app_core::domain::camera::RawRecordingDownload> {
            Err(anyhow!("not used"))
        }
        async fn set_optical_zoom(&self, _: u8) -> Result<()> {
            Ok(())
        }
        async fn reboot(&self) -> Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn get_recording_timeline_validates_range_and_sorts_intersecting_segments() {
        use app_core::domain::camera::RecordingSegment;
        use chrono::TimeZone;

        let (_store, repo, _client, media_service) = setup_media_service(true, true).await;
        let from = Utc.with_ymd_and_hms(2026, 12, 4, 0, 0, 0).unwrap();
        let to = Utc.with_ymd_and_hms(2026, 12, 5, 0, 0, 0).unwrap();

        let seg_late = RecordingSegment::new(
            "late",
            Utc.with_ymd_and_hms(2026, 12, 4, 15, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 15, 10, 0).unwrap(),
            5.0,
        );
        let seg_early = RecordingSegment::new(
            "early",
            Utc.with_ymd_and_hms(2026, 12, 3, 23, 50, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 0, 5, 0).unwrap(),
            3.0,
        );
        let seg_outside = RecordingSegment::new(
            "outside",
            Utc.with_ymd_and_hms(2026, 12, 5, 0, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 5, 0, 5, 0).unwrap(),
            1.0,
        );

        let mock_api: Arc<dyn ApiCameraClient> = Arc::new(MockApiCameraClient {
            segments: vec![seg_late.clone(), seg_outside, seg_early.clone()],
        });
        repo.set_api_camera_client(1, None, Some(mock_api)).await;

        assert!(matches!(
            media_service.get_recording_timeline(1, to, from).await,
            Err(MediaServiceError::InvalidRange(_))
        ));
        assert!(matches!(
            media_service.get_recording_timeline(1, from, from).await,
            Err(MediaServiceError::InvalidRange(_))
        ));
        assert!(matches!(
            media_service
                .get_recording_timeline(1, from, from + Duration::hours(48) + Duration::seconds(1))
                .await,
            Err(MediaServiceError::InvalidRange(_))
        ));

        let result = media_service
            .get_recording_timeline(1, from, to)
            .await
            .unwrap();
        assert_eq!(result, vec![seg_early, seg_late]);
    }

    #[tokio::test]
    async fn prepare_playback_window_clamps_to_window_seconds_and_validates_bounds() {
        use app_core::domain::{
            camera::{RawRecordingDownload, RecordingSegment},
            config::RecordingPlaybackConfig,
        };
        use chrono::TimeZone;

        struct PlaybackMockApi {
            seg: RecordingSegment,
        }

        #[async_trait]
        impl ApiCameraClient for PlaybackMockApi {
            async fn init(&mut self, _: Option<String>, _: Option<String>, _: Option<String>) {}
            async fn get_recordings(&self, _: DateTime<Utc>, _: Duration) -> Result<Vec<Recording>> {
                Ok(vec![])
            }
            async fn get_recordings_range(
                &self,
                _: DateTime<Utc>,
                _: DateTime<Utc>,
            ) -> Result<Vec<RecordingSegment>> {
                Ok(vec![self.seg.clone()])
            }
            async fn get_recording_summary(
                &self,
                _: Option<DateTime<Utc>>,
                _: Option<DateTime<Utc>>,
            ) -> Result<RecordingSummary> {
                Ok(RecordingSummary::default())
            }
            async fn get_recording_list(
                &self,
                _: DateTime<Utc>,
                _: Duration,
            ) -> Result<Vec<Recording>> {
                Ok(vec![])
            }
            async fn download_recording(
                &self,
                _: &[Recording],
                _: DateTime<Utc>,
                _: Duration,
                _: String,
            ) -> Result<String> {
                Err(anyhow!("unused"))
            }
            async fn download_recording_segment_raw(
                &self,
                _: &RecordingSegment,
                _: DateTime<Utc>,
                _: DateTime<Utc>,
                target_stem: &str,
            ) -> Result<RawRecordingDownload> {
                let p = format!("{target_stem}.dav");
                if let Some(parent) = std::path::Path::new(&p).parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::write(&p, b"RAW").await?;
                Ok(RawRecordingDownload {
                    file_path: p,
                    covers_full_segment: true,
                    input_format: None,
                })
            }
            async fn set_optical_zoom(&self, _: u8) -> Result<()> {
                Ok(())
            }
            async fn reboot(&self) -> Result<()> {
                Ok(())
            }
        }

        struct FakeTranscoder;
        #[async_trait]
        impl crate::playback_cache::MediaTranscoder for FakeTranscoder {
            async fn transcode_to_mp4(
                &self,
                _: &std::path::Path,
                output: &std::path::Path,
                _: Option<&str>,
                _: f64,
                _: f64,
            ) -> Result<()> {
                tokio::fs::write(output, b"FAKE_MP4").await?;
                Ok(())
            }
        }

        let (_store, repo, _client, _base_service) = setup_media_service(true, true).await;
        let seg = RecordingSegment::new(
            "/mnt/sd/seg.dav",
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 20, 0).unwrap(),
            20.0,
        );
        repo.set_api_camera_client(
            1,
            None,
            Some(Arc::new(PlaybackMockApi { seg: seg.clone() })),
        )
        .await;

        let dir = std::env::temp_dir().join(format!("oet_ms_pb_{}", Utc::now().timestamp_nanos_opt().unwrap_or(1)));
        let cfg = RecordingPlaybackConfig {
            window_seconds: 120,
            cache_dir: dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let cache = Arc::new(PlaybackCache::with_transcoder(cfg, Arc::new(FakeTranscoder)));
        let service = MediaService::with_playback_cache(
            repo,
            Arc::new(Mutex::new(DummyObjectDetector)),
            cache,
        );

        // Invalid ranges rejected
        assert!(matches!(
            service
                .prepare_playback_window(
                    1,
                    PlaybackWindowRequest {
                        segment_begin: seg.end,
                        segment_end: seg.begin,
                        start: seg.begin,
                        end: seg.end,
                        segment_name: None,
                    },
                )
                .await,
            Err(MediaServiceError::InvalidRange(_))
        ));
        assert!(matches!(
            service
                .prepare_playback_window(
                    1,
                    PlaybackWindowRequest {
                        segment_begin: seg.begin,
                        segment_end: seg.end,
                        start: seg.end,
                        end: seg.end + Duration::seconds(10),
                        segment_name: None,
                    },
                )
                .await,
            Err(MediaServiceError::InvalidRange(_))
        ));
        // Missing camera -> NotFound
        assert!(matches!(
            service
                .prepare_playback_window(
                    999,
                    PlaybackWindowRequest {
                        segment_begin: seg.begin,
                        segment_end: seg.end,
                        start: seg.begin,
                        end: seg.begin + Duration::seconds(60),
                        segment_name: None,
                    },
                )
                .await,
            Err(MediaServiceError::NotFound(_))
        ));

        // Oversized [start, end] is clamped to 120s inside segment
        let prepared = service
            .prepare_playback_window(
                1,
                PlaybackWindowRequest {
                    segment_begin: seg.begin,
                    segment_end: seg.end,
                    start: seg.begin - Duration::seconds(30),
                    end: seg.begin + Duration::seconds(600),
                    segment_name: Some("/mnt/sd/seg.dav"),
                },
            )
            .await
            .unwrap();
        assert_eq!(prepared.window_start, seg.begin);
        assert_eq!(prepared.window_end, seg.begin + Duration::seconds(120));
        assert_eq!(tokio::fs::read(&prepared.path).await.unwrap(), b"FAKE_MP4");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn prefetch_playback_window_validates_bounds_and_deduplicates_concurrent_tasks() {
        use app_core::domain::{
            camera::{RawRecordingDownload, RecordingSegment},
            config::RecordingPlaybackConfig,
        };
        use chrono::TimeZone;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct CountingPlaybackMockApi {
            seg: RecordingSegment,
            downloads: Arc<AtomicUsize>,
        }

        #[async_trait]
        impl ApiCameraClient for CountingPlaybackMockApi {
            async fn init(&mut self, _: Option<String>, _: Option<String>, _: Option<String>) {}
            async fn get_recordings(&self, _: DateTime<Utc>, _: Duration) -> Result<Vec<Recording>> {
                Ok(vec![])
            }
            async fn get_recordings_range(
                &self,
                _: DateTime<Utc>,
                _: DateTime<Utc>,
            ) -> Result<Vec<RecordingSegment>> {
                Ok(vec![self.seg.clone()])
            }
            async fn get_recording_summary(
                &self,
                _: Option<DateTime<Utc>>,
                _: Option<DateTime<Utc>>,
            ) -> Result<RecordingSummary> {
                Ok(RecordingSummary::default())
            }
            async fn get_recording_list(
                &self,
                _: DateTime<Utc>,
                _: Duration,
            ) -> Result<Vec<Recording>> {
                Ok(vec![])
            }
            async fn download_recording(
                &self,
                _: &[Recording],
                _: DateTime<Utc>,
                _: Duration,
                _: String,
            ) -> Result<String> {
                Err(anyhow!("unused"))
            }
            async fn download_recording_segment_raw(
                &self,
                _: &RecordingSegment,
                _: DateTime<Utc>,
                _: DateTime<Utc>,
                target_stem: &str,
            ) -> Result<RawRecordingDownload> {
                self.downloads.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                let p = format!("{target_stem}.dav");
                if let Some(parent) = std::path::Path::new(&p).parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::write(&p, b"RAW").await?;
                Ok(RawRecordingDownload {
                    file_path: p,
                    covers_full_segment: true,
                    input_format: None,
                })
            }
            async fn set_optical_zoom(&self, _: u8) -> Result<()> {
                Ok(())
            }
            async fn reboot(&self) -> Result<()> {
                Ok(())
            }
        }

        struct CountingTranscoder {
            transcodes: Arc<AtomicUsize>,
        }
        #[async_trait]
        impl crate::playback_cache::MediaTranscoder for CountingTranscoder {
            async fn transcode_to_mp4(
                &self,
                _: &std::path::Path,
                output: &std::path::Path,
                _: Option<&str>,
                _: f64,
                _: f64,
            ) -> Result<()> {
                self.transcodes.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                tokio::fs::write(output, b"PREFETCHED_MP4").await?;
                Ok(())
            }
        }

        let (_store, repo, _client, _base_service) = setup_media_service(true, true).await;
        let seg = RecordingSegment::new(
            "/mnt/sd/seg.dav",
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 20, 0).unwrap(),
            20.0,
        );
        let downloads = Arc::new(AtomicUsize::new(0));
        let transcodes = Arc::new(AtomicUsize::new(0));
        repo.set_api_camera_client(
            1,
            None,
            Some(Arc::new(CountingPlaybackMockApi {
                seg: seg.clone(),
                downloads: downloads.clone(),
            })),
        )
        .await;

        let dir = std::env::temp_dir().join(format!(
            "oet_ms_prefetch_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(1)
        ));
        let cfg = RecordingPlaybackConfig {
            window_seconds: 120,
            cache_dir: dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let cache = Arc::new(PlaybackCache::with_transcoder(
            cfg,
            Arc::new(CountingTranscoder {
                transcodes: transcodes.clone(),
            }),
        ));
        let service = Arc::new(MediaService::with_playback_cache(
            repo,
            Arc::new(Mutex::new(DummyObjectDetector)),
            cache,
        ));

        // Invalid range rejected synchronously
        assert!(matches!(
            service
                .prefetch_playback_window(
                    1,
                    PlaybackWindowRequest {
                        segment_begin: seg.begin,
                        segment_end: seg.end,
                        start: seg.end,
                        end: seg.end + Duration::seconds(10),
                        segment_name: None,
                    },
                )
                .await,
            Err(MediaServiceError::InvalidRange(_))
        ));
        // Unknown camera rejected synchronously
        assert!(matches!(
            service
                .prefetch_playback_window(
                    999,
                    PlaybackWindowRequest {
                        segment_begin: seg.begin,
                        segment_end: seg.end,
                        start: seg.begin,
                        end: seg.begin + Duration::seconds(120),
                        segment_name: None,
                    },
                )
                .await,
            Err(MediaServiceError::NotFound(_))
        ));

        let win_start = seg.begin + Duration::seconds(120);
        let win_end = win_start + Duration::seconds(120);
        let req = PlaybackWindowRequest {
            segment_begin: seg.begin,
            segment_end: seg.end,
            start: win_start,
            end: win_end,
            segment_name: Some("/mnt/sd/seg.dav"),
        };
        let (r1, r2) = tokio::join!(
            service.prefetch_playback_window(1, req),
            service.prefetch_playback_window(1, req),
        );
        assert_eq!(r1.unwrap(), (win_start, win_end));
        assert_eq!(r2.unwrap(), (win_start, win_end));

        let prepared = service
            .prepare_playback_window(1, req)
            .await
            .unwrap();
        assert_eq!(
            tokio::fs::read(&prepared.path).await.unwrap(),
            b"PREFETCHED_MP4"
        );
        assert_eq!(downloads.load(Ordering::SeqCst), 1);
        assert_eq!(transcodes.load(Ordering::SeqCst), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn export_recording_clip_validates_bounds_and_single_segment() {
        use app_core::domain::{
            camera::{RawRecordingDownload, RecordingSegment},
            config::RecordingPlaybackConfig,
        };
        use chrono::TimeZone;

        struct ClipValidationMockApi {
            segments: Vec<RecordingSegment>,
        }

        #[async_trait]
        impl ApiCameraClient for ClipValidationMockApi {
            async fn init(&mut self, _: Option<String>, _: Option<String>, _: Option<String>) {}
            async fn get_recordings(&self, _: DateTime<Utc>, _: Duration) -> Result<Vec<Recording>> {
                Ok(vec![])
            }
            async fn get_recordings_range(
                &self,
                _: DateTime<Utc>,
                _: DateTime<Utc>,
            ) -> Result<Vec<RecordingSegment>> {
                Ok(self.segments.clone())
            }
            async fn get_recording_summary(
                &self,
                _: Option<DateTime<Utc>>,
                _: Option<DateTime<Utc>>,
            ) -> Result<RecordingSummary> {
                Ok(RecordingSummary::default())
            }
            async fn get_recording_list(
                &self,
                _: DateTime<Utc>,
                _: Duration,
            ) -> Result<Vec<Recording>> {
                Ok(vec![])
            }
            async fn download_recording(
                &self,
                _: &[Recording],
                _: DateTime<Utc>,
                _: Duration,
                _: String,
            ) -> Result<String> {
                Err(anyhow!("unused"))
            }
            async fn download_recording_segment_raw(
                &self,
                _: &RecordingSegment,
                _: DateTime<Utc>,
                _: DateTime<Utc>,
                _: &str,
            ) -> Result<RawRecordingDownload> {
                Err(anyhow!("should not download on invalid range"))
            }
            async fn set_optical_zoom(&self, _: u8) -> Result<()> {
                Ok(())
            }
            async fn reboot(&self) -> Result<()> {
                Ok(())
            }
        }

        struct NoopTranscoder;
        #[async_trait]
        impl crate::playback_cache::MediaTranscoder for NoopTranscoder {
            async fn transcode_to_mp4(
                &self,
                _: &std::path::Path,
                _: &std::path::Path,
                _: Option<&str>,
                _: f64,
                _: f64,
            ) -> Result<()> {
                Err(anyhow!("should not transcode on invalid range"))
            }
        }

        let (_store, repo, _client, _base) = setup_media_service(true, true).await;
        let seg1 = RecordingSegment::new(
            "/mnt/sd/seg1.dav",
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 5, 0).unwrap(),
            10.0,
        );
        let seg2 = RecordingSegment::new(
            "/mnt/sd/seg2.dav",
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 6, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 15, 0).unwrap(),
            15.0,
        );
        repo.set_api_camera_client(
            1,
            None,
            Some(Arc::new(ClipValidationMockApi {
                segments: vec![seg1.clone(), seg2.clone()],
            })),
        )
        .await;

        let dir = std::env::temp_dir().join(format!(
            "oet_ms_clip_val_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(1)
        ));
        let cfg = RecordingPlaybackConfig {
            cache_dir: dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let cache = Arc::new(PlaybackCache::with_transcoder(cfg, Arc::new(NoopTranscoder)));
        let service = MediaService::with_playback_cache(
            repo,
            Arc::new(Mutex::new(DummyObjectDetector)),
            cache,
        );

        // start >= end -> InvalidRange
        assert!(matches!(
            service.export_recording_clip(1, seg1.end, seg1.begin).await,
            Err(MediaServiceError::InvalidRange(_))
        ));
        assert!(matches!(
            service.export_recording_clip(1, seg1.begin, seg1.begin).await,
            Err(MediaServiceError::InvalidRange(_))
        ));

        // > 600s -> InvalidRange
        assert!(matches!(
            service
                .export_recording_clip(1, seg1.begin, seg1.begin + Duration::seconds(601))
                .await,
            Err(MediaServiceError::InvalidRange(_))
        ));

        // Missing camera -> NotFound
        assert!(matches!(
            service
                .export_recording_clip(999, seg1.begin, seg1.begin + Duration::seconds(30))
                .await,
            Err(MediaServiceError::NotFound(_))
        ));

        // Completely outside any segment (gap) -> NotFound
        assert!(matches!(
            service
                .export_recording_clip(
                    1,
                    Utc.with_ymd_and_hms(2026, 12, 4, 10, 5, 10).unwrap(),
                    Utc.with_ymd_and_hms(2026, 12, 4, 10, 5, 50).unwrap(),
                )
                .await,
            Err(MediaServiceError::NotFound(_))
        ));

        // Partial overlap across segment boundary / gap -> InvalidRange
        assert!(matches!(
            service
                .export_recording_clip(
                    1,
                    Utc.with_ymd_and_hms(2026, 12, 4, 10, 4, 0).unwrap(),
                    Utc.with_ymd_and_hms(2026, 12, 4, 10, 5, 30).unwrap(),
                )
                .await,
            Err(MediaServiceError::InvalidRange(_))
        ));

        // Cross-segment span -> InvalidRange
        assert!(matches!(
            service
                .export_recording_clip(
                    1,
                    Utc.with_ymd_and_hms(2026, 12, 4, 10, 4, 0).unwrap(),
                    Utc.with_ymd_and_hms(2026, 12, 4, 10, 7, 0).unwrap(),
                )
                .await,
            Err(MediaServiceError::InvalidRange(_))
        ));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn export_recording_clip_reuses_cached_raw_segment_and_slices_accurately() {
        use app_core::domain::{
            camera::{RawRecordingDownload, RecordingSegment},
            config::RecordingPlaybackConfig,
        };
        use chrono::TimeZone;

        struct CountingApi {
            seg: RecordingSegment,
            raw_downloads: AtomicU32,
        }

        #[async_trait]
        impl ApiCameraClient for CountingApi {
            async fn init(&mut self, _: Option<String>, _: Option<String>, _: Option<String>) {}
            async fn get_recordings(&self, _: DateTime<Utc>, _: Duration) -> Result<Vec<Recording>> {
                Ok(vec![])
            }
            async fn get_recordings_range(
                &self,
                _: DateTime<Utc>,
                _: DateTime<Utc>,
            ) -> Result<Vec<RecordingSegment>> {
                Ok(vec![self.seg.clone()])
            }
            async fn get_recording_summary(
                &self,
                _: Option<DateTime<Utc>>,
                _: Option<DateTime<Utc>>,
            ) -> Result<RecordingSummary> {
                Ok(RecordingSummary::default())
            }
            async fn get_recording_list(
                &self,
                _: DateTime<Utc>,
                _: Duration,
            ) -> Result<Vec<Recording>> {
                Ok(vec![])
            }
            async fn download_recording(
                &self,
                _: &[Recording],
                _: DateTime<Utc>,
                _: Duration,
                _: String,
            ) -> Result<String> {
                Err(anyhow!("unused"))
            }
            async fn download_recording_segment_raw(
                &self,
                _: &RecordingSegment,
                _: DateTime<Utc>,
                _: DateTime<Utc>,
                target_stem: &str,
            ) -> Result<RawRecordingDownload> {
                self.raw_downloads.fetch_add(1, Ordering::SeqCst);
                let p = format!("{target_stem}.dav");
                if let Some(parent) = std::path::Path::new(&p).parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::write(&p, b"RAW_BLOCK").await?;
                Ok(RawRecordingDownload {
                    file_path: p,
                    covers_full_segment: true,
                    input_format: None,
                })
            }
            async fn set_optical_zoom(&self, _: u8) -> Result<()> {
                Ok(())
            }
            async fn reboot(&self) -> Result<()> {
                Ok(())
            }
        }

        struct RecordingTranscoder {
            calls: std::sync::Mutex<Vec<(f64, f64)>>,
        }

        #[async_trait]
        impl crate::playback_cache::MediaTranscoder for RecordingTranscoder {
            async fn transcode_to_mp4(
                &self,
                input: &std::path::Path,
                output: &std::path::Path,
                _: Option<&str>,
                offset_secs: f64,
                duration_secs: f64,
            ) -> Result<()> {
                let raw = tokio::fs::read(input).await?;
                assert_eq!(raw, b"RAW_BLOCK");
                self.calls.lock().unwrap().push((offset_secs, duration_secs));
                tokio::fs::write(output, format!("CLIP_{offset_secs:.1}_{duration_secs:.1}")).await?;
                Ok(())
            }
        }

        let (_store, repo, _client, _base) = setup_media_service(true, true).await;
        let seg = RecordingSegment::new(
            "/mnt/sd/continuous.dav",
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 20, 0).unwrap(),
            40.0,
        );
        let counting_api = Arc::new(CountingApi {
            seg: seg.clone(),
            raw_downloads: AtomicU32::new(0),
        });
        repo.set_api_camera_client(1, None, Some(counting_api.clone()))
            .await;

        let dir = std::env::temp_dir().join(format!(
            "oet_ms_clip_reuse_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(1)
        ));
        let cfg = RecordingPlaybackConfig {
            cache_dir: dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let transcoder = Arc::new(RecordingTranscoder {
            calls: std::sync::Mutex::new(Vec::new()),
        });
        let cache = Arc::new(PlaybackCache::with_transcoder(cfg, transcoder.clone()));
        let service = MediaService::with_playback_cache(
            repo,
            Arc::new(Mutex::new(DummyObjectDetector)),
            cache,
        );

        // First: prepare playback window -> downloads raw segment once and caches it in raw/
        let _win = service
            .prepare_playback_window(
                1,
                PlaybackWindowRequest {
                    segment_begin: seg.begin,
                    segment_end: seg.end,
                    start: seg.begin,
                    end: seg.begin + Duration::seconds(120),
                    segment_name: Some(&seg.name),
                },
            )
            .await
            .unwrap();
        assert_eq!(counting_api.raw_downloads.load(Ordering::SeqCst), 1);

        // Second: export clip [10:03:00, 10:08:00] (300s, offset 180s) -> must REUSE cached raw segment!
        let clip_start = Utc.with_ymd_and_hms(2026, 12, 4, 10, 3, 0).unwrap();
        let clip_end = Utc.with_ymd_and_hms(2026, 12, 4, 10, 8, 0).unwrap();
        let exported = service
            .export_recording_clip(1, clip_start, clip_end)
            .await
            .unwrap();

        assert_eq!(
            counting_api.raw_downloads.load(Ordering::SeqCst),
            1,
            "export_recording_clip should reuse cached raw segment without re-downloading"
        );
        assert_eq!(
            exported.filename,
            "camera_1_20261204_100300_20261204_100800.mp4"
        );
        assert_eq!(
            tokio::fs::read(&exported.path).await.unwrap(),
            b"CLIP_180.0_300.0"
        );

        let calls = transcoder.calls.lock().unwrap();
        assert_eq!(calls.len(), 2);
        assert!((calls[1].0 - 180.0).abs() < 0.01);
        assert!((calls[1].1 - 300.0).abs() < 0.01);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
