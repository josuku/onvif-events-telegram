use crate::timelapse_service::TimelapseService;
use anyhow::Result;
use app_core::{
    CameraId,
    domain::{
        camera::{CameraData, CameraEventType},
        daily_report::{DailyCameraEventSummary, local_day_utc_window},
    },
    traits::notifier::Notifier,
};
use chrono::{DateTime, Local, NaiveDate, TimeZone, Utc};
use repository::memory_repository::MemoryRepository;
use std::{collections::HashMap, sync::Arc};
use tokio::sync::Mutex;
use tracing::{error, info, warn};

const TOP_OBJECT_CLASSES_LIMIT: usize = 5;

/// Application service orchestrating SQLite-backed daily report aggregation,
/// formatting, restart catch-up, and idempotent delivery.
pub struct DailyReportService {
    repository: Arc<MemoryRepository>,
    notifier: Arc<dyn Notifier>,
    timelapse_service: Option<Arc<TimelapseService>>,
    process_lock: Mutex<()>,
}

impl DailyReportService {
    pub fn new(repository: Arc<MemoryRepository>, notifier: Arc<dyn Notifier>) -> Self {
        Self {
            repository,
            notifier,
            timelapse_service: None,
            process_lock: Mutex::new(()),
        }
    }

    pub fn with_timelapse(
        repository: Arc<MemoryRepository>,
        notifier: Arc<dyn Notifier>,
        timelapse_service: Arc<TimelapseService>,
    ) -> Self {
        Self {
            repository,
            notifier,
            timelapse_service: Some(timelapse_service),
            process_lock: Mutex::new(()),
        }
    }

    /// Initializes the daily report ledger on a fresh database (seeding yesterday so
    /// the first report waits for the next local midnight) or catches up yesterday's
    /// report once if the service restarted after midnight.
    pub async fn initialize_or_catch_up(&self) -> Result<bool> {
        self.initialize_or_catch_up_at(Local::now()).await
    }

    pub async fn initialize_or_catch_up_at<Tz: TimeZone>(
        &self,
        now: DateTime<Tz>,
    ) -> Result<bool> {
        self.run_daily_report_check_at(now, true).await
    }

    /// Checks whether yesterday's local calendar day still needs a daily report and
    /// sends it once if not yet recorded in SQLite `daily_reports`.
    pub async fn process_pending_report(&self) -> Result<bool> {
        self.process_pending_report_at(Local::now()).await
    }

    pub async fn process_pending_report_at<Tz: TimeZone>(
        &self,
        now: DateTime<Tz>,
    ) -> Result<bool> {
        self.run_daily_report_check_at(now, false).await
    }

    async fn run_daily_report_check_at<Tz: TimeZone>(
        &self,
        now: DateTime<Tz>,
        log_seed: bool,
    ) -> Result<bool> {
        let _guard = self.process_lock.lock().await;
        let Some(yesterday) = now.date_naive().pred_opt() else {
            return Ok(false);
        };
        let yesterday_str = yesterday.format("%Y-%m-%d").to_string();
        let now_utc = now.with_timezone(&Utc);

        if self
            .repository
            .db_store()
            .seed_daily_report_baseline_if_empty(&yesterday_str, now_utc)?
        {
            if log_seed {
                info!(
                    "Seeded initial daily report baseline for {} (waiting until next local midnight)",
                    yesterday_str
                );
            }
            return Ok(false);
        }

        self.process_pending_report_locked(&now, yesterday, &yesterday_str)
            .await
    }

    async fn cleanup_skipped_ephemeral_timelapse(
        &self,
        retention_days: u64,
        has_timelapse: bool,
        date_str: &str,
    ) {
        if retention_days == 0
            && has_timelapse
            && let Some(tl) = &self.timelapse_service
            && let Err(err) = tl.delete_timelapse_video(date_str).await
        {
            warn!(
                "Failed deleting immediate-retention timelapse for {}: {}",
                date_str, err
            );
        }
    }

    async fn process_pending_report_locked<Tz: TimeZone>(
        &self,
        now: &DateTime<Tz>,
        yesterday: NaiveDate,
        yesterday_str: &str,
    ) -> Result<bool> {
        let db = self.repository.db_store();
        let Some(latest_sent) = db.get_latest_sent_daily_report_date()? else {
            return Ok(false);
        };

        if yesterday_str <= latest_sent.as_str() || db.is_daily_report_sent(yesterday_str)? {
            return Ok(false);
        }

        let Some((from_utc, to_utc)) = local_day_utc_window(yesterday, &now.timezone()) else {
            warn!("Could not resolve UTC window for local date {}", yesterday_str);
            return Ok(false);
        };

        let chat_ids = self.repository.get_daily_report_subscriptors().await;
        let now_utc = now.with_timezone(&Utc);
        let tl_cfg = self.repository.get_config().await.timelapse;

        let timelapse_record = if tl_cfg.enable
            && let Some(tl) = &self.timelapse_service
        {
            match tl
                .generate_timelapse_with_today(yesterday, now.date_naive())
                .await
            {
                Ok(record) => record,
                Err(err) => {
                    error!(
                        "Failed generating daily timelapse for {}: {}",
                        yesterday_str, err
                    );
                    None
                }
            }
        } else {
            None
        };

        if chat_ids.is_empty() {
            self.cleanup_skipped_ephemeral_timelapse(
                tl_cfg.retention_days,
                timelapse_record.is_some(),
                yesterday_str,
            )
            .await;
            db.mark_daily_report_sent(yesterday_str, now_utc)?;
            return Ok(false);
        }

        let summaries = db.get_daily_event_summaries(from_utc, to_utc)?;
        let cameras = self.repository.get_sorted_cameras().await;
        let report = Self::format_daily_report(yesterday, now_utc, &cameras, &summaries);

        info!("Sending daily report for {}", yesterday_str);
        self.notifier
            .send_text_message_checked(report, chat_ids.clone())
            .await?;

        if let Some(tl) = &self.timelapse_service {
            if tl_cfg.enable
                && let Some(ref record) = timelapse_record
            {
                if tl_cfg.send_in_daily_report {
                    if let Err(err) = tl
                        .deliver_timelapse_video(
                            &*self.notifier,
                            record,
                            &chat_ids,
                            tl_cfg.retention_days,
                        )
                        .await
                    {
                        error!(
                            "Failed delivering daily timelapse for {}: {}",
                            yesterday_str, err
                        );
                    }
                } else {
                    self.cleanup_skipped_ephemeral_timelapse(
                        tl_cfg.retention_days,
                        true,
                        yesterday_str,
                    )
                    .await;
                }
            }

            if tl_cfg.retention_days > 0
                && let Err(err) = tl
                    .enforce_retention_at(tl_cfg.retention_days, now.date_naive())
                    .await
            {
                warn!("Timelapse retention cleanup failed during rollover: {}", err);
            }
        }

        db.mark_daily_report_sent(yesterday_str, now_utc)?;
        Ok(true)
    }

    pub fn format_daily_report(
        report_date: NaiveDate,
        now_utc: DateTime<Utc>,
        cameras: &[CameraData],
        summaries: &HashMap<CameraId, DailyCameraEventSummary>,
    ) -> String {
        let mut report = format!("Daily report {}\n", report_date);

        for camera in cameras {
            let summary = summaries.get(&camera.id);
            let total = summary.map(|s| s.total_events).unwrap_or(0);
            let event_word = if total == 1 { "event" } else { "events" };
            let breakdown = summary
                .filter(|s| s.total_events > 0)
                .map(format_camera_breakdown)
                .unwrap_or_default();

            let status = if camera.onvif_client.connected() {
                ""
            } else {
                "\n (disconnected)"
            };
            let last_sync = camera
                .status
                .last_polling
                .map(|ts| format!("\n   (sync: {})", time_ago(now_utc, ts)))
                .unwrap_or_default();

            report.push_str(&format!(
                " - Camera {}-{}: {} {}{}{}{}\n",
                camera.id, camera.name, total, event_word, breakdown, status, last_sync,
            ));
        }

        report
    }
}

fn format_camera_breakdown(summary: &DailyCameraEventSummary) -> String {
    let mut type_parts = Vec::new();
    for (event_type, label) in [
        (CameraEventType::Motion, "motion"),
        (CameraEventType::Tamper, "tamper"),
        (CameraEventType::ManualDetection, "manual"),
    ] {
        if let Some(&count) = summary.by_event_type.get(&event_type)
            && count > 0
        {
            type_parts.push(format!("{label}: {count}"));
        }
    }

    let mut sections = Vec::new();
    if !type_parts.is_empty() {
        sections.push(type_parts.join(", "));
    }

    if !summary.by_object_class.is_empty() {
        let top_objects: Vec<String> = summary
            .by_object_class
            .iter()
            .take(TOP_OBJECT_CLASSES_LIMIT)
            .map(|(class, count)| format!("{class} {count}"))
            .collect();
        let remaining = summary
            .by_object_class
            .len()
            .saturating_sub(TOP_OBJECT_CLASSES_LIMIT);
        let suffix = if remaining > 0 {
            format!(" (+{remaining} more)")
        } else {
            String::new()
        };
        sections.push(format!("objects: {}{}", top_objects.join(", "), suffix));
    }

    if sections.is_empty() {
        String::new()
    } else {
        format!(" ({})", sections.join("; "))
    }
}

fn time_ago(to: DateTime<Utc>, from: DateTime<Utc>) -> String {
    let duration = to.signed_duration_since(from);
    let secs = duration.num_seconds().max(0);
    if secs < 60 {
        format!("{secs} secs ago")
    } else if duration.num_minutes() < 60 {
        format!("{} mins ago", duration.num_minutes())
    } else if duration.num_hours() < 24 {
        format!("{} hours ago", duration.num_hours())
    } else {
        format!("{} days ago", duration.num_days())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::{
        ChatId, MessageId,
        domain::{
            camera::{
                CameraConnectionData, CameraStatus, DeviceInfo, OnvifCameraEvent, SnapshotMethod,
            },
            config::{BotConfig, DetectorConfig},
            event::NewStoredEvent,
            object::{BoundingBox, Object, ObjectClass},
        },
        traits::onvif_camera_client::OnvifCameraClient,
    };
    use async_trait::async_trait;
    use chrono::FixedOffset;
    use repository::db_store::DbStore;

    struct MockOnvifClient {
        connected: bool,
    }

    #[async_trait]
    impl OnvifCameraClient for MockOnvifClient {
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
            self.connected
        }
        fn get_connection_data(&self) -> CameraConnectionData {
            CameraConnectionData {
                uri: "http://127.0.0.1/onvif/device_service".to_string(),
                username: String::new(),
                password: String::new(),
            }
        }
        async fn create_user_and_fix_snapshot_uri(&self, _: &str, _: &str) -> anyhow::Result<String> {
            Ok(String::new())
        }
        async fn unsubscribe(&self) {}
        async fn renew_subscription(&self, _: &str) {}
        async fn get_device_info(&self) -> anyhow::Result<DeviceInfo> {
            anyhow::bail!("unused")
        }
    }

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct SentVideo {
        video_path: String,
        chat_id: ChatId,
        message_id: Option<MessageId>,
        caption: Option<String>,
    }

    #[derive(Default)]
    struct MockNotifier {
        sent_texts: Mutex<Vec<(String, Vec<ChatId>)>>,
        sent_videos: Mutex<Vec<SentVideo>>,
        fail_text_sends: std::sync::atomic::AtomicBool,
    }

    impl MockNotifier {
        async fn sent(&self) -> Vec<(String, Vec<ChatId>)> {
            self.sent_texts.lock().await.clone()
        }

        async fn sent_videos(&self) -> Vec<SentVideo> {
            self.sent_videos.lock().await.clone()
        }

        fn set_fail_text_sends(&self, fail: bool) {
            self.fail_text_sends
                .store(fail, std::sync::atomic::Ordering::SeqCst);
        }
    }

    #[async_trait]
    impl Notifier for MockNotifier {
        async fn send_text_message(&self, message: String, chat_ids: Vec<ChatId>) {
            self.sent_texts.lock().await.push((message, chat_ids));
        }

        async fn send_text_message_checked(
            &self,
            message: String,
            chat_ids: Vec<ChatId>,
        ) -> anyhow::Result<()> {
            if self
                .fail_text_sends
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                anyhow::bail!("simulated telegram send_message failure");
            }
            self.send_text_message(message, chat_ids).await;
            Ok(())
        }

        async fn send_picture_message(
            &self,
            _: &str,
            _: Vec<u8>,
            _: ChatId,
            _: CameraId,
            _: &DateTime<Utc>,
        ) -> anyhow::Result<()> {
            Ok(())
        }

        async fn send_text_with_picture_message(
            &self,
            _: String,
            _: Vec<u8>,
            _: Vec<ChatId>,
            _: CameraId,
            _: &DateTime<Utc>,
        ) {
        }

        async fn send_video_message(
            &self,
            video_path: &str,
            chat_id: ChatId,
            message_id: Option<MessageId>,
            caption: Option<&str>,
        ) -> anyhow::Result<()> {
            self.sent_videos.lock().await.push(SentVideo {
                video_path: video_path.to_string(),
                chat_id,
                message_id,
                caption: caption.map(str::to_string),
            });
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

    fn make_camera(
        id: CameraId,
        name: &str,
        connected: bool,
        last_polling: Option<DateTime<Utc>>,
    ) -> CameraData {
        CameraData {
            id,
            name: name.to_string(),
            address: format!("uuid:cam-{id}"),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Api,
            rtsp_uri: None,
            multi_channel_detection: false,
            timelapse_enabled: true,
            device_info: None,
            onvif_client: Arc::new(MockOnvifClient { connected }),
            api_camera_client: None,
            subscriptors: vec![],
            status: CameraStatus {
                last_polling,
                last_error: None,
                last_error_notified: false,
                last_notification_by_chat_id: HashMap::new(),
                event_subscription_failures: 0,
                api_snapshot_failures: 0,
            },
        }
    }

    fn make_obj(class: ObjectClass) -> Object {
        Object {
            class,
            confidence: 0.9,
            bbox: BoundingBox {
                x1: 0.0,
                y1: 0.0,
                x2: 10.0,
                y2: 10.0,
            },
        }
    }

    async fn make_test_env() -> (Arc<DbStore>, Arc<MemoryRepository>, Arc<MockNotifier>, DailyReportService) {
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let bot_config = BotConfig {
            polling_seconds: 1,
            between_seconds: 300,
            send_errors: false,
            auto_renewal: false,
            recording_clip: 15,
            detector: DetectorConfig {
                enable: false,
                min_confidence: 0.5,
                types: vec![],
            },
            manual_detection: Default::default(),
            events: Default::default(),
            timelapse: Default::default(),
        };
        let repo = Arc::new(MemoryRepository::new(bot_config, store.clone()));
        let notifier = Arc::new(MockNotifier::default());
        let service = DailyReportService::new(repo.clone(), notifier.clone());
        (store, repo, notifier, service)
    }

    #[tokio::test]
    async fn daily_report_queries_sqlite_events_and_formats_breakdown_with_status() {
        let (store, repo, notifier, service) = make_test_env().await;
        let tz = FixedOffset::east_opt(2 * 3600).unwrap();
        let day1 = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        let (day1_start, _) = local_day_utc_window(day1, &tz).unwrap();

        let day2_check = tz.with_ymd_and_hms(2026, 12, 7, 0, 0, 5).unwrap();
        let sync_cam1 = day2_check.with_timezone(&Utc) - chrono::Duration::minutes(3);
        let sync_cam2 = day2_check.with_timezone(&Utc) - chrono::Duration::seconds(10);

        repo.add_camera(make_camera(1, "Front", false, Some(sync_cam1)))
            .await
            .unwrap();
        repo.add_camera(make_camera(2, "Backyard", true, Some(sync_cam2)))
            .await
            .unwrap();
        repo.add_camera(make_camera(3, "Gate", true, None))
            .await
            .unwrap();
        repo.subscribe_to_daily_report(1001, true).await;
        repo.subscribe_to_daily_report(1002, true).await;

        // Seed day0 baseline so day1 is eligible when checking on day2
        store
            .seed_daily_report_baseline_if_empty("2026-12-05", day1_start)
            .unwrap();

        // Camera 1: 2 motion, 1 manual; objects: person x3, car x1
        store
            .insert_event(&NewStoredEvent {
                camera_id: 1,
                camera_name: "Front".to_string(),
                event_type: CameraEventType::Motion,
                timestamp: day1_start + chrono::Duration::hours(1),
                snapshot_path: None,
                snapshot_size_bytes: 0,
                objects: vec![make_obj(ObjectClass::Person), make_obj(ObjectClass::Car)],
            })
            .unwrap();
        store
            .insert_event(&NewStoredEvent {
                camera_id: 1,
                camera_name: "Front".to_string(),
                event_type: CameraEventType::Motion,
                timestamp: day1_start + chrono::Duration::hours(2),
                snapshot_path: None,
                snapshot_size_bytes: 0,
                objects: vec![make_obj(ObjectClass::Person)],
            })
            .unwrap();
        store
            .insert_event(&NewStoredEvent {
                camera_id: 1,
                camera_name: "Front".to_string(),
                event_type: CameraEventType::ManualDetection,
                timestamp: day1_start + chrono::Duration::hours(3),
                snapshot_path: None,
                snapshot_size_bytes: 0,
                objects: vec![make_obj(ObjectClass::Person)],
            })
            .unwrap();

        // Camera 3: 1 tamper, 0 objects
        store
            .insert_event(&NewStoredEvent {
                camera_id: 3,
                camera_name: "Gate".to_string(),
                event_type: CameraEventType::Tamper,
                timestamp: day1_start + chrono::Duration::hours(5),
                snapshot_path: None,
                snapshot_size_bytes: 0,
                objects: vec![],
            })
            .unwrap();

        let sent_now = service.process_pending_report_at(day2_check).await.unwrap();
        assert!(sent_now);

        let sent = notifier.sent().await;
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].1, vec![1001, 1002]);
        let msg = &sent[0].0;

        assert!(msg.starts_with("Daily report 2026-12-06\n"), "msg:\n{msg}");
        assert!(
            msg.contains(" - Camera 1-Front: 3 events (motion: 2, manual: 1; objects: person 3, car 1)\n (disconnected)\n   (sync: 3 mins ago)"),
            "unexpected cam1 formatting:\n{msg}"
        );
        assert!(
            msg.contains(" - Camera 2-Backyard: 0 events\n   (sync: 10 secs ago)"),
            "unexpected cam2 formatting:\n{msg}"
        );
        assert!(
            msg.contains(" - Camera 3-Gate: 1 event (tamper: 1)\n"),
            "unexpected cam3 formatting:\n{msg}"
        );
        assert!(!msg.contains("Camera 2-Backyard: 0 events ("));
    }

    #[tokio::test]
    async fn fresh_install_seeds_yesterday_and_waits_for_next_midnight_without_duplicates() {
        let (store, repo, notifier, service) = make_test_env().await;
        let tz = FixedOffset::east_opt(0).unwrap();
        repo.subscribe_to_daily_report(42, true).await;

        // Boot on 2026-12-07 14:00 -> seeds 2026-12-06, sends nothing.
        let boot_time = tz.with_ymd_and_hms(2026, 12, 7, 14, 0, 0).unwrap();
        assert!(!service.initialize_or_catch_up_at(boot_time).await.unwrap());
        assert!(notifier.sent().await.is_empty());
        assert_eq!(
            store.get_latest_sent_daily_report_date().unwrap().as_deref(),
            Some("2026-12-06")
        );

        // Polling later on 2026-12-07 sends nothing.
        let evening = tz.with_ymd_and_hms(2026, 12, 7, 23, 59, 59).unwrap();
        assert!(!service.process_pending_report_at(evening).await.unwrap());
        assert!(notifier.sent().await.is_empty());

        // Rollover at 2026-12-08 00:00:01 sends 2026-12-07 once.
        let after_midnight = tz.with_ymd_and_hms(2026, 12, 8, 0, 0, 1).unwrap();
        assert!(service.process_pending_report_at(after_midnight).await.unwrap());
        assert_eq!(notifier.sent().await.len(), 1);
        assert!(notifier.sent().await[0].0.contains("Daily report 2026-12-07"));

        // Repeated polling / restart on 2026-12-08 does NOT duplicate.
        let later = tz.with_ymd_and_hms(2026, 12, 8, 0, 0, 5).unwrap();
        assert!(!service.process_pending_report_at(later).await.unwrap());
        assert!(!service.initialize_or_catch_up_at(later).await.unwrap());
        assert_eq!(notifier.sent().await.len(), 1);
    }

    #[tokio::test]
    async fn startup_after_midnight_catches_up_yesterday_once_without_duplicating() {
        let (store, repo, notifier, service) = make_test_env().await;
        let tz = FixedOffset::east_opt(3600).unwrap();
        repo.subscribe_to_daily_report(77, true).await;

        // Previous report was sent for 2026-12-06; service was down across 2026-12-07 -> 2026-12-08 midnight.
        store
            .mark_daily_report_sent(
                "2026-12-06",
                Utc.with_ymd_and_hms(2026, 12, 7, 0, 0, 1).unwrap(),
            )
            .unwrap();

        let morning_reboot = tz.with_ymd_and_hms(2026, 12, 8, 8, 15, 0).unwrap();
        assert!(service.initialize_or_catch_up_at(morning_reboot).await.unwrap());
        assert_eq!(notifier.sent().await.len(), 1);
        assert!(notifier.sent().await[0].0.contains("Daily report 2026-12-07"));
        assert!(store.is_daily_report_sent("2026-12-07").unwrap());

        // Next polling tick and another reboot do not resend 2026-12-07.
        assert!(!service.process_pending_report_at(morning_reboot).await.unwrap());
        assert!(!service.initialize_or_catch_up_at(morning_reboot).await.unwrap());
        assert_eq!(notifier.sent().await.len(), 1);
    }

    #[tokio::test]
    async fn rollover_with_no_subscribers_marks_ledger_without_sending() {
        let (store, repo, notifier, service) = make_test_env().await;
        let tz = FixedOffset::east_opt(0).unwrap();
        store
            .mark_daily_report_sent(
                "2026-12-06",
                Utc.with_ymd_and_hms(2026, 12, 7, 0, 0, 1).unwrap(),
            )
            .unwrap();

        let after_midnight = tz.with_ymd_and_hms(2026, 12, 8, 0, 0, 2).unwrap();
        assert!(!service.process_pending_report_at(after_midnight).await.unwrap());
        assert!(notifier.sent().await.is_empty());
        assert!(store.is_daily_report_sent("2026-12-07").unwrap());

        // Subscribing later in the day does not trigger yesterday's already-passed report.
        repo.subscribe_to_daily_report(99, true).await;
        let midday = tz.with_ymd_and_hms(2026, 12, 8, 12, 0, 0).unwrap();
        assert!(!service.process_pending_report_at(midday).await.unwrap());
        assert!(notifier.sent().await.is_empty());
    }

    #[test]
    fn format_daily_report_truncates_object_breakdown_to_top_five_with_overflow_count() {
        let mut by_event_type = std::collections::BTreeMap::new();
        by_event_type.insert(CameraEventType::Motion, 7);
        let summary = DailyCameraEventSummary {
            camera_id: 1,
            total_events: 7,
            by_event_type,
            by_object_class: vec![
                (ObjectClass::Person, 10),
                (ObjectClass::Car, 8),
                (ObjectClass::Dog, 6),
                (ObjectClass::Cat, 4),
                (ObjectClass::Bicycle, 2),
                (ObjectClass::Bird, 1),
                (ObjectClass::Truck, 1),
            ],
        };
        let mut summaries = HashMap::new();
        summaries.insert(1, summary);
        let cam = make_camera(1, "Porch", true, None);
        let report_date = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        let now_utc = Utc.with_ymd_and_hms(2026, 12, 7, 0, 0, 1).unwrap();

        let text = DailyReportService::format_daily_report(report_date, now_utc, &[cam], &summaries);
        assert!(
            text.contains("objects: person 10, car 8, dog 6, cat 4, bicycle 2 (+2 more)"),
            "unexpected object truncation formatting:\n{text}"
        );
    }

    struct DummyDetector;
    impl app_core::traits::object_detector::ObjectDetector for DummyDetector {
        fn detect(
            &mut self,
            _: &[u8],
            _: f32,
            _: &[ObjectClass],
        ) -> anyhow::Result<Vec<Object>> {
            Ok(vec![])
        }
    }

    struct StubTimelapseEncoder {
        should_fail: bool,
    }

    #[async_trait]
    impl crate::timelapse_service::TimelapseEncoder for StubTimelapseEncoder {
        async fn encode_timelapse(
            &self,
            cameras: &[api_camera::TimelapseCameraInput],
            output_path: &std::path::Path,
            _target_duration_per_camera_seconds: u64,
        ) -> anyhow::Result<api_camera::TimelapseEncodeResult> {
            if self.should_fail {
                anyhow::bail!("simulated ffmpeg failure");
            }
            if let Some(parent) = output_path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(output_path, b"mp4-bytes").await?;
            let frame_count: u32 = cameras.iter().map(|c| c.frames.len() as u32).sum();
            let camera_count = cameras.len() as u32;
            Ok(api_camera::TimelapseEncodeResult {
                video_path: output_path.to_path_buf(),
                camera_count,
                frame_count,
                duration_secs: (camera_count as f64) * 10.0,
                file_size_bytes: 9,
            })
        }
    }

    static TEST_DIR_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

    async fn make_timelapse_report_env(
        timelapse_cfg: app_core::domain::config::TimelapseConfig,
        encoder_should_fail: bool,
    ) -> (
        std::path::PathBuf,
        Arc<DbStore>,
        Arc<MemoryRepository>,
        Arc<MockNotifier>,
        Arc<crate::TimelapseService>,
        DailyReportService,
    ) {
        let seq = TEST_DIR_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let temp_dir = std::env::temp_dir().join(format!(
            "oet_daily_tl_test_{}_{}_{}",
            std::process::id(),
            seq,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let bot_config = BotConfig {
            polling_seconds: 1,
            between_seconds: 300,
            send_errors: false,
            auto_renewal: false,
            recording_clip: 15,
            detector: DetectorConfig {
                enable: false,
                min_confidence: 0.5,
                types: vec![],
            },
            manual_detection: Default::default(),
            events: Default::default(),
            timelapse: timelapse_cfg,
        };
        let repo = Arc::new(MemoryRepository::new(bot_config, store.clone()));
        let notifier = Arc::new(MockNotifier::default());
        let media_service = Arc::new(crate::MediaService::new(
            repo.clone(),
            Arc::new(Mutex::new(DummyDetector)),
        ));
        let encoder = Arc::new(StubTimelapseEncoder {
            should_fail: encoder_should_fail,
        });
        let tl_service = Arc::new(crate::TimelapseService::with_encoder(
            repo.clone(),
            media_service,
            &temp_dir,
            encoder,
        ));
        let report_service =
            DailyReportService::with_timelapse(repo.clone(), notifier.clone(), tl_service.clone());
        (temp_dir, store, repo, notifier, tl_service, report_service)
    }

    #[tokio::test]
    async fn daily_report_attaches_timelapse_with_caption_when_enabled() {
        let (temp_dir, store, repo, notifier, _tl, service) = make_timelapse_report_env(
            app_core::domain::config::TimelapseConfig {
                enable: true,
                send_in_daily_report: true,
                retention_days: 7,
                ..Default::default()
            },
            false,
        )
        .await;
        let tz = FixedOffset::east_opt(0).unwrap();
        repo.add_camera(make_camera(1, "Front", true, None))
            .await
            .unwrap();
        repo.subscribe_to_daily_report(501, true).await;
        store
            .seed_daily_report_baseline_if_empty(
                "2026-12-05",
                Utc.with_ymd_and_hms(2026, 12, 6, 0, 0, 0).unwrap(),
            )
            .unwrap();

        let snap_dir = temp_dir.join("snapshots/2026-12-06/1");
        std::fs::create_dir_all(&snap_dir).unwrap();
        std::fs::write(snap_dir.join("100000.jpg"), b"jpg").unwrap();

        let rollover = tz.with_ymd_and_hms(2026, 12, 7, 0, 0, 3).unwrap();
        assert!(service.process_pending_report_at(rollover).await.unwrap());

        assert_eq!(notifier.sent().await.len(), 1);
        let videos = notifier.sent_videos().await;
        assert_eq!(videos.len(), 1);
        assert_eq!(videos[0].chat_id, 501);
        let caption = videos[0].caption.as_deref().unwrap();
        assert!(caption.contains("2026-12-06"));
        assert!(caption.contains("1 camera"));
        assert!(caption.contains("1 frame"));

        // Raw snapshots cleaned up, MP4 retained on disk & DB
        assert!(!temp_dir.join("snapshots/2026-12-06").exists());
        assert!(temp_dir.join("videos/2026-12-06.mp4").exists());
        let rec = store.get_daily_report_record("2026-12-06").unwrap().unwrap();
        assert!(rec.report_sent_at.is_some());
        assert!(rec.timelapse_video_path.is_some());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn daily_report_respects_send_in_daily_report_false_and_zero_frames() {
        let (temp_dir, store, repo, notifier, _tl, service) = make_timelapse_report_env(
            app_core::domain::config::TimelapseConfig {
                enable: true,
                send_in_daily_report: false,
                retention_days: 7,
                ..Default::default()
            },
            false,
        )
        .await;
        let tz = FixedOffset::east_opt(0).unwrap();
        repo.add_camera(make_camera(1, "Front", true, None))
            .await
            .unwrap();
        repo.subscribe_to_daily_report(502, true).await;
        store
            .seed_daily_report_baseline_if_empty(
                "2026-12-05",
                Utc.with_ymd_and_hms(2026, 12, 6, 0, 0, 0).unwrap(),
            )
            .unwrap();

        let snap_dir = temp_dir.join("snapshots/2026-12-06/1");
        std::fs::create_dir_all(&snap_dir).unwrap();
        std::fs::write(snap_dir.join("100000.jpg"), b"jpg").unwrap();

        let rollover1 = tz.with_ymd_and_hms(2026, 12, 7, 0, 0, 3).unwrap();
        assert!(service.process_pending_report_at(rollover1).await.unwrap());
        assert_eq!(notifier.sent().await.len(), 1);
        assert!(notifier.sent_videos().await.is_empty());
        assert!(temp_dir.join("videos/2026-12-06.mp4").exists());

        // Next day with send_in_daily_report=true but 0 frames sends text-only
        let mut updated_cfg = repo.get_config().await.timelapse;
        updated_cfg.send_in_daily_report = true;
        repo.config_timelapse(updated_cfg, 0).await;
        let rollover2 = tz.with_ymd_and_hms(2026, 12, 8, 0, 0, 3).unwrap();
        assert!(service.process_pending_report_at(rollover2).await.unwrap());
        assert_eq!(notifier.sent().await.len(), 2);
        assert!(notifier.sent_videos().await.is_empty());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn daily_report_deletes_mp4_immediately_when_retention_days_is_zero() {
        let (temp_dir, store, repo, notifier, _tl, service) = make_timelapse_report_env(
            app_core::domain::config::TimelapseConfig {
                enable: true,
                send_in_daily_report: true,
                retention_days: 0,
                ..Default::default()
            },
            false,
        )
        .await;
        let tz = FixedOffset::east_opt(0).unwrap();
        repo.add_camera(make_camera(1, "Front", true, None))
            .await
            .unwrap();
        repo.subscribe_to_daily_report(503, true).await;
        store
            .seed_daily_report_baseline_if_empty(
                "2026-12-05",
                Utc.with_ymd_and_hms(2026, 12, 6, 0, 0, 0).unwrap(),
            )
            .unwrap();

        let snap_dir = temp_dir.join("snapshots/2026-12-06/1");
        std::fs::create_dir_all(&snap_dir).unwrap();
        std::fs::write(snap_dir.join("100000.jpg"), b"jpg").unwrap();

        let rollover = tz.with_ymd_and_hms(2026, 12, 7, 0, 0, 3).unwrap();
        assert!(service.process_pending_report_at(rollover).await.unwrap());
        assert_eq!(notifier.sent_videos().await.len(), 1);
        assert!(!temp_dir.join("videos/2026-12-06.mp4").exists());
        let rec = store.get_daily_report_record("2026-12-06").unwrap().unwrap();
        assert!(rec.report_sent_at.is_some());
        assert_eq!(rec.timelapse_video_path, None);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn daily_report_still_sends_text_when_timelapse_encoding_fails() {
        let (temp_dir, store, repo, notifier, _tl, service) = make_timelapse_report_env(
            app_core::domain::config::TimelapseConfig {
                enable: true,
                send_in_daily_report: true,
                retention_days: 7,
                ..Default::default()
            },
            true,
        )
        .await;
        let tz = FixedOffset::east_opt(0).unwrap();
        repo.add_camera(make_camera(1, "Front", true, None))
            .await
            .unwrap();
        repo.subscribe_to_daily_report(504, true).await;
        store
            .seed_daily_report_baseline_if_empty(
                "2026-12-05",
                Utc.with_ymd_and_hms(2026, 12, 6, 0, 0, 0).unwrap(),
            )
            .unwrap();

        let snap_dir = temp_dir.join("snapshots/2026-12-06/1");
        std::fs::create_dir_all(&snap_dir).unwrap();
        std::fs::write(snap_dir.join("100000.jpg"), b"jpg").unwrap();

        let rollover = tz.with_ymd_and_hms(2026, 12, 7, 0, 0, 3).unwrap();
        assert!(service.process_pending_report_at(rollover).await.unwrap());
        assert_eq!(notifier.sent().await.len(), 1);
        assert!(notifier.sent_videos().await.is_empty());
        assert!(store.is_daily_report_sent("2026-12-06").unwrap());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn daily_report_does_not_mark_sent_when_text_delivery_fails_and_retries_with_existing_mp4() {
        let (temp_dir, store, repo, notifier, _tl, service) = make_timelapse_report_env(
            app_core::domain::config::TimelapseConfig {
                enable: true,
                send_in_daily_report: true,
                retention_days: 7,
                ..Default::default()
            },
            false,
        )
        .await;
        let tz = FixedOffset::east_opt(0).unwrap();
        repo.add_camera(make_camera(1, "Front", true, None))
            .await
            .unwrap();
        repo.subscribe_to_daily_report(505, true).await;
        store
            .seed_daily_report_baseline_if_empty(
                "2026-12-05",
                Utc.with_ymd_and_hms(2026, 12, 6, 0, 0, 0).unwrap(),
            )
            .unwrap();

        let snap_dir = temp_dir.join("snapshots/2026-12-06/1");
        std::fs::create_dir_all(&snap_dir).unwrap();
        std::fs::write(snap_dir.join("100000.jpg"), b"jpg").unwrap();

        notifier.set_fail_text_sends(true);
        let rollover = tz.with_ymd_and_hms(2026, 12, 7, 0, 0, 3).unwrap();
        assert!(service.process_pending_report_at(rollover).await.is_err());
        assert!(
            !store.is_daily_report_sent("2026-12-06").unwrap(),
            "failed Telegram delivery must not mark the day sent"
        );
        assert!(notifier.sent().await.is_empty());
        assert!(notifier.sent_videos().await.is_empty());

        // Transient failure clears -> retry succeeds and still delivers the already-encoded MP4
        notifier.set_fail_text_sends(false);
        assert!(service.process_pending_report_at(rollover).await.unwrap());
        assert_eq!(notifier.sent().await.len(), 1);
        assert_eq!(notifier.sent_videos().await.len(), 1);
        assert!(store.is_daily_report_sent("2026-12-06").unwrap());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
