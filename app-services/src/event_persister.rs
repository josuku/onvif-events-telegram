use crate::event_service::EventService;
use app_core::domain::event_bus::{EventBus, EventBusMessage};
use std::sync::Arc;
use tokio::sync::broadcast::{Receiver, error::RecvError};
use tracing::{error, warn};

/// Independent `EventBus` subscriber that persists camera events and snapshots to storage.
pub struct EventPersister {
    rx: Receiver<EventBusMessage>,
    event_service: Arc<EventService>,
}

impl EventPersister {
    pub fn new(event_bus: &EventBus, event_service: Arc<EventService>) -> Self {
        Self {
            rx: event_bus.subscribe(),
            event_service,
        }
    }

    /// Consumes `EventBus` messages until the channel closes, tolerating lag and storage errors.
    pub async fn run(mut self) {
        loop {
            match self.rx.recv().await {
                Ok(EventBusMessage::CameraEvent(camera_event)) => {
                    if let Err(err) = self.event_service.persist_camera_event(&camera_event).await {
                        error!(
                            "EventPersister failed to persist camera event for camera {} ({}): {}",
                            camera_event.camera.id, camera_event.camera.name, err
                        );
                    }
                }
                Ok(EventBusMessage::Error(_)) => {}
                Err(RecvError::Lagged(skipped)) => {
                    warn!(
                        "EventPersister lagged behind EventBus and skipped {} messages",
                        skipped
                    );
                }
                Err(RecvError::Closed) => {
                    warn!("EventBus channel closed; EventPersister stopping");
                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{event_persister::EventPersister, event_service::EventService};
    use app_core::{
        domain::{
            camera::{
                CameraConnectionData, CameraData, CameraEvent, CameraEventType, CameraStatus,
                DeviceInfo, OnvifCameraEvent, SnapshotMethod,
            },
            error_message::ErrorMessage,
            event_bus::{EventBus, EventBusMessage},
        },
        traits::onvif_camera_client::OnvifCameraClient,
    };
    use async_trait::async_trait;
    use chrono::Utc;
    use repository::db_store::DbStore;
    use std::{collections::HashMap, sync::Arc};

    struct DummyOnvifClient;

    #[async_trait]
    impl OnvifCameraClient for DummyOnvifClient {
        async fn get_snapshot_uri(&self) -> anyhow::Result<String> {
            Ok(String::new())
        }
        async fn get_rtsp_uri(&self) -> anyhow::Result<String> {
            Ok(String::new())
        }
        async fn get_rtsp_channels(&self) -> anyhow::Result<Vec<(String, String)>> {
            Ok(vec![])
        }
        async fn snapshot(&self) -> anyhow::Result<Vec<u8>> {
            Ok(vec![])
        }
        async fn snapshot_via_rtsp(&self) -> anyhow::Result<Vec<u8>> {
            Ok(vec![])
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
                uri: "http://127.0.0.1/onvif/device_service".to_string(),
                username: String::new(),
                password: String::new(),
            }
        }
        async fn create_user_and_fix_snapshot_uri(
            &self,
            _: &str,
            _: &str,
        ) -> anyhow::Result<String> {
            Ok(String::new())
        }
        async fn unsubscribe(&self) {}
        async fn renew_subscription(&self, _: &str) {}
        async fn get_device_info(&self) -> anyhow::Result<DeviceInfo> {
            anyhow::bail!("unused")
        }
    }

    fn make_camera(id: i64, name: &str) -> CameraData {
        CameraData {
            id,
            name: name.to_string(),
            address: "192.168.1.50".to_string(),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Rtsp,
            rtsp_uri: None,
            multi_channel_detection: false,
            timelapse_enabled: true,
            device_info: None,
            onvif_client: Arc::new(DummyOnvifClient),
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
    async fn test_event_persister_persists_camera_events_ignores_errors_and_survives_lag() {
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let temp_dir = std::env::temp_dir().join(format!(
            "oet_persister_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let event_service = Arc::new(EventService::new(store, &temp_dir));

        let event_bus = Arc::new(EventBus::new(2));
        let persister = EventPersister::new(&event_bus, event_service.clone());

        // Publish more than capacity=2 before persister starts polling to force RecvError::Lagged
        for i in 0..4 {
            event_bus.publish(EventBusMessage::CameraEvent(CameraEvent {
                r#type: CameraEventType::Motion,
                timestamp: Utc::now(),
                camera: make_camera(1, &format!("Cam {i}")),
                snapshot: vec![0xFF, 0xD8, 0xFF, 0xD9],
                objects: vec![],
                bypass_notification_throttle: false,
            }));
        }

        let handle = tokio::spawn(persister.run());

        // Give persister a moment to process lagged + buffered items, then publish Error + ManualDetection
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;

        event_bus.publish(EventBusMessage::Error(ErrorMessage {
            timestamp: Utc::now(),
            camera: make_camera(1, "Cam Err"),
            message: "sync error".to_string(),
            recovered: false,
        }));

        event_bus.publish(EventBusMessage::CameraEvent(CameraEvent {
            r#type: CameraEventType::ManualDetection,
            timestamp: Utc::now(),
            camera: make_camera(9, "Patio [CH3]"),
            snapshot: vec![0xFF, 0xD8, 0xAA, 0xFF, 0xD9],
            objects: vec![],
            bypass_notification_throttle: true,
        }));

        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        drop(event_bus);
        handle.await.unwrap();

        let page = event_service
            .list_events(&app_core::domain::event::EventFilter::default(), 1, 20)
            .await
            .unwrap();
        assert!(
            page.events
                .iter()
                .any(|e| e.camera_name == "Patio [CH3]" && e.event_type == CameraEventType::ManualDetection),
            "persister should survive RecvError::Lagged, ignore Error messages, and persist later CameraEvents"
        );
        assert!(
            !page.events.iter().any(|e| e.camera_name == "Cam Err"),
            "EventBusMessage::Error must not be persisted"
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
