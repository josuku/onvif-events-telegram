mod app_command_processor;
mod daily_report;
mod detection_checker;
mod manual_detection_checker;
mod subscription_manager;

use crate::app_command_processor::AppCommandProcessor;
use crate::daily_report::{init_daily_report, manage_daily_report};
use crate::detection_checker::check_for_detections_in_cameras;
use crate::manual_detection_checker::start_manual_detection_loop;
use crate::subscription_manager::{close_subscriptions, renew_subscriptions};
use app_core::domain::config::AppConfig;
use app_core::domain::event_bus::EventBus;
use app_core::traits::object_detector::ObjectDetector;
use app_core::traits::{command_processor::CommandProcessor, notifier::Notifier};
use repository::db_store::DbStore;
use repository::memory_repository::MemoryRepository;
use std::{process::exit, sync::Arc};
use telegram::{telegram_bot::TelegramBot, telegram_notifier::TelegramNotifier};
use tokio::sync::Mutex;
use tokio::{select, signal};
use tracing::{error, info};
use tracing_appender::non_blocking;
use tracing_subscriber::{fmt, layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};
use ultralytics_detector::UltralyticsDetector;

#[tokio::main]
async fn main() {
    let _logging_guard = init_logging().expect("cannot initialize guard");

    let config = read_config();

    info!("START Application with config {:?}", config);

    let event_bus = Arc::new(EventBus::new(100));

    let repo_store = Arc::new(DbStore::new());
    repo_store.create_tables();
    let event_service = Arc::new(app_services::EventService::new(
        repo_store.clone(),
        &config.events.snapshots_dir,
    ));
    let event_persister = app_services::EventPersister::new(&event_bus, event_service.clone());
    let repository = Arc::new(MemoryRepository::new(config.bot_config, repo_store));
    repository
        .load_from_store()
        .await
        .expect("cannot load from store");

    let notifier: Arc<dyn Notifier> = Arc::new(TelegramNotifier::new(
        config.telegram.bot_token.clone(),
        repository.clone(),
    ));

    let object_detector: Arc<Mutex<dyn ObjectDetector>> = Arc::new(Mutex::new(
        UltralyticsDetector::new("./models/yolo11n.onnx").expect("cannot create object detector"),
    ));

    let auth_service = Arc::new(app_services::AuthService::new(config.http.auth.clone()));
    let stream_manager = Arc::new(app_services::StreamManager::new(
        repository.clone(),
        config.http.streaming.clone(),
    ));
    let camera_service = Arc::new(app_services::CameraService::with_stream_manager(
        repository.clone(),
        stream_manager.clone(),
    ));
    let media_service = Arc::new(app_services::MediaService::with_playback_config(
        repository.clone(),
        object_detector.clone(),
        config.http.recording_playback.clone(),
    ));
    let config_service = Arc::new(app_services::ConfigService::new(repository.clone()));
    let timelapse_service = Arc::new(app_services::TimelapseService::new(
        repository.clone(),
        media_service.clone(),
        &config.timelapse.dir,
    ));
    let daily_report_service = Arc::new(app_services::DailyReportService::with_timelapse(
        repository.clone(),
        notifier.clone(),
        timelapse_service.clone(),
    ));

    let app_command_processor: Arc<dyn CommandProcessor> = Arc::new(AppCommandProcessor::new(
        repository.clone(),
        notifier.clone(),
        camera_service.clone(),
        media_service.clone(),
        config_service.clone(),
        timelapse_service.clone(),
    ));

    let telegram_bot = Arc::new(TelegramBot::new(
        config.telegram.bot_token.clone(),
        config.telegram.user_ids.clone(),
        app_command_processor,
        notifier.clone(),
        event_bus.clone(),
        repository.clone(),
    ));

    let http_state = api_http::state::AppState {
        auth_service: auth_service.clone(),
        camera_service: camera_service.clone(),
        media_service: media_service.clone(),
        config_service: config_service.clone(),
        stream_manager,
        event_service: event_service.clone(),
        timelapse_service: timelapse_service.clone(),
    };

    let http_config = config.http.clone();

    select! {
        _ = start_bot(telegram_bot) => (),
        _ = start_http_server(http_state, http_config) => (),
        _ = start_event_persister(event_persister) => (),
        _ = start_event_retention_worker(event_service, repository.clone()) => (),
        _ = start_polling(daily_report_service, repository.clone(), event_bus.clone(), object_detector.clone(), media_service.clone()) => (),
        _ = start_manual_detection_loop(repository.clone(), event_bus.clone(), object_detector, media_service.clone()) => (),
        _ = start_timelapse_capture_loop(timelapse_service.clone(), repository.clone()) => (),
        _ = start_timelapse_retention_worker(timelapse_service, repository.clone()) => (),
        _ = renew_subscriptions(repository.clone()) => (),
        _ = shutdown_signal() => {
            close_subscriptions(repository).await;
            info!("Closing app")
        },
    }
}

async fn start_http_server(
    state: api_http::state::AppState,
    config: app_core::domain::config::HttpConfig,
) {
    if !config.enabled {
        info!("HTTP API is disabled in configuration");
        std::future::pending::<()>().await;
        return;
    }
    let addr: std::net::SocketAddr = format!("{}:{}", config.host, config.port)
        .parse()
        .expect("Valid HTTP host:port socket address");

    if let Err(err) = api_http::run_server(state, addr).await {
        error!("HTTP API server error: {}", err);
        std::future::pending::<()>().await;
    }
}

async fn start_event_persister(persister: app_services::EventPersister) {
    persister.run().await;
    error!("EventPersister stopped unexpectedly; keeping branch pending");
    std::future::pending::<()>().await;
}

const EVENT_RETENTION_INTERVAL_SECS: u64 = 300;

async fn start_event_retention_worker(
    event_service: Arc<app_services::EventService>,
    repository: Arc<MemoryRepository>,
) {
    loop {
        let policy = repository.get_config().await.events;
        match event_service.enforce_retention(&policy).await {
            Ok(result) => {
                if result.deleted_events > 0 || result.deleted_snapshots > 0 {
                    info!(
                        "Event retention cleanup completed: deleted_events={} deleted_snapshots={} freed_bytes={}",
                        result.deleted_events, result.deleted_snapshots, result.freed_bytes
                    );
                }
            }
            Err(err) => {
                error!("Event retention cleanup failed: {}", err);
            }
        }
        tokio::time::sleep(tokio::time::Duration::from_secs(
            EVENT_RETENTION_INTERVAL_SECS,
        ))
        .await;
    }
}

async fn start_timelapse_capture_loop(
    timelapse_service: Arc<app_services::TimelapseService>,
    repository: Arc<MemoryRepository>,
) {
    let config_notify = repository.config_changed_notifier();
    loop {
        let notified = config_notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();

        let tl_cfg = repository.get_config().await.timelapse;
        if !tl_cfg.enable {
            notified.await;
            continue;
        }

        let now = chrono::Local::now();
        let next_slot = app_core::domain::timelapse::next_aligned_capture_slot(
            now,
            tl_cfg.interval_minutes,
        );
        let wait_duration = (next_slot - now)
            .to_std()
            .unwrap_or_else(|_| std::time::Duration::from_secs(1));

        info!(
            "Next timelapse capture slot at {} (in {}s, interval={}m)",
            next_slot.format("%Y-%m-%d %H:%M:%S"),
            wait_duration.as_secs(),
            tl_cfg.interval_minutes
        );

        tokio::select! {
            _ = tokio::time::sleep(wait_duration) => {
                if repository.get_config().await.timelapse.enable {
                    let summary = timelapse_service.capture_scheduled_snapshots().await;
                    info!(
                        "Timelapse capture slot complete: attempted={} captured={} failed={}",
                        summary.attempted, summary.captured, summary.failed
                    );
                }
            }
            _ = &mut notified => {
                info!("Timelapse config changed; recalculating next capture slot");
            }
        }
    }
}

const TIMELAPSE_RETENTION_INTERVAL_SECS: u64 = 3600;

async fn start_timelapse_retention_worker(
    timelapse_service: Arc<app_services::TimelapseService>,
    repository: Arc<MemoryRepository>,
) {
    loop {
        let retention_days = repository.get_config().await.timelapse.retention_days;
        if let Err(err) = timelapse_service.enforce_retention(retention_days).await {
            error!("Timelapse retention cleanup failed: {}", err);
        }
        tokio::time::sleep(tokio::time::Duration::from_secs(
            TIMELAPSE_RETENTION_INTERVAL_SECS,
        ))
        .await;
    }
}

fn read_config() -> AppConfig {
    let args: Vec<String> = std::env::args().collect();
    if args.len() != 2 {
        error!("onvif events telegram: use CONFIG_FILE");
        exit(1);
    }
    let config_content = std::fs::read_to_string(&args[1]).expect("Could not read config");
    serde_yaml::from_str(&config_content).expect("Config file parsed")
}

async fn start_bot(telegram_bot: Arc<TelegramBot>) {
    telegram_bot.start().await;
}

async fn start_polling(
    daily_report_service: Arc<app_services::DailyReportService>,
    repository: Arc<MemoryRepository>,
    event_bus: Arc<EventBus>,
    object_detector: Arc<Mutex<dyn ObjectDetector>>,
    media_service: Arc<app_services::MediaService>,
) {
    init_daily_report(&daily_report_service).await;
    loop {
        check_for_detections_in_cameras(
            repository.clone(),
            event_bus.clone(),
            object_detector.clone(),
            media_service.clone(),
        )
        .await;
        manage_daily_report(&daily_report_service).await;

        tokio::time::sleep(tokio::time::Duration::from_secs(
            repository.get_config().await.polling_seconds,
        ))
        .await;
    }
}

pub fn init_logging() -> anyhow::Result<tracing_appender::non_blocking::WorkerGuard> {
    std::fs::create_dir_all("logs")?;

    let file_appender = tracing_appender::rolling::RollingFileAppender::builder()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix("onvif-events.log")
        .max_log_files(30)
        .build("logs")?;

    let (writer, guard) = non_blocking(file_appender);

    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    let console_layer = fmt::layer()
        .pretty()
        .with_writer(std::io::stdout)
        .with_file(true)
        .with_line_number(true)
        .with_thread_ids(false)
        .with_ansi(true);

    let file_layer = fmt::layer()
        .with_writer(writer)
        .with_ansi(false)
        .with_target(false)
        .with_file(true)
        .with_line_number(true);

    tracing_subscriber::registry()
        .with(filter)
        .with(console_layer)
        .with(file_layer)
        .init();

    tracing::info!("logging initialized");

    Ok(guard)
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};

        let mut sigterm =
            signal(SignalKind::terminate()).expect("Failed to install SIGTERM handler");

        tokio::select! {
            _ = signal::ctrl_c() => {
                info!("Received Ctrl+C");
            }
            _ = sigterm.recv() => {
                info!("Received SIGTERM");
            }
        }
    }

    #[cfg(not(unix))]
    {
        signal::ctrl_c().await.expect("Failed to listen for Ctrl+C");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_config_yaml_example_parses_into_app_config() {
        let raw = include_str!("../../config.yaml.example");
        let cfg: AppConfig =
            serde_yaml::from_str(raw).expect("config.yaml.example should parse as AppConfig");
        assert_eq!(cfg.events.snapshots_dir, "./data/snapshots");
        assert_eq!(cfg.http.recording_playback.window_seconds, 120);
        assert_eq!(cfg.http.recording_playback.prefetch_lead_seconds, 20);
        assert_eq!(cfg.http.recording_playback.cache_dir, "data/playback_cache");
        assert_eq!(cfg.http.recording_playback.cache_max_mb, 500);
        assert_eq!(cfg.http.recording_playback.cache_ttl_minutes, 30);
        assert_eq!(cfg.bot_config.events.max_storage_mb, 1024);
        assert_eq!(cfg.bot_config.events.max_age_days, 30);
        assert_eq!(
            cfg.bot_config.events.cleanup_mode,
            app_core::domain::config::CleanupMode::DeleteAll
        );
        assert_eq!(cfg.timelapse.dir, "./data/timelapse");
        assert_eq!(
            cfg.bot_config.timelapse,
            app_core::domain::config::TimelapseConfig::default()
        );
    }
}
