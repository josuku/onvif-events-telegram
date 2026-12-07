use app_services::DailyReportService;
use repository::memory_repository::MemoryRepository;
use std::sync::Arc;
use tracing::error;

const DAILY_REPORT_CHECK_INTERVAL_SECS: u64 = 15;

/// Initializes the SQLite daily report ledger on startup or catches up yesterday's
/// report once if the service was offline across local midnight.
pub async fn init_daily_report(service: &DailyReportService) {
    if let Err(err) = service.initialize_or_catch_up().await {
        error!("Failed to initialize or catch up daily report: {}", err);
    }
}

/// Checks for local calendar date rollover and dispatches yesterday's SQLite-backed
/// daily report at most once per local date.
pub async fn manage_daily_report(service: &DailyReportService) {
    if let Err(err) = service.process_pending_report().await {
        error!("Failed to process daily report: {}", err);
    }
}

/// Computes the polling interval for the independent daily report loop.
pub async fn daily_report_poll_interval(repository: &MemoryRepository) -> tokio::time::Duration {
    let polling_seconds = repository.get_config().await.polling_seconds;
    tokio::time::Duration::from_secs(polling_seconds.max(DAILY_REPORT_CHECK_INTERVAL_SECS))
}

/// Runs startup daily-report initialization/catch-up once and then polls on a bounded
/// interval independently of ONVIF `PullMessages` polling so midnight FFmpeg encoding
/// or Telegram video uploads never stall camera event detection.
pub async fn start_daily_report_loop(
    service: Arc<DailyReportService>,
    repository: Arc<MemoryRepository>,
) {
    init_daily_report(&service).await;
    loop {
        tokio::time::sleep(daily_report_poll_interval(&repository).await).await;
        manage_daily_report(&service).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::{
        ChatId, MessageId,
        domain::config::{BotConfig, DetectorConfig},
        traits::notifier::Notifier,
    };
    use async_trait::async_trait;
    use chrono::{DateTime, Utc};
    use repository::db_store::DbStore;

    struct NoopNotifier;

    #[async_trait]
    impl Notifier for NoopNotifier {
        async fn send_text_message(&self, _: String, _: Vec<ChatId>) {}
        async fn send_picture_message(
            &self,
            _: &str,
            _: Vec<u8>,
            _: ChatId,
            _: app_core::CameraId,
            _: &DateTime<Utc>,
        ) -> anyhow::Result<()> {
            Ok(())
        }
        async fn send_text_with_picture_message(
            &self,
            _: String,
            _: Vec<u8>,
            _: Vec<ChatId>,
            _: app_core::CameraId,
            _: &DateTime<Utc>,
        ) {
        }
        async fn send_video_message(
            &self,
            _: &str,
            _: ChatId,
            _: Option<MessageId>,
            _: Option<&str>,
        ) -> anyhow::Result<()> {
            Ok(())
        }
        async fn send_text_message_with_buttons(
            &self,
            _: String,
            _: Vec<Vec<(String, String)>>,
            _: ChatId,
        ) -> anyhow::Result<()> {
            Ok(())
        }
    }

    fn make_repo(polling_seconds: u64) -> (Arc<DbStore>, Arc<MemoryRepository>) {
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let repo = Arc::new(MemoryRepository::new(
            BotConfig {
                polling_seconds,
                between_seconds: 300,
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
        (store, repo)
    }

    #[tokio::test]
    async fn daily_report_loop_seeds_on_startup_stays_pending_and_bounds_interval() {
        let (store, repo) = make_repo(1);
        assert_eq!(
            daily_report_poll_interval(&repo).await,
            tokio::time::Duration::from_secs(DAILY_REPORT_CHECK_INTERVAL_SECS)
        );
        repo.config_polling_seconds(45, 0).await;
        assert_eq!(
            daily_report_poll_interval(&repo).await,
            tokio::time::Duration::from_secs(45)
        );

        let service = Arc::new(DailyReportService::new(
            repo.clone(),
            Arc::new(NoopNotifier),
        ));
        let handle = tokio::spawn(start_daily_report_loop(service, repo));

        // Give the spawned loop a moment to run init_daily_report and enter sleep.
        tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;
        assert!(!handle.is_finished(), "daily report loop must never exit early");
        assert!(
            store
                .get_latest_sent_daily_report_date()
                .unwrap()
                .is_some(),
            "startup init_daily_report should seed baseline"
        );
        handle.abort();
    }
}
