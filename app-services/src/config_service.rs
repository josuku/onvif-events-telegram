use anyhow::Result;
use app_core::domain::{
    config::{BotConfig, CleanupMode, TimelapseConfig, TimelapseConfigUpdate},
    object::ObjectClass,
};
use repository::memory_repository::MemoryRepository;
use std::sync::Arc;
use tracing::info;

pub struct ConfigService {
    repository: Arc<MemoryRepository>,
}

impl ConfigService {
    pub fn new(repository: Arc<MemoryRepository>) -> Self {
        Self { repository }
    }

    pub async fn get_config(&self) -> BotConfig {
        self.repository.get_config().await
    }

    pub async fn get_available_detector_types(&self) -> Vec<ObjectClass> {
        self.repository.get_detector_types().await
    }

    pub async fn reset_config(&self) -> BotConfig {
        info!("Resetting configuration to default");
        self.repository.reset_config().await;
        self.repository.get_config().await
    }

    pub async fn set_polling_seconds(&self, seconds: u64) -> Result<()> {
        info!("Updating polling seconds to {}", seconds);
        self.repository.config_polling_seconds(seconds, 0).await;
        Ok(())
    }

    pub async fn set_between_seconds(&self, seconds: u64) -> Result<()> {
        info!("Updating between seconds to {}", seconds);
        self.repository.config_between_seconds(seconds, 0).await;
        Ok(())
    }

    pub async fn set_send_errors(&self, send_errors: bool) -> Result<()> {
        info!("Updating send_errors to {}", send_errors);
        self.repository.config_send_errors(send_errors, 0).await;
        Ok(())
    }

    pub async fn set_auto_renewal(&self, enable: bool) -> Result<()> {
        info!("Updating auto_renewal to {}", enable);
        self.repository.config_auto_renewal(enable, 0).await;
        Ok(())
    }

    pub async fn set_recording_clip(&self, seconds: u64) -> Result<()> {
        info!("Updating recording clip duration to {}s", seconds);
        self.repository.config_recording_clip(seconds, 0).await;
        Ok(())
    }

    pub async fn set_detector_enable(&self, enable: bool) -> Result<()> {
        info!("Updating detector enable to {}", enable);
        self.repository.config_detector_enable(enable, 0).await;
        Ok(())
    }

    pub async fn set_detector_min_confidence(&self, confidence: f32) -> Result<()> {
        info!("Updating detector min_confidence to {}", confidence);
        self.repository
            .config_detector_min_confidence(confidence, 0)
            .await;
        Ok(())
    }

    pub async fn set_detector_types(&self, types: Vec<ObjectClass>) -> Result<()> {
        info!("Updating detector types to {:?}", types);
        self.repository.config_detector_types(types, 0).await;
        Ok(())
    }

    pub async fn set_manual_detection(
        &self,
        enable: bool,
        interval: Option<u64>,
        types: Option<Vec<ObjectClass>>,
    ) -> Result<()> {
        info!(
            "Updating manual detection enable:{} interval:{:?} types:{:?}",
            enable, interval, types
        );
        self.repository
            .config_manual_detection(enable, interval, types, 0)
            .await;
        Ok(())
    }

    pub async fn set_events_retention(
        &self,
        max_storage_mb: Option<u64>,
        max_age_days: Option<u64>,
        cleanup_mode: Option<CleanupMode>,
    ) -> Result<()> {
        info!(
            "Updating events retention max_storage_mb:{:?} max_age_days:{:?} cleanup_mode:{:?}",
            max_storage_mb, max_age_days, cleanup_mode
        );
        self.repository
            .config_events_retention(max_storage_mb, max_age_days, cleanup_mode, 0)
            .await;
        Ok(())
    }

    pub async fn set_timelapse_config(
        &self,
        update: TimelapseConfigUpdate,
    ) -> Result<TimelapseConfig> {
        let mut updated = self.repository.get_config().await.timelapse;
        updated.apply_update(&update);
        updated.validate()?;
        info!(
            "Updating timelapse config: enable={} send_in_daily_report={} interval_minutes={} target_duration_secs={} retention_days={}",
            updated.enable,
            updated.send_in_daily_report,
            updated.interval_minutes,
            updated.target_duration_per_camera_seconds,
            updated.retention_days
        );
        self.repository.config_timelapse(updated.clone(), 0).await;
        Ok(updated)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::domain::config::{DetectorConfig, TimelapseConfig};
    use repository::db_store::DbStore;

    fn make_config_service() -> (Arc<DbStore>, ConfigService) {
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
                timelapse: TimelapseConfig::default(),
            },
            store.clone(),
        ));
        (store, ConfigService::new(repo))
    }

    #[tokio::test]
    async fn test_set_timelapse_config_validates_bounds_and_persists() {
        let (store, service) = make_config_service();

        // Reject out-of-range interval (< 5 or > 180)
        assert!(
            service
                .set_timelapse_config(TimelapseConfigUpdate {
                    enable: Some(true),
                    interval_minutes: Some(4),
                    ..Default::default()
                })
                .await
                .is_err()
        );
        assert!(
            service
                .set_timelapse_config(TimelapseConfigUpdate {
                    interval_minutes: Some(181),
                    ..Default::default()
                })
                .await
                .is_err()
        );
        // Reject out-of-range target duration (< 3 or > 60)
        assert!(
            service
                .set_timelapse_config(TimelapseConfigUpdate {
                    target_duration_per_camera_seconds: Some(2),
                    ..Default::default()
                })
                .await
                .is_err()
        );
        assert!(
            service
                .set_timelapse_config(TimelapseConfigUpdate {
                    target_duration_per_camera_seconds: Some(61),
                    ..Default::default()
                })
                .await
                .is_err()
        );

        // Unchanged after failed validations
        assert!(!service.get_config().await.timelapse.enable);

        let updated = service
            .set_timelapse_config(TimelapseConfigUpdate {
                enable: Some(true),
                send_in_daily_report: Some(false),
                interval_minutes: Some(15),
                target_duration_per_camera_seconds: Some(20),
                retention_days: Some(0),
            })
            .await
            .unwrap();
        assert_eq!(
            updated,
            TimelapseConfig {
                enable: true,
                send_in_daily_report: false,
                interval_minutes: 15,
                target_duration_per_camera_seconds: 20,
                retention_days: 0,
            }
        );
        assert_eq!(store.get_config().unwrap().unwrap().timelapse, updated);
    }
}
