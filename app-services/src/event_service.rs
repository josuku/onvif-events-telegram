use anyhow::{Context, Result, bail};
use app_core::{
    EventId,
    domain::{
        camera::CameraEvent,
        config::{CleanupMode, EventRetentionConfig},
        event::{EventFilter, EventPage, EventStats, NewStoredEvent, PurgeResult, StoredEvent},
    },
};
use chrono::{Duration, Utc};
use repository::db_store::{DbStore, EventCleanupTarget};
use std::{
    io::ErrorKind,
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
};
use thiserror::Error;
use tracing::warn;

/// Typed errors returned by [`EventService`].
#[derive(Debug, Error)]
pub enum EventServiceError {
    #[error("Event {0} not found")]
    NotFound(EventId),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

/// Application service managing persisted camera events and on-disk JPEG snapshots.
pub struct EventService {
    db_store: Arc<DbStore>,
    snapshots_dir: PathBuf,
    file_seq: AtomicU64,
}

impl EventService {
    pub fn new(db_store: Arc<DbStore>, snapshots_dir: impl Into<PathBuf>) -> Self {
        Self {
            db_store,
            snapshots_dir: snapshots_dir.into(),
            file_seq: AtomicU64::new(0),
        }
    }

    pub async fn persist_camera_event(&self, event: &CameraEvent) -> Result<StoredEvent> {
        let mut written_abs_path: Option<PathBuf> = None;
        let (snapshot_path, snapshot_size_bytes) = if event.snapshot.is_empty() {
            (None, 0)
        } else {
            let date_dir = event.timestamp.format("%Y-%m-%d").to_string();
            let seq = self.file_seq.fetch_add(1, Ordering::Relaxed);
            let filename = format!(
                "{}_{}_{}.jpg",
                event.camera.id,
                event.timestamp.timestamp_millis(),
                seq
            );
            let rel_path = format!("{date_dir}/{filename}");
            let abs_dir = self.snapshots_dir.join(&date_dir);
            tokio::fs::create_dir_all(&abs_dir)
                .await
                .with_context(|| format!("failed to create snapshot dir {}", abs_dir.display()))?;
            let abs_path = abs_dir.join(&filename);
            tokio::fs::write(&abs_path, &event.snapshot)
                .await
                .with_context(|| format!("failed to write snapshot {}", abs_path.display()))?;
            written_abs_path = Some(abs_path);
            (Some(rel_path), event.snapshot.len() as u64)
        };

        let new_event = NewStoredEvent {
            camera_id: event.camera.id,
            camera_name: event.camera.name.clone(),
            event_type: event.r#type,
            timestamp: event.timestamp,
            snapshot_path,
            snapshot_size_bytes,
            objects: event.objects.clone(),
        };

        match self.db_store.insert_event(&new_event) {
            Ok(stored) => Ok(stored),
            Err(err) => {
                if let Some(path) = written_abs_path {
                    let _ = tokio::fs::remove_file(path).await;
                }
                Err(err)
            }
        }
    }

    pub async fn list_events(
        &self,
        filter: &EventFilter,
        page: u32,
        limit: u32,
    ) -> Result<EventPage> {
        self.db_store.get_events_paginated(filter, page, limit)
    }

    pub async fn get_event_snapshot(&self, event_id: EventId) -> Result<Option<Vec<u8>>> {
        let Some(event) = self.db_store.get_event_by_id(event_id)? else {
            return Ok(None);
        };
        let Some(rel_path) = event.snapshot_path else {
            return Ok(None);
        };

        let full_path = self.resolve_safe_snapshot_path(&rel_path)?;
        match tokio::fs::read(&full_path).await {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
            Err(err) => Err(err).with_context(|| {
                format!("failed to read snapshot file {}", full_path.display())
            }),
        }
    }

    pub async fn delete_event(&self, event_id: EventId) -> std::result::Result<(), EventServiceError> {
        let Some(deleted) = self.db_store.delete_event(event_id)? else {
            return Err(EventServiceError::NotFound(event_id));
        };

        if let Some(rel_path) = deleted.snapshot_path {
            self.remove_snapshot_file(&rel_path).await?;
        }

        Ok(())
    }

    pub async fn get_stats(&self, retention: EventRetentionConfig) -> Result<EventStats> {
        let (total_events, total_snapshot_bytes, snapshots_count) =
            self.db_store.get_event_storage_stats()?;
        Ok(EventStats {
            total_events,
            total_snapshot_bytes,
            snapshots_count,
            retention,
        })
    }

    pub async fn enforce_retention(&self, policy: &EventRetentionConfig) -> Result<PurgeResult> {
        let mut total_result = PurgeResult {
            deleted_events: 0,
            deleted_snapshots: 0,
            freed_bytes: 0,
        };

        let only_with_snapshot = matches!(policy.cleanup_mode, CleanupMode::DeleteSnapshotOnly);

        if policy.max_age_days > 0 {
            let days = policy.max_age_days.min(365_000) as i64;
            let cutoff = Utc::now() - Duration::days(days);
            let expired = self
                .db_store
                .get_events_older_than(cutoff, only_with_snapshot)?;
            let age_res = self
                .apply_cleanup(&expired, policy.cleanup_mode)
                .await?;
            total_result.deleted_events += age_res.deleted_events;
            total_result.deleted_snapshots += age_res.deleted_snapshots;
            total_result.freed_bytes += age_res.freed_bytes;
        }

        if policy.max_storage_mb > 0 {
            let max_bytes = policy.max_storage_mb.saturating_mul(1024 * 1024);
            let (_, mut current_bytes, _) = self.db_store.get_event_storage_stats()?;

            while current_bytes > max_bytes {
                let batch = self.db_store.get_oldest_snapshot_events(100)?;
                if batch.is_empty() {
                    break;
                }

                let mut to_clean = Vec::new();
                let mut projected_bytes = current_bytes;
                for target in batch {
                    if projected_bytes <= max_bytes {
                        break;
                    }
                    projected_bytes = projected_bytes.saturating_sub(target.snapshot_size_bytes);
                    to_clean.push(target);
                }

                if to_clean.is_empty() {
                    break;
                }

                let step_res = self
                    .apply_cleanup(&to_clean, policy.cleanup_mode)
                    .await?;

                total_result.deleted_events += step_res.deleted_events;
                total_result.deleted_snapshots += step_res.deleted_snapshots;
                total_result.freed_bytes += step_res.freed_bytes;

                let (_, updated_bytes, _) = self.db_store.get_event_storage_stats()?;
                if updated_bytes >= current_bytes {
                    break;
                }
                current_bytes = updated_bytes;
            }
        }

        Ok(total_result)
    }

    pub async fn purge_events(
        &self,
        policy: &EventRetentionConfig,
        purge_all: bool,
    ) -> Result<PurgeResult> {
        if !purge_all {
            return self.enforce_retention(policy).await;
        }
        let only_with_snapshot = matches!(policy.cleanup_mode, CleanupMode::DeleteSnapshotOnly);
        let targets = self.db_store.get_all_events_for_purge(only_with_snapshot)?;
        self.apply_cleanup(&targets, policy.cleanup_mode).await
    }

    async fn apply_cleanup(
        &self,
        targets: &[EventCleanupTarget],
        mode: CleanupMode,
    ) -> Result<PurgeResult> {
        let mut result = PurgeResult {
            deleted_events: 0,
            deleted_snapshots: 0,
            freed_bytes: 0,
        };

        for target in targets {
            let mut snapshot_removed = false;
            if let Some(rel_path) = &target.snapshot_path {
                match self.remove_snapshot_file(rel_path).await {
                    Ok(removed) => snapshot_removed = removed,
                    Err(err) => {
                        warn!(
                            "Skipping cleanup for event {} due to snapshot deletion error: {}",
                            target.id, err
                        );
                        continue;
                    }
                }
            }

            match mode {
                CleanupMode::DeleteAll => {
                    if self.db_store.delete_event_by_id(target.id)? {
                        result.deleted_events += 1;
                        if snapshot_removed {
                            result.deleted_snapshots += 1;
                            result.freed_bytes += target.snapshot_size_bytes;
                        }
                    }
                }
                CleanupMode::DeleteSnapshotOnly => {
                    if self.db_store.clear_event_snapshot(target.id)? && snapshot_removed {
                        result.deleted_snapshots += 1;
                        result.freed_bytes += target.snapshot_size_bytes;
                    }
                }
            }
        }

        Ok(result)
    }

    async fn remove_snapshot_file(&self, rel_path: &str) -> Result<bool> {
        let full_path = self.resolve_safe_snapshot_path(rel_path)?;
        match tokio::fs::remove_file(&full_path).await {
            Ok(()) => {
                if let Some(parent) = full_path.parent()
                    && parent != self.snapshots_dir
                {
                    let _ = tokio::fs::remove_dir(parent).await;
                }
                Ok(true)
            }
            Err(err) if err.kind() == ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err).with_context(|| {
                format!("failed to delete snapshot file {}", full_path.display())
            }),
        }
    }

    fn resolve_safe_snapshot_path(&self, rel_path: &str) -> Result<PathBuf> {
        let candidate = Path::new(rel_path);
        let mut safe_rel = PathBuf::new();
        for comp in candidate.components() {
            match comp {
                Component::Normal(part) => safe_rel.push(part),
                _ => bail!("invalid snapshot path '{rel_path}'"),
            }
        }
        Ok(self.snapshots_dir.join(safe_rel))
    }
}

#[cfg(test)]
mod tests {
    use crate::event_service::EventService;
    use app_core::{
        domain::{
            camera::{
                CameraConnectionData, CameraData, CameraEvent, CameraEventType, CameraStatus,
                DeviceInfo, OnvifCameraEvent, SnapshotMethod,
            },
            event::EventFilter,
            object::{BoundingBox, Object, ObjectClass},
        },
        traits::onvif_camera_client::OnvifCameraClient,
    };
    use async_trait::async_trait;
    use chrono::{TimeZone, Utc};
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

    fn make_camera_event(
        camera_id: i64,
        camera_name: &str,
        event_type: CameraEventType,
        ts: chrono::DateTime<Utc>,
        snapshot: Vec<u8>,
    ) -> CameraEvent {
        CameraEvent {
            r#type: event_type,
            timestamp: ts,
            camera: CameraData {
                id: camera_id,
                name: camera_name.to_string(),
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
            },
            snapshot,
            objects: vec![Object {
                class: ObjectClass::Person,
                confidence: 0.88,
                bbox: BoundingBox {
                    x1: 5.0,
                    y1: 10.0,
                    x2: 50.0,
                    y2: 100.0,
                },
            }],
            bypass_notification_throttle: false,
        }
    }

    #[tokio::test]
    async fn test_event_service_persists_snapshot_and_lists_paginated() {
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let temp_dir = std::env::temp_dir().join(format!(
            "oet_event_service_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));

        let service = EventService::new(store, &temp_dir);
        let ts = Utc.with_ymd_and_hms(2026, 12, 3, 18, 30, 0).unwrap();
        let jpeg_bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x11, 0x22, 0xFF, 0xD9];

        let event = make_camera_event(
            3,
            "Garage [CH2]",
            CameraEventType::Motion,
            ts,
            jpeg_bytes.clone(),
        );
        let stored = service.persist_camera_event(&event).await.unwrap();

        assert_eq!(stored.camera_id, 3);
        assert_eq!(stored.camera_name, "Garage [CH2]");
        assert_eq!(stored.snapshot_size_bytes, jpeg_bytes.len() as u64);
        assert!(stored.snapshot_path.is_some());

        let page = service
            .list_events(&app_core::domain::event::EventFilter::default(), 1, 10)
            .await
            .unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.events[0].id, stored.id);

        let loaded_snapshot = service
            .get_event_snapshot(stored.id)
            .await
            .unwrap()
            .expect("snapshot bytes should be readable");
        assert_eq!(loaded_snapshot, jpeg_bytes);
        assert!(service.get_event_snapshot(999999).await.unwrap().is_none());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_event_service_lists_events_with_filters() {
        use app_core::domain::event::EventFilter;

        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let temp_dir = std::env::temp_dir().join(format!(
            "oet_event_service_filter_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));

        let service = EventService::new(store, &temp_dir);
        let t1 = Utc.with_ymd_and_hms(2026, 12, 3, 9, 0, 0).unwrap();
        let t2 = Utc.with_ymd_and_hms(2026, 12, 3, 12, 0, 0).unwrap();
        let t3 = Utc.with_ymd_and_hms(2026, 12, 3, 15, 0, 0).unwrap();

        let mut ev1 = make_camera_event(1, "Front", CameraEventType::Motion, t1, vec![]);
        ev1.objects = vec![Object {
            class: ObjectClass::Car,
            confidence: 0.85,
            bbox: BoundingBox {
                x1: 0.0,
                y1: 0.0,
                x2: 10.0,
                y2: 10.0,
            },
        }];

        let ev2 = make_camera_event(2, "Garage", CameraEventType::Tamper, t2, vec![]);
        let ev3 = make_camera_event(2, "Garage", CameraEventType::ManualDetection, t3, vec![]);

        service.persist_camera_event(&ev1).await.unwrap();
        service.persist_camera_event(&ev2).await.unwrap();
        let stored3 = service.persist_camera_event(&ev3).await.unwrap();

        let filtered = service
            .list_events(
                &EventFilter {
                    from: Some(t2),
                    to: Some(t3),
                    camera_id: Some(2),
                    event_type: Some(CameraEventType::ManualDetection),
                    object_class: Some(ObjectClass::Person),
                },
                1,
                10,
            )
            .await
            .unwrap();

        assert_eq!(filtered.total, 1);
        assert_eq!(filtered.events.len(), 1);
        assert_eq!(filtered.events[0].id, stored3.id);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_event_service_delete_event_removes_db_and_file_and_handles_missing() {
        use crate::event_service::EventServiceError;
        use app_core::domain::event::EventFilter;

        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let temp_dir = std::env::temp_dir().join(format!(
            "oet_event_delete_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));

        let service = EventService::new(store, &temp_dir);
        let ts = Utc.with_ymd_and_hms(2026, 12, 3, 19, 0, 0).unwrap();
        let jpeg_bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x22, 0x33, 0xFF, 0xD9];

        let event1 = make_camera_event(1, "Porch", CameraEventType::Motion, ts, jpeg_bytes.clone());
        let stored1 = service.persist_camera_event(&event1).await.unwrap();
        let snap1_path = temp_dir.join(stored1.snapshot_path.as_ref().unwrap());
        assert!(snap1_path.exists());

        // Delete removes both DB row and snapshot file
        service.delete_event(stored1.id).await.unwrap();
        assert!(!snap1_path.exists());
        assert_eq!(
            service
                .list_events(&EventFilter::default(), 1, 10)
                .await
                .unwrap()
                .total,
            0
        );

        // Deleting nonexistent event returns NotFound
        let err = service.delete_event(stored1.id).await.unwrap_err();
        assert!(matches!(err, EventServiceError::NotFound(id) if id == stored1.id));

        // Deleting an event whose snapshot file is already missing on disk succeeds
        let event2 = make_camera_event(2, "Gate", CameraEventType::Tamper, ts, jpeg_bytes);
        let stored2 = service.persist_camera_event(&event2).await.unwrap();
        let snap2_path = temp_dir.join(stored2.snapshot_path.as_ref().unwrap());
        std::fs::remove_file(&snap2_path).unwrap();
        service.delete_event(stored2.id).await.unwrap();
        assert_eq!(
            service
                .list_events(&EventFilter::default(), 1, 10)
                .await
                .unwrap()
                .total,
            0
        );

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_event_service_enforce_retention_delete_all_by_age_and_storage() {
        use app_core::domain::config::{CleanupMode, EventRetentionConfig};
        use chrono::Duration;

        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let temp_dir = std::env::temp_dir().join(format!(
            "oet_event_retention_delete_all_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let service = EventService::new(store, &temp_dir);
        let now = Utc::now();
        let chunk = vec![0xAAu8; 600 * 1024]; // 600 KB each

        let old_ev = service
            .persist_camera_event(&make_camera_event(
                1,
                "Front",
                CameraEventType::Motion,
                now - Duration::days(40),
                chunk.clone(),
            ))
            .await
            .unwrap();
        let mid_ev = service
            .persist_camera_event(&make_camera_event(
                1,
                "Front",
                CameraEventType::Motion,
                now - Duration::days(10),
                chunk.clone(),
            ))
            .await
            .unwrap();
        let new_ev = service
            .persist_camera_event(&make_camera_event(
                1,
                "Front",
                CameraEventType::Motion,
                now - Duration::days(1),
                chunk.clone(),
            ))
            .await
            .unwrap();

        let old_file = temp_dir.join(old_ev.snapshot_path.as_ref().unwrap());
        let mid_file = temp_dir.join(mid_ev.snapshot_path.as_ref().unwrap());
        let new_file = temp_dir.join(new_ev.snapshot_path.as_ref().unwrap());
        assert!(old_file.exists() && mid_file.exists() && new_file.exists());

        // 1. Age limit removes only 40-day-old event + file
        let age_policy = EventRetentionConfig {
            max_storage_mb: 0,
            max_age_days: 30,
            cleanup_mode: CleanupMode::DeleteAll,
        };
        let age_res = service.enforce_retention(&age_policy).await.unwrap();
        assert_eq!(age_res.deleted_events, 1);
        assert_eq!(age_res.deleted_snapshots, 1);
        assert_eq!(age_res.freed_bytes, chunk.len() as u64);
        assert!(!old_file.exists());
        assert_eq!(service.list_events(&EventFilter::default(), 1, 10).await.unwrap().total, 2);

        // 2. Storage limit (1 MB) with two 600 KB events (1.2 MB) evicts oldest remaining (mid_ev)
        let size_policy = EventRetentionConfig {
            max_storage_mb: 1,
            max_age_days: 0,
            cleanup_mode: CleanupMode::DeleteAll,
        };
        let size_res = service.enforce_retention(&size_policy).await.unwrap();
        assert_eq!(size_res.deleted_events, 1);
        assert_eq!(size_res.deleted_snapshots, 1);
        assert!(!mid_file.exists());
        assert!(new_file.exists());

        let page = service.list_events(&EventFilter::default(), 1, 10).await.unwrap();
        assert_eq!(page.total, 1);
        assert_eq!(page.events[0].id, new_ev.id);

        let stats = service.get_stats(size_policy).await.unwrap();
        assert_eq!(stats.total_events, 1);
        assert_eq!(stats.snapshots_count, 1);
        assert_eq!(stats.total_snapshot_bytes, chunk.len() as u64);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_event_service_enforce_retention_delete_snapshot_only_preserves_rows() {
        use app_core::domain::config::{CleanupMode, EventRetentionConfig};
        use chrono::Duration;

        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let temp_dir = std::env::temp_dir().join(format!(
            "oet_event_retention_snap_only_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let service = EventService::new(store, &temp_dir);
        let now = Utc::now();
        let chunk = vec![0xBBu8; 600 * 1024]; // 600 KB each

        let old_ev = service
            .persist_camera_event(&make_camera_event(
                1,
                "Front",
                CameraEventType::Motion,
                now - Duration::days(40),
                chunk.clone(),
            ))
            .await
            .unwrap();
        let mid_ev = service
            .persist_camera_event(&make_camera_event(
                1,
                "Front",
                CameraEventType::Tamper,
                now - Duration::days(5),
                chunk.clone(),
            ))
            .await
            .unwrap();
        let new_ev = service
            .persist_camera_event(&make_camera_event(
                1,
                "Front",
                CameraEventType::ManualDetection,
                now - Duration::days(1),
                chunk.clone(),
            ))
            .await
            .unwrap();

        let old_file = temp_dir.join(old_ev.snapshot_path.as_ref().unwrap());
        let mid_file = temp_dir.join(mid_ev.snapshot_path.as_ref().unwrap());
        let new_file = temp_dir.join(new_ev.snapshot_path.as_ref().unwrap());

        // Age limit under DeleteSnapshotOnly deletes old JPEG but keeps all 3 DB rows
        let age_policy = EventRetentionConfig {
            max_storage_mb: 0,
            max_age_days: 30,
            cleanup_mode: CleanupMode::DeleteSnapshotOnly,
        };
        let age_res = service.enforce_retention(&age_policy).await.unwrap();
        assert_eq!(age_res.deleted_events, 0);
        assert_eq!(age_res.deleted_snapshots, 1);
        assert_eq!(age_res.freed_bytes, chunk.len() as u64);
        assert!(!old_file.exists());
        assert!(mid_file.exists());
        assert!(new_file.exists());
        assert!(service.get_event_snapshot(old_ev.id).await.unwrap().is_none());

        // Storage limit (1 MB) trims mid_ev snapshot while keeping all 3 rows and objects
        let size_policy = EventRetentionConfig {
            max_storage_mb: 1,
            max_age_days: 0,
            cleanup_mode: CleanupMode::DeleteSnapshotOnly,
        };
        let size_res = service.enforce_retention(&size_policy).await.unwrap();
        assert_eq!(size_res.deleted_events, 0);
        assert_eq!(size_res.deleted_snapshots, 1);
        assert!(!mid_file.exists());
        assert!(new_file.exists());

        let page = service.list_events(&EventFilter::default(), 1, 10).await.unwrap();
        assert_eq!(page.total, 3);
        let newest = &page.events[0];
        let middle = &page.events[1];
        let oldest = &page.events[2];
        assert!(newest.snapshot_path.is_some());
        assert_eq!(newest.snapshot_size_bytes, chunk.len() as u64);
        assert!(middle.snapshot_path.is_none());
        assert_eq!(middle.snapshot_size_bytes, 0);
        assert_eq!(middle.objects.len(), 1);
        assert!(oldest.snapshot_path.is_none());
        assert_eq!(oldest.snapshot_size_bytes, 0);

        let stats = service.get_stats(size_policy.clone()).await.unwrap();
        assert_eq!(stats.total_events, 3);
        assert_eq!(stats.snapshots_count, 1);
        assert_eq!(stats.total_snapshot_bytes, chunk.len() as u64);

        // Manual purge_events(..., true) with DeleteSnapshotOnly clears last snapshot
        let purge_snap_res = service.purge_events(&size_policy, true).await.unwrap();
        assert_eq!(purge_snap_res.deleted_events, 0);
        assert_eq!(purge_snap_res.deleted_snapshots, 1);
        assert!(!new_file.exists());
        assert_eq!(service.list_events(&EventFilter::default(), 1, 10).await.unwrap().total, 3);

        // Manual purge_events(..., true) with DeleteAll deletes all remaining rows
        let delete_all_policy = EventRetentionConfig {
            max_storage_mb: 1024,
            max_age_days: 30,
            cleanup_mode: CleanupMode::DeleteAll,
        };
        let purge_all_res = service.purge_events(&delete_all_policy, true).await.unwrap();
        assert_eq!(purge_all_res.deleted_events, 3);
        assert_eq!(purge_all_res.deleted_snapshots, 0);
        assert_eq!(service.list_events(&EventFilter::default(), 1, 10).await.unwrap().total, 0);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_event_service_enforce_retention_continues_past_missing_snapshot_batch() {
        use app_core::domain::config::{CleanupMode, EventRetentionConfig};
        use chrono::Duration;

        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let temp_dir = std::env::temp_dir().join(format!(
            "oet_event_retention_missing_batch_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let service = EventService::new(store, &temp_dir);
        let base_ts = Utc::now() - Duration::days(10);
        let missing_chunk = vec![0xCCu8; 15 * 1024]; // 15 KB each

        // 105 old events (>1 batch of 100) whose snapshot files are missing on disk
        for idx in 0..105 {
            let ev = service
                .persist_camera_event(&make_camera_event(
                    1,
                    "Front",
                    CameraEventType::Motion,
                    base_ts + Duration::seconds(idx),
                    missing_chunk.clone(),
                ))
                .await
                .unwrap();
            let path = temp_dir.join(ev.snapshot_path.as_ref().unwrap());
            std::fs::remove_file(path).unwrap();
        }

        // Two newer events (600 KB each) whose snapshots exist on disk
        let existing_chunk = vec![0xDDu8; 600 * 1024];
        let older_existing = service
            .persist_camera_event(&make_camera_event(
                1,
                "Front",
                CameraEventType::Motion,
                Utc::now() - Duration::days(2),
                existing_chunk.clone(),
            ))
            .await
            .unwrap();
        let newer_existing = service
            .persist_camera_event(&make_camera_event(
                1,
                "Front",
                CameraEventType::Motion,
                Utc::now() - Duration::days(1),
                existing_chunk.clone(),
            ))
            .await
            .unwrap();

        let older_existing_file = temp_dir.join(older_existing.snapshot_path.as_ref().unwrap());
        let newer_existing_file = temp_dir.join(newer_existing.snapshot_path.as_ref().unwrap());
        assert!(older_existing_file.exists() && newer_existing_file.exists());

        let policy = EventRetentionConfig {
            max_storage_mb: 1,
            max_age_days: 0,
            cleanup_mode: CleanupMode::DeleteSnapshotOnly,
        };
        let res = service.enforce_retention(&policy).await.unwrap();

        // Batch 1 (100 missing files) cleared DB bytes; loop must continue to prune older_existing
        assert_eq!(res.deleted_events, 0);
        assert_eq!(res.deleted_snapshots, 1);
        assert_eq!(res.freed_bytes, existing_chunk.len() as u64);
        assert!(!older_existing_file.exists());
        assert!(newer_existing_file.exists());

        let stats = service.get_stats(policy).await.unwrap();
        assert_eq!(stats.total_events, 107);
        assert_eq!(stats.snapshots_count, 1);
        assert_eq!(stats.total_snapshot_bytes, existing_chunk.len() as u64);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
