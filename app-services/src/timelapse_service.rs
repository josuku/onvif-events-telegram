use crate::media_service::MediaService;
use chrono::{DateTime, Local};
use repository::memory_repository::MemoryRepository;
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::task::JoinSet;
use tracing::warn;

const CAPTURE_TIMEOUT_SECS: u64 = 30;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelapseCaptureSummary {
    pub timestamp: DateTime<Local>,
    pub attempted: usize,
    pub captured: usize,
    pub failed: usize,
}

pub struct TimelapseService {
    repository: Arc<MemoryRepository>,
    media_service: Arc<MediaService>,
    storage_dir: PathBuf,
}

impl TimelapseService {
    pub fn new(
        repository: Arc<MemoryRepository>,
        media_service: Arc<MediaService>,
        storage_dir: impl Into<PathBuf>,
    ) -> Self {
        Self {
            repository,
            media_service,
            storage_dir: storage_dir.into(),
        }
    }

    pub fn storage_dir(&self) -> &std::path::Path {
        &self.storage_dir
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
                today_notifications: vec![],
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
}
