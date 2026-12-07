use crate::stream_manager::StreamManager;
use anyhow::{Context, Result};
use app_core::{
    CameraId,
    domain::camera::{CameraData, CameraStatus, SnapshotMethod},
    traits::onvif_camera_client::OnvifCameraClient,
};
use onvif::{
    onvif_rs_camera_client::create_onvif_camera_client,
    onvif_rs_service_clients::{DEFAULT_PASSWORD, DEFAULT_USERNAME},
};
use repository::memory_repository::MemoryRepository;
use std::{collections::HashMap, sync::Arc};
use tracing::info;

pub struct CameraService {
    repository: Arc<MemoryRepository>,
    stream_manager: Option<Arc<StreamManager>>,
}

impl CameraService {
    pub fn new(repository: Arc<MemoryRepository>) -> Self {
        Self {
            repository,
            stream_manager: None,
        }
    }

    pub fn with_stream_manager(
        repository: Arc<MemoryRepository>,
        stream_manager: Arc<StreamManager>,
    ) -> Self {
        Self {
            repository,
            stream_manager: Some(stream_manager),
        }
    }

    async fn invalidate_camera_streams(&self, camera_id: CameraId) {
        if let Some(stream_manager) = &self.stream_manager {
            stream_manager.stop_camera(camera_id).await;
        }
    }

    pub async fn get_cameras(&self) -> Vec<CameraData> {
        self.repository.get_sorted_cameras().await
    }

    pub async fn get_cameras_dto(&self) -> Vec<crate::dtos::CameraDto> {
        let cameras = self.get_cameras().await;
        let mut dtos = Vec::with_capacity(cameras.len());
        for camera in &cameras {
            dtos.push(Self::camera_to_dto(camera).await);
        }
        dtos
    }

    pub async fn get_camera_dto(&self, camera_id: CameraId) -> Result<crate::dtos::CameraDto> {
        let camera = self.get_camera(camera_id).await?;
        Ok(Self::camera_to_dto(&camera).await)
    }

    async fn camera_to_dto(camera: &CameraData) -> crate::dtos::CameraDto {
        let conn_data = camera.onvif_client.get_connection_data();
        let device_info = camera.get_device_info().await;
        crate::dtos::CameraDto {
            id: camera.id,
            name: camera.name.clone(),
            address: camera.address.clone(),
            uri: conn_data.uri.clone(),
            has_credentials: !conn_data.username.is_empty() && !conn_data.password.is_empty(),
            username: conn_data.username.clone(),
            snapshot_method: camera.snapshot_method.to_string(),
            snapshot_uri: camera.snapshot_uri.clone(),
            rtsp_uri: camera.rtsp_uri.clone(),
            multi_channel_detection: camera.multi_channel_detection,
            timelapse_enabled: camera.timelapse_enabled,
            subscriptors_count: camera.subscriptors.len(),
            manufacturer: device_info.as_ref().map(|d| d.manufacturer.clone()),
            model: device_info.as_ref().map(|d| d.model.clone()),
            firmware_version: device_info.as_ref().map(|d| d.firmware_version.clone()),
            serial_number: device_info.as_ref().map(|d| d.serial_number.clone()),
        }
    }

    pub async fn get_camera(&self, camera_id: CameraId) -> Result<CameraData> {
        self.repository
            .get_camera(camera_id)
            .await
            .context(format!("Camera with id {} not found", camera_id))
    }

    pub async fn set_camera_name(&self, camera_id: CameraId, name: &str) -> Result<()> {
        info!("Setting camera name for id {}: {}", camera_id, name);
        self.repository.set_camera_name(camera_id, name).await
    }

    pub async fn add_camera(&self, uri: &str, username: &str, password: &str) -> Result<CameraId> {
        info!("Adding camera with URI: {}", uri);
        let client = create_onvif_camera_client(uri, username, password).await?;
        let snapshot_uri = client.get_snapshot_uri().await.ok();
        let rtsp_uri = client.get_rtsp_uri().await.ok();

        let mut camera_data = CameraData {
            id: 0,
            name: uri.to_string(),
            address: uri.to_string(),
            snapshot_uri,
            snapshot_method: SnapshotMethod::Api,
            rtsp_uri,
            multi_channel_detection: false,
            timelapse_enabled: true,
            onvif_client: Arc::new(client),
            api_camera_client: None,
            device_info: None,
            subscriptors: Vec::new(),
            status: CameraStatus {
                last_polling: None,
                last_error: None,
                last_error_notified: false,
                last_notification_by_chat_id: HashMap::new(),
                today_notifications: Vec::new(),
                event_subscription_failures: 0,
                api_snapshot_failures: 0,
            },
        };
        camera_data.device_info = camera_data.get_device_info().await;

        self.repository.add_camera(camera_data).await?;
        let cameras = self.repository.get_sorted_cameras().await;
        let added = cameras
            .into_iter()
            .find(|c| c.onvif_client.get_connection_data().uri == uri)
            .map(|c| c.id)
            .unwrap_or(0);
        Ok(added)
    }

    pub async fn delete_camera(&self, camera_id: CameraId) -> Result<()> {
        info!("Deleting camera with id: {}", camera_id);
        self.repository.delete_camera(camera_id).await?;
        self.invalidate_camera_streams(camera_id).await;
        Ok(())
    }

    pub async fn set_credentials(
        &self,
        camera_id: CameraId,
        username: &str,
        password: &str,
    ) -> Result<()> {
        info!("Setting credentials for camera id: {}", camera_id);
        let camera = self.get_camera(camera_id).await?;
        let uri = camera.onvif_client.get_connection_data().uri;
        let client = create_onvif_camera_client(&uri, username, password).await?;

        self.repository
            .update_camera_credentials(camera_id, Arc::new(client), username, password)
            .await?;
        self.invalidate_camera_streams(camera_id).await;
        Ok(())
    }

    pub async fn set_snapshot_method(
        &self,
        camera_id: CameraId,
        method: SnapshotMethod,
    ) -> Result<()> {
        info!(
            "Setting snapshot method for camera id {}: {:?}",
            camera_id, method
        );
        self.repository
            .update_snapshot_method(camera_id, method)
            .await
    }

    pub async fn set_multi_channel_detection(
        &self,
        camera_id: CameraId,
        enable: bool,
    ) -> Result<()> {
        info!(
            "Setting multi-channel detection for camera id {}: {}",
            camera_id, enable
        );
        self.repository
            .update_multi_channel_detection(camera_id, enable)
            .await
    }

    pub async fn set_timelapse_enabled(
        &self,
        camera_id: CameraId,
        enabled: bool,
    ) -> Result<()> {
        info!(
            "Setting timelapse_enabled for camera id {}: {}",
            camera_id, enabled
        );
        self.repository
            .update_timelapse_enabled(camera_id, enabled)
            .await
    }

    pub async fn fix_snapshot_uri(&self, camera_id: CameraId) -> Result<String> {
        info!("Fixing snapshot URI for camera id: {}", camera_id);
        let camera = self.get_camera(camera_id).await?;

        if let Some(snapshot_uri) = camera.snapshot_uri {
            let fixed_uri = camera
                .onvif_client
                .create_user_and_fix_snapshot_uri(
                    &camera.onvif_client.get_connection_data().uri,
                    &snapshot_uri,
                )
                .await?;

            self.repository
                .update_snapshot_uri_from_camera(camera_id, &fixed_uri)
                .await?;

            let client = create_onvif_camera_client(
                &camera.onvif_client.get_connection_data().uri,
                DEFAULT_USERNAME,
                DEFAULT_PASSWORD,
            )
            .await?;

            self.repository
                .update_camera_credentials(
                    camera_id,
                    Arc::new(client),
                    DEFAULT_USERNAME,
                    DEFAULT_PASSWORD,
                )
                .await?;
            self.invalidate_camera_streams(camera_id).await;

            Ok(fixed_uri)
        } else {
            let uri = camera.onvif_client.get_snapshot_uri().await?;
            self.repository
                .update_snapshot_uri_from_camera(camera_id, &uri)
                .await?;
            Ok(uri)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream_manager::{FrameSource, FrameSourceFactory, StreamManager, StreamQuality};
    use anyhow::anyhow;
    use app_core::{
        domain::{
            camera::{CameraConnectionData, DeviceInfo, OnvifCameraEvent},
            config::{BotConfig, DetectorConfig, StreamProfileConfig, StreamingConfig},
        },
        traits::onvif_camera_client::OnvifCameraClient,
    };
    use async_trait::async_trait;
    use bytes::Bytes;
    use repository::db_store::DbStore;
    use std::time::Duration;
    use tokio::sync::{Mutex, mpsc};

    struct DummyOnvifClient {
        conn: CameraConnectionData,
    }

    #[async_trait]
    impl OnvifCameraClient for DummyOnvifClient {
        async fn get_snapshot_uri(&self) -> Result<String> {
            Ok(String::new())
        }
        async fn get_rtsp_uri(&self) -> Result<String> {
            Ok("rtsp://127.0.0.1:554/stream1".to_string())
        }
        async fn get_rtsp_channels(&self) -> Result<Vec<(String, String)>> {
            Ok(vec![])
        }
        async fn snapshot(&self) -> Result<Vec<u8>> {
            Ok(vec![])
        }
        async fn snapshot_via_rtsp(&self) -> Result<Vec<u8>> {
            Ok(vec![])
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

    struct MockFrameSourceFactory {
        last_uri: Mutex<Option<String>>,
    }

    impl MockFrameSourceFactory {
        fn new() -> Self {
            Self {
                last_uri: Mutex::new(None),
            }
        }
    }

    #[async_trait]
    impl FrameSourceFactory for MockFrameSourceFactory {
        async fn open(
            &self,
            rtsp_uri_with_creds: &str,
            _profile: &StreamProfileConfig,
        ) -> Result<FrameSource> {
            *self.last_uri.lock().await = Some(rtsp_uri_with_creds.to_string());
            let (tx, rx) = mpsc::channel(8);
            tokio::spawn(async move {
                let frame = Bytes::from_static(&[0xFF, 0xD8, 0x01, 0x02, 0xFF, 0xD9]);
                loop {
                    if tx.send(Ok(frame.clone())).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            });
            Ok(FrameSource {
                frames: rx,
                _guard: None,
            })
        }
    }

    async fn setup_service_with_camera() -> (
        Arc<MemoryRepository>,
        Arc<MockFrameSourceFactory>,
        Arc<StreamManager>,
        CameraService,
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
            store,
        ));
        let client = Arc::new(DummyOnvifClient {
            conn: CameraConnectionData {
                uri: "http://127.0.0.1:1/onvif/device_service".to_string(),
                username: "olduser".to_string(),
                password: "oldpass".to_string(),
            },
        });
        repo.add_camera(CameraData {
            id: 1,
            name: "Front Door".to_string(),
            address: "127.0.0.1".to_string(),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Rtsp,
            rtsp_uri: Some("rtsp://192.168.1.50:554/stream1".to_string()),
            multi_channel_detection: false,
            timelapse_enabled: true,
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
        })
        .await
        .unwrap();

        let factory = Arc::new(MockFrameSourceFactory::new());
        let stream_manager = Arc::new(StreamManager::with_factory(
            repo.clone(),
            StreamingConfig::default(),
            factory.clone(),
            Duration::from_secs(5),
        ));
        let service = CameraService::with_stream_manager(repo.clone(), stream_manager.clone());
        (repo, factory, stream_manager, service)
    }

    #[tokio::test]
    async fn test_set_credentials_invalidates_active_streams() {
        let (_repo, factory, stream_manager, service) = setup_service_with_camera().await;

        let _sub_grid = stream_manager
            .subscribe(1, StreamQuality::Grid)
            .await
            .unwrap();
        let _sub_hd = stream_manager
            .subscribe(1, StreamQuality::Hd)
            .await
            .unwrap();
        assert_eq!(stream_manager.active_worker_count().await, 2);
        assert_eq!(
            factory.last_uri.lock().await.as_deref(),
            Some("rtsp://olduser:oldpass@192.168.1.50:554/stream1")
        );

        service
            .set_credentials(1, "newuser", "newpass")
            .await
            .unwrap();

        assert_eq!(stream_manager.active_worker_count().await, 0);

        let _sub_after = stream_manager
            .subscribe(1, StreamQuality::Grid)
            .await
            .unwrap();
        assert_eq!(
            factory.last_uri.lock().await.as_deref(),
            Some("rtsp://newuser:newpass@192.168.1.50:554/stream1")
        );
    }

    #[tokio::test]
    async fn test_delete_camera_invalidates_active_streams() {
        let (_repo, _factory, stream_manager, service) = setup_service_with_camera().await;

        let _sub_grid = stream_manager
            .subscribe(1, StreamQuality::Grid)
            .await
            .unwrap();
        assert_eq!(stream_manager.active_worker_count().await, 1);

        service.delete_camera(1).await.unwrap();
        assert_eq!(stream_manager.active_worker_count().await, 0);
    }

    #[tokio::test]
    async fn test_set_timelapse_enabled_updates_dto_and_sqlite() {
        let (_repo, _factory, _stream_manager, service) = setup_service_with_camera().await;

        assert!(service.get_camera_dto(1).await.unwrap().timelapse_enabled);
        service.set_timelapse_enabled(1, false).await.unwrap();
        assert!(!service.get_camera_dto(1).await.unwrap().timelapse_enabled);
        service.set_timelapse_enabled(1, true).await.unwrap();
        assert!(service.get_camera_dto(1).await.unwrap().timelapse_enabled);
        assert!(service.set_timelapse_enabled(999, false).await.is_err());
    }
}
