use app_services::DailyReportService;
use tracing::error;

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
