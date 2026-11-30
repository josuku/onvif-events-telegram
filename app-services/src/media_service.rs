use anyhow::{Context, Result};
use api_camera::{
    dahua_rpc_api_client::DahuaRpcApiCameraClient, dvrip_xmeye_client::DvrIpXmeyeApiCameraClient,
    hikvision_isapi_client::HikvisionIsapiApiCameraClient,
};
use app_core::{
    CameraId,
    domain::{
        camera::{CameraData, Recording, RecordingSummary},
        object::Object,
    },
    traits::{api_camera_client::ApiCameraClient, object_detector::ObjectDetector},
};
use chrono::{DateTime, Duration, Utc};
use repository::memory_repository::MemoryRepository;
use std::sync::Arc;
use tokio::sync::Mutex;

pub struct MediaService {
    repository: Arc<MemoryRepository>,
    object_detector: Arc<Mutex<dyn ObjectDetector>>,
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
        Self {
            repository,
            object_detector,
        }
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

        camera.get_snapshot().await
    }

    pub async fn detect_objects(&self, camera_id: CameraId) -> Result<DetectionOutcome> {
        let camera = self
            .repository
            .get_camera(camera_id)
            .await
            .context(format!("Camera with id {} not found", camera_id))?;

        let snapshot = camera.get_snapshot().await?;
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
