use anyhow::bail;
use app_core::{
    CameraId, ChatId, EventId, SubscriptionId,
    domain::{
        camera::{CameraConnectionData, CameraEventType},
        config::{
            BotConfig, DetectorConfig, EventRetentionConfig, ManualDetectionConfig, TimelapseConfig,
        },
        daily_report::{DailyCameraEventSummary, DailyReportRecord},
        event::{EventFilter, EventPage, NewStoredEvent, StoredEvent},
        object::{BoundingBox, Object, ObjectClass, object_classes_to_string, string_to_object_classes},
    },
};
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, OptionalExtension};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use tracing::{error, info};

pub struct DbCamera {
    pub id: CameraId,
    pub name: String,
    pub uri: String,
    pub address: String,
    pub username: String,
    pub password: String,
    pub snapshot_uri: Option<String>,
    pub snapshot_method: String,
    pub rtsp_uri: Option<String>,
    pub multi_channel_detection: bool,
    pub timelapse_enabled: bool,
    pub subscriptors: Vec<ChatId>,
}

pub struct DbCameraSubscription {
    pub camera_id: CameraId,
    pub chat_id: ChatId,
}

#[derive(Debug, Clone)]
pub struct EventCleanupTarget {
    pub id: EventId,
    pub snapshot_path: Option<String>,
    pub snapshot_size_bytes: u64,
}

pub struct DbStore {
    connection: Mutex<Connection>,
}

impl Default for DbStore {
    fn default() -> Self {
        Self::new()
    }
}

impl DbStore {
    pub fn new() -> Self {
        let connection = Connection::open("./repo_store.db").unwrap();
        Self::configure_connection(&connection).unwrap();
        Self {
            connection: Mutex::new(connection),
        }
    }

    pub fn new_at_path(path: impl AsRef<Path>) -> rusqlite::Result<Self> {
        let connection = Connection::open(path)?;
        Self::configure_connection(&connection)?;
        let store = Self {
            connection: Mutex::new(connection),
        };
        store.create_tables();
        Ok(store)
    }

    pub fn new_in_memory() -> rusqlite::Result<Self> {
        let connection = Connection::open_in_memory()?;
        Self::configure_connection(&connection)?;
        let store = Self {
            connection: Mutex::new(connection),
        };
        store.create_tables();
        Ok(store)
    }

    fn configure_connection(connection: &Connection) -> rusqlite::Result<()> {
        connection.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;")
    }

    pub fn create_tables(&self) {
        let connection: std::sync::MutexGuard<'_, Connection> = self.connection.lock().unwrap();
        let mut query = "
            CREATE TABLE IF NOT EXISTS cameras (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT,
                uri TEXT,
                address TEXT NOT NULL UNIQUE,
                username TEXT,
                password TEXT,
                snapshot_uri TEXT NULL,
                snapshot_method TEXT NOT NULL DEFAULT 'api',
                rtsp_uri TEXT NULL,
                multi_channel_detection BOOLEAN NOT NULL DEFAULT 0,
                timelapse_enabled BOOLEAN NOT NULL DEFAULT 1
            );
        ";
        connection.execute(query, ()).unwrap();

        // migration for tables without this columns, error if exist is not relevant
        let _ = connection.execute(
            "ALTER TABLE cameras ADD COLUMN snapshot_method TEXT NOT NULL DEFAULT 'api'",
            (),
        );
        let _ = connection.execute("ALTER TABLE cameras ADD COLUMN rtsp_uri TEXT NULL", ());
        let _ = connection.execute(
            "ALTER TABLE cameras ADD COLUMN multi_channel_detection BOOLEAN NOT NULL DEFAULT 0",
            (),
        );
        let _ = connection.execute(
            "ALTER TABLE cameras ADD COLUMN timelapse_enabled BOOLEAN NOT NULL DEFAULT 1",
            (),
        );

        query = "
            CREATE TABLE IF NOT EXISTS camera_subscriptions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                camera_id INTEGER NOT NULL,
                chat_id INTEGER NOT NULL,
                FOREIGN KEY(camera_id) REFERENCES cameras(id)
            );
        ";
        connection.execute(query, ()).unwrap();

        query = "
            CREATE TABLE IF NOT EXISTS daily_report_subscriptions (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                chat_id INTEGER NOT NULL
            );
        ";
        connection.execute(query, ()).unwrap();

        query = "
            CREATE TABLE IF NOT EXISTS settings (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                polling_seconds INTEGER NOT NULL,
                between_seconds INTEGER NOT NULL,
                send_errors BOOLEAN NOT NULL,
                auto_renewal BOOLEAN NOT NULL,
                recording_clip INTEGER NOT NULL,
                detector_enable BOOLEAN NOT NULL,
                detector_min_confidence DECIMAL NOT NULL,
                detector_types TEXT NOT NULL,
                manual_detection_enable BOOLEAN NOT NULL DEFAULT 0,
                manual_detection_interval INTEGER NOT NULL DEFAULT 30,
                manual_detection_types TEXT NOT NULL DEFAULT '',
                events_max_storage_mb INTEGER NOT NULL DEFAULT 1024,
                events_max_age_days INTEGER NOT NULL DEFAULT 30,
                events_cleanup_mode TEXT NOT NULL DEFAULT 'delete_all',
                timelapse_enable BOOLEAN NOT NULL DEFAULT 0,
                timelapse_send_in_daily_report BOOLEAN NOT NULL DEFAULT 1,
                timelapse_interval_minutes INTEGER NOT NULL DEFAULT 30,
                timelapse_target_duration_secs INTEGER NOT NULL DEFAULT 10,
                timelapse_retention_days INTEGER NOT NULL DEFAULT 7,
                updated_by_chat_id INTEGER NOT NULL
            );
        ";
        connection.execute(query, ()).unwrap();

        let _ = connection.execute(
            "ALTER TABLE settings ADD COLUMN manual_detection_enable BOOLEAN NOT NULL DEFAULT 0",
            (),
        );
        let _ = connection.execute(
            "ALTER TABLE settings ADD COLUMN manual_detection_interval INTEGER NOT NULL DEFAULT 30",
            (),
        );
        let _ = connection.execute(
            "ALTER TABLE settings ADD COLUMN manual_detection_types TEXT NOT NULL DEFAULT ''",
            (),
        );
        let _ = connection.execute(
            "ALTER TABLE settings ADD COLUMN events_max_storage_mb INTEGER NOT NULL DEFAULT 1024",
            (),
        );
        let _ = connection.execute(
            "ALTER TABLE settings ADD COLUMN events_max_age_days INTEGER NOT NULL DEFAULT 30",
            (),
        );
        let _ = connection.execute(
            "ALTER TABLE settings ADD COLUMN events_cleanup_mode TEXT NOT NULL DEFAULT 'delete_all'",
            (),
        );
        let _ = connection.execute(
            "ALTER TABLE settings ADD COLUMN timelapse_enable BOOLEAN NOT NULL DEFAULT 0",
            (),
        );
        let _ = connection.execute(
            "ALTER TABLE settings ADD COLUMN timelapse_send_in_daily_report BOOLEAN NOT NULL DEFAULT 1",
            (),
        );
        let _ = connection.execute(
            "ALTER TABLE settings ADD COLUMN timelapse_interval_minutes INTEGER NOT NULL DEFAULT 30",
            (),
        );
        let _ = connection.execute(
            "ALTER TABLE settings ADD COLUMN timelapse_target_duration_secs INTEGER NOT NULL DEFAULT 10",
            (),
        );
        let _ = connection.execute(
            "ALTER TABLE settings ADD COLUMN timelapse_retention_days INTEGER NOT NULL DEFAULT 7",
            (),
        );

        connection
            .execute_batch(
                "
                CREATE TABLE IF NOT EXISTS events (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    camera_id INTEGER NOT NULL,
                    camera_name TEXT NOT NULL,
                    event_type TEXT NOT NULL,
                    timestamp TEXT NOT NULL,
                    snapshot_path TEXT NULL,
                    snapshot_size_bytes INTEGER NOT NULL DEFAULT 0
                );
                CREATE TABLE IF NOT EXISTS event_objects (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    event_id INTEGER NOT NULL,
                    object_class TEXT NOT NULL,
                    confidence REAL NOT NULL,
                    x1 REAL NOT NULL,
                    y1 REAL NOT NULL,
                    x2 REAL NOT NULL,
                    y2 REAL NOT NULL,
                    FOREIGN KEY(event_id) REFERENCES events(id) ON DELETE CASCADE
                );
                CREATE INDEX IF NOT EXISTS idx_events_timestamp ON events(timestamp DESC);
                CREATE INDEX IF NOT EXISTS idx_events_camera_timestamp ON events(camera_id, timestamp DESC);
                CREATE INDEX IF NOT EXISTS idx_events_type_timestamp ON events(event_type, timestamp DESC);
                CREATE INDEX IF NOT EXISTS idx_event_objects_class_event ON event_objects(object_class, event_id);
                CREATE INDEX IF NOT EXISTS idx_event_objects_event_id ON event_objects(event_id);
                CREATE TABLE IF NOT EXISTS daily_reports (
                    report_date TEXT PRIMARY KEY,
                    report_sent_at TEXT NULL,
                    timelapse_video_path TEXT NULL,
                    camera_count INTEGER NOT NULL DEFAULT 0,
                    frame_count INTEGER NOT NULL DEFAULT 0,
                    duration_secs REAL NOT NULL DEFAULT 0.0,
                    file_size_bytes INTEGER NOT NULL DEFAULT 0
                );
                ",
            )
            .unwrap();
    }

    pub fn get_cameras(&self) -> anyhow::Result<Vec<DbCamera>> {
        let connection = self.connection.lock().unwrap();

        let mut stmt = connection.prepare(
            "SELECT id, name, uri, address, username, password, snapshot_uri, snapshot_method, rtsp_uri, multi_channel_detection, timelapse_enabled FROM cameras",
        )?;

        let stored_cameras = stmt.query_map([], |row| {
            Ok(DbCamera {
                id: row.get("id")?,
                name: row.get("name")?,
                uri: row.get("uri")?,
                address: row.get("address")?,
                username: row.get("username")?,
                password: row.get("password")?,
                snapshot_uri: row.get("snapshot_uri")?,
                snapshot_method: row
                    .get("snapshot_method")
                    .unwrap_or_else(|_| "api".to_string()),
                rtsp_uri: row.get("rtsp_uri")?,
                multi_channel_detection: row.get("multi_channel_detection").unwrap_or(false),
                timelapse_enabled: row.get("timelapse_enabled").unwrap_or(true),
                subscriptors: Vec::new(),
            })
        })?;

        let mut cameras = Vec::new();
        for stored_camera in stored_cameras {
            match stored_camera {
                Ok(camera) => cameras.push(camera),
                Err(err) => error!("cannot get camera: {}", err),
            }
        }

        stmt = connection.prepare("SELECT camera_id, chat_id FROM camera_subscriptions")?;

        let stored_subscriptions = stmt.query_map([], |row| {
            Ok(DbCameraSubscription {
                camera_id: row.get("camera_id")?,
                chat_id: row.get("Chat_id")?,
            })
        })?;
        for stored_subscription in stored_subscriptions {
            match stored_subscription {
                Ok(subscription) => {
                    for camera in &mut cameras {
                        if camera.id == subscription.camera_id {
                            camera.subscriptors.push(subscription.chat_id);
                        }
                    }
                }
                Err(err) => error!("cannot get subscription: {}", err),
            }
        }
        cameras.iter().for_each(|cam| {
            info!(
                "found camera id:{} name:{} subscriptors:{:?}",
                cam.id, cam.name, cam.subscriptors
            )
        });

        Ok(cameras)
    }

    pub fn insert_camera(
        &self,
        name: &str,
        address: &str,
        conn_data: &CameraConnectionData,
        snapshot_uri: &Option<String>,
        rtsp_uri: &Option<String>,
    ) -> anyhow::Result<CameraId> {
        let connection = self.connection.lock().unwrap();

        if let Err(err) = connection.execute(
            "INSERT INTO cameras (name, uri, address, username, password, snapshot_uri, rtsp_uri) \
                values (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            rusqlite::params![
                name,
                &conn_data.uri,
                address,
                &conn_data.username,
                &conn_data.password,
                snapshot_uri.as_deref(),
                rtsp_uri.as_deref(),
            ],
        ) {
            bail!("cannot insert camera: {}", err)
        }

        Ok(connection.last_insert_rowid())
    }

    pub fn update_uri_from_camera(&self, camera_id: CameraId, uri: &str) {
        let connection = self.connection.lock().unwrap();

        connection
            .execute(
                "UPDATE cameras SET uri = ?1 WHERE id = ?2",
                [uri, &camera_id.to_string()],
            )
            .unwrap();
    }

    pub fn update_name_from_camera(&self, camera_id: CameraId, camera_name: &str) {
        let connection = self.connection.lock().unwrap();

        connection
            .execute(
                "UPDATE cameras SET name = ?1 WHERE id = ?2",
                [camera_name, &camera_id.to_string()],
            )
            .unwrap();
    }

    pub fn update_credentials_from_camera(
        &self,
        camera_id: CameraId,
        username: &str,
        password: &str,
    ) {
        let connection = self.connection.lock().unwrap();
        connection
            .execute(
                "UPDATE cameras SET username = ?1, password = ?2 WHERE id = ?3",
                rusqlite::params![username, password, camera_id],
            )
            .unwrap();
    }

    pub fn update_snapshot_uri_from_camera(&self, camera_id: CameraId, snapshot_uri: &str) {
        let connection = self.connection.lock().unwrap();

        connection
            .execute(
                "UPDATE cameras SET snapshot_uri = ?1 WHERE id = ?2",
                [snapshot_uri, &camera_id.to_string()],
            )
            .unwrap();
    }

    pub fn update_snapshot_method(&self, camera_id: CameraId, snapshot_method: &str) {
        let connection = self.connection.lock().unwrap();

        connection
            .execute(
                "UPDATE cameras SET snapshot_method = ?1 WHERE id = ?2",
                [snapshot_method, &camera_id.to_string()],
            )
            .unwrap();
    }

    pub fn update_multi_channel_detection(
        &self,
        camera_id: CameraId,
        multi_channel_detection: bool,
    ) {
        let connection = self.connection.lock().unwrap();

        connection
            .execute(
                "UPDATE cameras SET multi_channel_detection = ?1 WHERE id = ?2",
                rusqlite::params![multi_channel_detection, camera_id],
            )
            .unwrap();
    }

    pub fn update_timelapse_enabled(&self, camera_id: CameraId, enabled: bool) {
        let connection = self.connection.lock().unwrap();

        connection
            .execute(
                "UPDATE cameras SET timelapse_enabled = ?1 WHERE id = ?2",
                rusqlite::params![enabled, camera_id],
            )
            .unwrap();
    }

    pub fn update_rtsp_uri_from_camera(&self, camera_id: CameraId, rtsp_uri: &str) {
        let connection = self.connection.lock().unwrap();

        connection
            .execute(
                "UPDATE cameras SET rtsp_uri = ?1 WHERE id = ?2",
                [rtsp_uri, &camera_id.to_string()],
            )
            .unwrap();
    }

    pub fn delete_camera(&self, camera_id: CameraId) {
        let connection = self.connection.lock().unwrap();

        connection
            .execute(
                "DELETE FROM camera_subscriptions WHERE camera_id = ?1",
                [camera_id],
            )
            .unwrap();

        connection
            .execute("DELETE FROM cameras WHERE id = ?1", [camera_id])
            .unwrap();
    }

    pub fn insert_camera_subscription(
        &self,
        camera_id: CameraId,
        chat_id: ChatId,
    ) -> SubscriptionId {
        let connection = self.connection.lock().unwrap();
        connection
            .execute(
                "INSERT INTO camera_subscriptions (camera_id, chat_id) 
                values (?1, ?2)",
                [camera_id, chat_id],
            )
            .unwrap();
        connection.last_insert_rowid()
    }

    pub fn remove_camera_subscription(&self, camera_id: CameraId, chat_id: ChatId) {
        let connection = self.connection.lock().unwrap();
        connection
            .execute(
                "DELETE FROM camera_subscriptions WHERE camera_id=(?1) AND chat_id=(?2)",
                [camera_id, chat_id],
            )
            .unwrap();
    }

    pub fn insert_daily_report_subscription(&self, chat_id: ChatId) -> SubscriptionId {
        let connection = self.connection.lock().unwrap();
        if let Ok(existing_id) = connection.query_row(
            "SELECT id FROM daily_report_subscriptions WHERE chat_id = ?1 LIMIT 1",
            [chat_id],
            |row| row.get::<_, SubscriptionId>(0),
        ) {
            return existing_id;
        }
        connection
            .execute(
                "INSERT INTO daily_report_subscriptions (chat_id) values (?1)",
                [chat_id],
            )
            .unwrap();
        connection.last_insert_rowid()
    }

    pub fn remove_daily_report_subscription(&self, chat_id: ChatId) {
        let connection = self.connection.lock().unwrap();
        connection
            .execute(
                "DELETE FROM daily_report_subscriptions WHERE chat_id=(?1)",
                [chat_id],
            )
            .unwrap();
    }

    pub fn get_daily_report_subscriptors(&self) -> anyhow::Result<Vec<ChatId>> {
        let connection = self.connection.lock().unwrap();

        let mut chat_ids: Vec<ChatId> = Vec::new();

        let mut stmt =
            connection.prepare("SELECT DISTINCT chat_id FROM daily_report_subscriptions")?;

        let db_chat_ids = stmt.query_map([], |row| row.get("chat_id"))?;

        for chat_id in db_chat_ids {
            match chat_id {
                Ok(chat_id) => chat_ids.push(chat_id),
                Err(err) => error!("cannot get chat_id: {}", err),
            }
        }

        Ok(chat_ids)
    }

    pub fn update_config(&self, chat_id: ChatId, bot_config: &BotConfig) {
        let connection = self.connection.lock().unwrap();
        connection
            .execute(
                "INSERT OR REPLACE INTO settings 
                        (id, polling_seconds, between_seconds, send_errors, auto_renewal, recording_clip, detector_enable, detector_min_confidence, detector_types, manual_detection_enable, manual_detection_interval, manual_detection_types, events_max_storage_mb, events_max_age_days, events_cleanup_mode, timelapse_enable, timelapse_send_in_daily_report, timelapse_interval_minutes, timelapse_target_duration_secs, timelapse_retention_days, updated_by_chat_id)
                      VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20);",
                rusqlite::params![
                    bot_config.polling_seconds as i64,
                    bot_config.between_seconds as i64,
                    bot_config.send_errors,
                    bot_config.auto_renewal,
                    bot_config.recording_clip as i64,
                    bot_config.detector.enable,
                    bot_config.detector.min_confidence,
                    object_classes_to_string(&bot_config.detector.types),
                    bot_config.manual_detection.enable,
                    bot_config.manual_detection.interval_seconds as i64,
                    object_classes_to_string(&bot_config.manual_detection.types),
                    bot_config.events.max_storage_mb as i64,
                    bot_config.events.max_age_days as i64,
                    bot_config.events.cleanup_mode.as_str(),
                    bot_config.timelapse.enable,
                    bot_config.timelapse.send_in_daily_report,
                    bot_config.timelapse.interval_minutes as i64,
                    bot_config.timelapse.target_duration_per_camera_seconds as i64,
                    bot_config.timelapse.retention_days as i64,
                    chat_id,
                ],
            )
            .unwrap();
    }

    pub fn get_config(&self) -> anyhow::Result<Option<BotConfig>> {
        let connection = self.connection.lock().unwrap();
        let mut stmt = connection.prepare(
            "SELECT polling_seconds, between_seconds, send_errors, auto_renewal, recording_clip, detector_enable, detector_min_confidence, detector_types, manual_detection_enable, manual_detection_interval, manual_detection_types, events_max_storage_mb, events_max_age_days, events_cleanup_mode, timelapse_enable, timelapse_send_in_daily_report, timelapse_interval_minutes, timelapse_target_duration_secs, timelapse_retention_days FROM settings WHERE id = 1",
        )?;
        let mut rows = stmt.query_map([], |row| {
            let polling_seconds: i64 = row.get(0)?;
            let between_seconds: i64 = row.get(1)?;
            let send_errors: bool = row.get(2)?;
            let auto_renewal: bool = row.get(3)?;
            let recording_clip: i64 = row.get(4)?;
            let detector_enable: bool = row.get(5)?;
            let detector_min_confidence: f32 = row.get(6)?;
            let object_types: String = row.get(7)?;
            let manual_detection_enable: bool = row.get(8).unwrap_or(false);
            let manual_detection_interval: i64 = row.get(9).unwrap_or(30);
            let manual_detection_types: String = row.get(10).unwrap_or_default();
            let default_retention = EventRetentionConfig::default();
            let events_max_storage_mb: i64 = row
                .get(11)
                .unwrap_or(default_retention.max_storage_mb as i64);
            let events_max_age_days: i64 = row
                .get(12)
                .unwrap_or(default_retention.max_age_days as i64);
            let events_cleanup_mode: String = row
                .get(13)
                .unwrap_or_else(|_| default_retention.cleanup_mode.as_str().to_string());
            let default_timelapse = TimelapseConfig::default();
            let timelapse_enable: bool = row.get(14).unwrap_or(default_timelapse.enable);
            let timelapse_send_in_daily_report: bool = row
                .get(15)
                .unwrap_or(default_timelapse.send_in_daily_report);
            let timelapse_interval_minutes: i64 = row
                .get(16)
                .unwrap_or(default_timelapse.interval_minutes as i64);
            let timelapse_target_duration_secs: i64 = row
                .get(17)
                .unwrap_or(default_timelapse.target_duration_per_camera_seconds as i64);
            let timelapse_retention_days: i64 = row
                .get(18)
                .unwrap_or(default_timelapse.retention_days as i64);
            Ok(BotConfig {
                polling_seconds: polling_seconds as u64,
                between_seconds: between_seconds as u64,
                send_errors,
                auto_renewal,
                recording_clip: recording_clip as u64,
                detector: DetectorConfig {
                    enable: detector_enable,
                    min_confidence: detector_min_confidence,
                    types: string_to_object_classes(&object_types),
                },
                manual_detection: ManualDetectionConfig {
                    enable: manual_detection_enable,
                    interval_seconds: manual_detection_interval as u64,
                    types: string_to_object_classes(&manual_detection_types),
                },
                events: EventRetentionConfig {
                    max_storage_mb: events_max_storage_mb.max(0) as u64,
                    max_age_days: events_max_age_days.max(0) as u64,
                    cleanup_mode: events_cleanup_mode.parse().unwrap_or_default(),
                },
                timelapse: TimelapseConfig {
                    enable: timelapse_enable,
                    send_in_daily_report: timelapse_send_in_daily_report,
                    interval_minutes: timelapse_interval_minutes.max(1) as u64,
                    target_duration_per_camera_seconds: timelapse_target_duration_secs.max(1) as u64,
                    retention_days: timelapse_retention_days.max(0) as u64,
                },
            })
        })?;
        if let Some(config) = rows.next() {
            Ok(Some(config?))
        } else {
            Ok(None)
        }
    }

    pub fn delete_config(&self) {
        let connection = self.connection.lock().unwrap();
        connection
            .execute("DELETE FROM settings WHERE id = 1", [])
            .unwrap();
    }

    pub fn insert_event(&self, event: &NewStoredEvent) -> anyhow::Result<StoredEvent> {
        let connection = self.connection.lock().unwrap();
        let tx = connection.unchecked_transaction()?;
        let ts_str = event.timestamp.to_rfc3339_opts(SecondsFormat::Micros, true);

        tx.execute(
            "INSERT INTO events (camera_id, camera_name, event_type, timestamp, snapshot_path, snapshot_size_bytes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            rusqlite::params![
                event.camera_id,
                &event.camera_name,
                event.event_type.as_str(),
                &ts_str,
                event.snapshot_path.as_deref(),
                event.snapshot_size_bytes as i64,
            ],
        )?;
        let event_id = tx.last_insert_rowid();

        if !event.objects.is_empty() {
            let mut stmt = tx.prepare(
                "INSERT INTO event_objects (event_id, object_class, confidence, x1, y1, x2, y2)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for obj in &event.objects {
                stmt.execute(rusqlite::params![
                    event_id,
                    obj.class.to_string(),
                    obj.confidence,
                    obj.bbox.x1,
                    obj.bbox.y1,
                    obj.bbox.x2,
                    obj.bbox.y2,
                ])?;
            }
        }

        tx.commit()?;

        Ok(StoredEvent {
            id: event_id,
            camera_id: event.camera_id,
            camera_name: event.camera_name.clone(),
            event_type: event.event_type,
            timestamp: event.timestamp,
            snapshot_path: event.snapshot_path.clone(),
            snapshot_size_bytes: event.snapshot_size_bytes,
            objects: event.objects.clone(),
        })
    }

    pub fn get_events_paginated(
        &self,
        filter: &EventFilter,
        page: u32,
        limit: u32,
    ) -> anyhow::Result<EventPage> {
        let page = page.max(1);
        let limit = limit.clamp(1, 100);
        let offset = (page - 1) as i64 * limit as i64;

        let mut clauses: Vec<&'static str> = Vec::new();
        let mut params: Vec<rusqlite::types::Value> = Vec::new();

        if let Some(from) = filter.from {
            clauses.push("e.timestamp >= ?");
            params.push(rusqlite::types::Value::Text(
                from.to_rfc3339_opts(SecondsFormat::Micros, true),
            ));
        }
        if let Some(to) = filter.to {
            clauses.push("e.timestamp <= ?");
            params.push(rusqlite::types::Value::Text(
                to.to_rfc3339_opts(SecondsFormat::Micros, true),
            ));
        }
        if let Some(camera_id) = filter.camera_id {
            clauses.push("e.camera_id = ?");
            params.push(rusqlite::types::Value::Integer(camera_id));
        }
        if let Some(event_type) = filter.event_type {
            clauses.push("e.event_type = ?");
            params.push(rusqlite::types::Value::Text(
                event_type.as_str().to_string(),
            ));
        }
        if let Some(object_class) = filter.object_class {
            clauses.push(
                "EXISTS (SELECT 1 FROM event_objects eo WHERE eo.event_id = e.id AND eo.object_class = ?)",
            );
            params.push(rusqlite::types::Value::Text(object_class.to_string()));
        }

        let where_sql = if clauses.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", clauses.join(" AND "))
        };

        let connection = self.connection.lock().unwrap();
        let count_sql = format!("SELECT COUNT(*) FROM events e {where_sql}");
        let total: i64 = connection.query_row(
            &count_sql,
            rusqlite::params_from_iter(params.iter().cloned()),
            |row| row.get(0),
        )?;

        let data_sql = format!(
            "SELECT e.id, e.camera_id, e.camera_name, e.event_type, e.timestamp, e.snapshot_path, e.snapshot_size_bytes
             FROM events e
             {where_sql}
             ORDER BY e.timestamp DESC, e.id DESC
             LIMIT ? OFFSET ?"
        );
        params.push(rusqlite::types::Value::Integer(limit as i64));
        params.push(rusqlite::types::Value::Integer(offset));

        let mut stmt = connection.prepare(&data_sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(params), map_event_row)?;
        let mut events = Vec::new();
        for row in rows {
            events.push(row?);
        }

        Self::attach_event_objects(&connection, &mut events)?;

        Ok(EventPage {
            events,
            total: total.max(0) as u64,
            page,
            limit,
        })
    }

    pub fn get_event_by_id(&self, event_id: EventId) -> anyhow::Result<Option<StoredEvent>> {
        let connection = self.connection.lock().unwrap();
        Self::fetch_event_by_id(&connection, event_id)
    }

    pub fn delete_event(&self, event_id: EventId) -> anyhow::Result<Option<StoredEvent>> {
        let connection = self.connection.lock().unwrap();
        let tx = connection.unchecked_transaction()?;
        let Some(event) = Self::fetch_event_by_id(&tx, event_id)? else {
            return Ok(None);
        };
        tx.execute("DELETE FROM events WHERE id = ?1", rusqlite::params![event_id])?;
        tx.commit()?;
        Ok(Some(event))
    }

    fn fetch_event_by_id(
        connection: &Connection,
        event_id: EventId,
    ) -> anyhow::Result<Option<StoredEvent>> {
        let event = connection
            .query_row(
                "SELECT id, camera_id, camera_name, event_type, timestamp, snapshot_path, snapshot_size_bytes
                 FROM events
                 WHERE id = ?1",
                rusqlite::params![event_id],
                map_event_row,
            )
            .optional()?;

        let Some(event) = event else {
            return Ok(None);
        };

        let mut events = vec![event];
        Self::attach_event_objects(connection, &mut events)?;
        Ok(events.pop())
    }

    pub fn get_event_storage_stats(&self) -> anyhow::Result<(u64, u64, u64)> {
        let connection = self.connection.lock().unwrap();
        let (total_events, total_bytes, snapshots_count): (i64, i64, i64) = connection.query_row(
            "SELECT
                COUNT(*),
                COALESCE(SUM(snapshot_size_bytes), 0),
                COALESCE(SUM(CASE WHEN snapshot_path IS NOT NULL THEN 1 ELSE 0 END), 0)
             FROM events",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        Ok((
            total_events.max(0) as u64,
            total_bytes.max(0) as u64,
            snapshots_count.max(0) as u64,
        ))
    }

    const HAS_SNAPSHOT_SQL: &str = "(snapshot_path IS NOT NULL OR snapshot_size_bytes > 0)";

    fn query_cleanup_targets(
        &self,
        where_clause: &str,
        params: &[&dyn rusqlite::ToSql],
    ) -> anyhow::Result<Vec<EventCleanupTarget>> {
        let sql = format!(
            "SELECT id, snapshot_path, snapshot_size_bytes
             FROM events
             {where_clause}
             ORDER BY timestamp ASC, id ASC"
        );
        let connection = self.connection.lock().unwrap();
        let mut stmt = connection.prepare(&sql)?;
        let rows = stmt.query_map(params, map_cleanup_target)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn get_events_older_than(
        &self,
        cutoff: DateTime<Utc>,
        only_with_snapshot: bool,
    ) -> anyhow::Result<Vec<EventCleanupTarget>> {
        let cutoff_str = cutoff.to_rfc3339_opts(SecondsFormat::Micros, true);
        let where_clause = if only_with_snapshot {
            format!("WHERE timestamp < ?1 AND {}", Self::HAS_SNAPSHOT_SQL)
        } else {
            "WHERE timestamp < ?1".to_string()
        };
        self.query_cleanup_targets(&where_clause, &[&cutoff_str])
    }

    pub fn get_oldest_snapshot_events(
        &self,
        limit: usize,
    ) -> anyhow::Result<Vec<EventCleanupTarget>> {
        let sql = format!(
            "SELECT id, snapshot_path, snapshot_size_bytes
             FROM events
             WHERE {}
             ORDER BY timestamp ASC, id ASC
             LIMIT ?1",
            Self::HAS_SNAPSHOT_SQL
        );
        let connection = self.connection.lock().unwrap();
        let mut stmt = connection.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params![limit as i64], map_cleanup_target)?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn get_all_events_for_purge(
        &self,
        only_with_snapshot: bool,
    ) -> anyhow::Result<Vec<EventCleanupTarget>> {
        let where_clause = if only_with_snapshot {
            format!("WHERE {}", Self::HAS_SNAPSHOT_SQL)
        } else {
            String::new()
        };
        self.query_cleanup_targets(&where_clause, &[])
    }

    pub fn delete_event_by_id(&self, event_id: EventId) -> anyhow::Result<bool> {
        let connection = self.connection.lock().unwrap();
        let affected = connection.execute(
            "DELETE FROM events WHERE id = ?1",
            rusqlite::params![event_id],
        )?;
        Ok(affected > 0)
    }

    pub fn clear_event_snapshot(&self, event_id: EventId) -> anyhow::Result<bool> {
        let connection = self.connection.lock().unwrap();
        let affected = connection.execute(
            "UPDATE events SET snapshot_path = NULL, snapshot_size_bytes = 0 WHERE id = ?1",
            rusqlite::params![event_id],
        )?;
        Ok(affected > 0)
    }

    fn attach_event_objects(
        connection: &Connection,
        events: &mut [StoredEvent],
    ) -> anyhow::Result<()> {
        if events.is_empty() {
            return Ok(());
        }

        let placeholders = vec!["?"; events.len()].join(", ");
        let sql = format!(
            "SELECT event_id, object_class, confidence, x1, y1, x2, y2
             FROM event_objects
             WHERE event_id IN ({placeholders})
             ORDER BY id ASC"
        );
        let mut stmt = connection.prepare(&sql)?;
        let params: Vec<rusqlite::types::Value> = events
            .iter()
            .map(|e| rusqlite::types::Value::Integer(e.id))
            .collect();

        let mut by_event: HashMap<EventId, Vec<Object>> = HashMap::new();
        let rows = stmt.query_map(rusqlite::params_from_iter(params), |row| {
            let event_id: EventId = row.get(0)?;
            let class_str: String = row.get(1)?;
            let confidence: f32 = row.get(2)?;
            let x1: f32 = row.get(3)?;
            let y1: f32 = row.get(4)?;
            let x2: f32 = row.get(5)?;
            let y2: f32 = row.get(6)?;
            Ok((
                event_id,
                Object {
                    class: ObjectClass::from(class_str.as_str()),
                    confidence,
                    bbox: BoundingBox { x1, y1, x2, y2 },
                },
            ))
        })?;

        for row in rows {
            let (event_id, obj) = row?;
            by_event.entry(event_id).or_default().push(obj);
        }

        for event in events {
            if let Some(objs) = by_event.remove(&event.id) {
                event.objects = objs;
            }
        }

        Ok(())
    }

    pub fn get_daily_event_summaries(
        &self,
        from_utc: DateTime<Utc>,
        to_utc: DateTime<Utc>,
    ) -> anyhow::Result<HashMap<CameraId, DailyCameraEventSummary>> {
        let from_str = from_utc.to_rfc3339_opts(SecondsFormat::Micros, true);
        let to_str = to_utc.to_rfc3339_opts(SecondsFormat::Micros, true);

        let connection = self.connection.lock().unwrap();
        let mut summaries: HashMap<CameraId, DailyCameraEventSummary> = HashMap::new();

        {
            let mut stmt = connection.prepare(
                "SELECT camera_id, event_type, COUNT(*)
                 FROM events
                 WHERE timestamp >= ?1 AND timestamp < ?2
                 GROUP BY camera_id, event_type",
            )?;
            let rows = stmt.query_map(rusqlite::params![&from_str, &to_str], |row| {
                let camera_id: CameraId = row.get(0)?;
                let event_type_raw: String = row.get(1)?;
                let count: i64 = row.get(2)?;
                Ok((camera_id, event_type_raw, count))
            })?;

            for row in rows {
                let (camera_id, event_type_raw, count) = row?;
                let count = count.max(0) as u64;
                if count == 0 {
                    continue;
                }
                let event_type = event_type_raw
                    .parse::<CameraEventType>()
                    .unwrap_or(CameraEventType::Motion);
                let entry = summaries.entry(camera_id).or_insert_with(|| {
                    DailyCameraEventSummary {
                        camera_id,
                        ..Default::default()
                    }
                });
                entry.total_events += count;
                *entry.by_event_type.entry(event_type).or_insert(0) += count;
            }
        }

        {
            let mut stmt = connection.prepare(
                "SELECT e.camera_id, eo.object_class, COUNT(*)
                 FROM event_objects eo
                 INNER JOIN events e ON e.id = eo.event_id
                 WHERE e.timestamp >= ?1 AND e.timestamp < ?2
                 GROUP BY e.camera_id, eo.object_class",
            )?;
            let rows = stmt.query_map(rusqlite::params![&from_str, &to_str], |row| {
                let camera_id: CameraId = row.get(0)?;
                let class_raw: String = row.get(1)?;
                let count: i64 = row.get(2)?;
                Ok((camera_id, class_raw, count))
            })?;

            let mut object_maps: HashMap<CameraId, HashMap<ObjectClass, u64>> = HashMap::new();
            for row in rows {
                let (camera_id, class_raw, count) = row?;
                let count = count.max(0) as u64;
                if count == 0 {
                    continue;
                }
                let class = ObjectClass::from(class_raw.as_str());
                *object_maps
                    .entry(camera_id)
                    .or_default()
                    .entry(class)
                    .or_insert(0) += count;
            }

            for (camera_id, map) in object_maps {
                let entry = summaries.entry(camera_id).or_insert_with(|| {
                    DailyCameraEventSummary {
                        camera_id,
                        ..Default::default()
                    }
                });
                let mut counts: Vec<(ObjectClass, u64)> = map.into_iter().collect();
                counts.sort_by(|a, b| {
                    b.1.cmp(&a.1)
                        .then_with(|| a.0.to_string().cmp(&b.0.to_string()))
                });
                entry.by_object_class = counts;
            }
        }

        Ok(summaries)
    }

    pub fn seed_daily_report_baseline_if_empty(
        &self,
        yesterday_date: &str,
        seeded_at: DateTime<Utc>,
    ) -> anyhow::Result<bool> {
        let connection = self.connection.lock().unwrap();
        let tx = connection.unchecked_transaction()?;
        let sent_count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM daily_reports WHERE report_sent_at IS NOT NULL",
            [],
            |row| row.get(0),
        )?;
        if sent_count > 0 {
            return Ok(false);
        }

        let ts_str = seeded_at.to_rfc3339_opts(SecondsFormat::Micros, true);
        tx.execute(
            "INSERT INTO daily_reports (report_date, report_sent_at)
             VALUES (?1, ?2)
             ON CONFLICT(report_date) DO UPDATE SET report_sent_at = COALESCE(daily_reports.report_sent_at, excluded.report_sent_at)",
            rusqlite::params![yesterday_date, &ts_str],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn get_latest_sent_daily_report_date(&self) -> anyhow::Result<Option<String>> {
        let connection = self.connection.lock().unwrap();
        let latest: Option<String> = connection.query_row(
            "SELECT MAX(report_date) FROM daily_reports WHERE report_sent_at IS NOT NULL",
            [],
            |row| row.get(0),
        )?;
        Ok(latest)
    }

    pub fn is_daily_report_sent(&self, report_date: &str) -> anyhow::Result<bool> {
        let connection = self.connection.lock().unwrap();
        let exists: i64 = connection.query_row(
            "SELECT EXISTS(SELECT 1 FROM daily_reports WHERE report_date = ?1 AND report_sent_at IS NOT NULL)",
            rusqlite::params![report_date],
            |row| row.get(0),
        )?;
        Ok(exists != 0)
    }

    pub fn mark_daily_report_sent(
        &self,
        report_date: &str,
        sent_at: DateTime<Utc>,
    ) -> anyhow::Result<()> {
        let connection = self.connection.lock().unwrap();
        let ts_str = sent_at.to_rfc3339_opts(SecondsFormat::Micros, true);
        connection.execute(
            "INSERT INTO daily_reports (report_date, report_sent_at)
             VALUES (?1, ?2)
             ON CONFLICT(report_date) DO UPDATE SET report_sent_at = excluded.report_sent_at",
            rusqlite::params![report_date, &ts_str],
        )?;
        Ok(())
    }

    pub fn get_daily_report_record(
        &self,
        report_date: &str,
    ) -> anyhow::Result<Option<DailyReportRecord>> {
        let connection = self.connection.lock().unwrap();
        let record = connection
            .query_row(
                "SELECT report_date, report_sent_at, timelapse_video_path, camera_count, frame_count, duration_secs, file_size_bytes
                 FROM daily_reports
                 WHERE report_date = ?1",
                rusqlite::params![report_date],
                map_daily_report_row,
            )
            .optional()?;
        Ok(record)
    }

    pub fn upsert_daily_timelapse_metadata(
        &self,
        report_date: &str,
        video_path: &str,
        camera_count: u32,
        frame_count: u32,
        duration_secs: f64,
        file_size_bytes: u64,
    ) -> anyhow::Result<()> {
        let connection = self.connection.lock().unwrap();
        connection.execute(
            "INSERT INTO daily_reports (report_date, timelapse_video_path, camera_count, frame_count, duration_secs, file_size_bytes)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(report_date) DO UPDATE SET
                 timelapse_video_path = excluded.timelapse_video_path,
                 camera_count = excluded.camera_count,
                 frame_count = excluded.frame_count,
                 duration_secs = excluded.duration_secs,
                 file_size_bytes = excluded.file_size_bytes",
            rusqlite::params![
                report_date,
                video_path,
                camera_count as i64,
                frame_count as i64,
                duration_secs,
                file_size_bytes as i64,
            ],
        )?;
        Ok(())
    }

    pub fn clear_daily_timelapse_metadata(&self, report_date: &str) -> anyhow::Result<bool> {
        let connection = self.connection.lock().unwrap();
        let updated = connection.execute(
            "UPDATE daily_reports
             SET timelapse_video_path = NULL,
                 camera_count = 0,
                 frame_count = 0,
                 duration_secs = 0.0,
                 file_size_bytes = 0
             WHERE report_date = ?1",
            rusqlite::params![report_date],
        )?;
        Ok(updated > 0)
    }

    pub fn list_daily_timelapses(&self) -> anyhow::Result<Vec<DailyReportRecord>> {
        let connection = self.connection.lock().unwrap();
        let mut stmt = connection.prepare(
            "SELECT report_date, report_sent_at, timelapse_video_path, camera_count, frame_count, duration_secs, file_size_bytes
             FROM daily_reports
             WHERE timelapse_video_path IS NOT NULL
             ORDER BY report_date DESC",
        )?;
        let rows = stmt.query_map([], map_daily_report_row)?;
        let mut result = Vec::new();
        for row in rows {
            result.push(row?);
        }
        Ok(result)
    }
}

fn map_daily_report_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DailyReportRecord> {
    let report_date: String = row.get(0)?;
    let sent_at_raw: Option<String> = row.get(1)?;
    let report_sent_at = match sent_at_raw {
        Some(raw) => Some(
            DateTime::parse_from_rfc3339(&raw)
                .map(|dt| dt.with_timezone(&Utc))
                .map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(
                        1,
                        rusqlite::types::Type::Text,
                        Box::new(e),
                    )
                })?,
        ),
        None => None,
    };
    let timelapse_video_path: Option<String> = row.get(2)?;
    let camera_count: i64 = row.get(3)?;
    let frame_count: i64 = row.get(4)?;
    let duration_secs: f64 = row.get(5)?;
    let file_size_bytes: i64 = row.get(6)?;
    Ok(DailyReportRecord {
        report_date,
        report_sent_at,
        timelapse_video_path,
        camera_count: camera_count.max(0) as u32,
        frame_count: frame_count.max(0) as u32,
        duration_secs,
        file_size_bytes: file_size_bytes.max(0) as u64,
    })
}

fn map_cleanup_target(row: &rusqlite::Row<'_>) -> rusqlite::Result<EventCleanupTarget> {
    let id: EventId = row.get(0)?;
    let snapshot_path: Option<String> = row.get(1)?;
    let snapshot_size_bytes: i64 = row.get(2)?;
    Ok(EventCleanupTarget {
        id,
        snapshot_path,
        snapshot_size_bytes: snapshot_size_bytes.max(0) as u64,
    })
}

fn map_event_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredEvent> {
    let id: EventId = row.get("id")?;
    let camera_id: CameraId = row.get("camera_id")?;
    let camera_name: String = row.get("camera_name")?;
    let event_type_raw: String = row.get("event_type")?;
    let timestamp_raw: String = row.get("timestamp")?;
    let snapshot_path: Option<String> = row.get("snapshot_path")?;
    let snapshot_size_bytes: i64 = row.get("snapshot_size_bytes")?;

    let event_type = event_type_raw
        .parse::<CameraEventType>()
        .unwrap_or(CameraEventType::Motion);
    let timestamp = DateTime::parse_from_rfc3339(&timestamp_raw)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(e))
        })?;

    Ok(StoredEvent {
        id,
        camera_id,
        camera_name,
        event_type,
        timestamp,
        snapshot_path,
        snapshot_size_bytes: snapshot_size_bytes.max(0) as u64,
        objects: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::domain::{
        camera::CameraEventType,
        event::NewStoredEvent,
        object::{BoundingBox, Object, ObjectClass},
    };
    use chrono::{TimeZone, Utc};

    #[test]
    fn test_db_store_inserts_and_paginates_events_newest_first_with_objects() {
        let store = DbStore::new_in_memory().unwrap();
        let t1 = Utc.with_ymd_and_hms(2026, 12, 3, 10, 0, 0).unwrap();
        let t2 = Utc.with_ymd_and_hms(2026, 12, 3, 10, 5, 0).unwrap();
        let t3 = Utc.with_ymd_and_hms(2026, 12, 3, 10, 10, 0).unwrap();

        let e1 = store
            .insert_event(&NewStoredEvent {
                camera_id: 1,
                camera_name: "Front".to_string(),
                event_type: CameraEventType::Motion,
                timestamp: t1,
                snapshot_path: Some("2026-12-03/1_1.jpg".to_string()),
                snapshot_size_bytes: 100,
                objects: vec![],
            })
            .unwrap();

        let e2 = store
            .insert_event(&NewStoredEvent {
                camera_id: 2,
                camera_name: "NVR [CH2]".to_string(),
                event_type: CameraEventType::ManualDetection,
                timestamp: t2,
                snapshot_path: Some("2026-12-03/2_2.jpg".to_string()),
                snapshot_size_bytes: 2048,
                objects: vec![Object {
                    class: ObjectClass::Person,
                    confidence: 0.93,
                    bbox: BoundingBox {
                        x1: 1.0,
                        y1: 2.0,
                        x2: 30.0,
                        y2: 40.0,
                    },
                }],
            })
            .unwrap();

        let e3 = store
            .insert_event(&NewStoredEvent {
                camera_id: 1,
                camera_name: "Front".to_string(),
                event_type: CameraEventType::Tamper,
                timestamp: t3,
                snapshot_path: None,
                snapshot_size_bytes: 0,
                objects: vec![],
            })
            .unwrap();

        let page1 = store
            .get_events_paginated(&app_core::domain::event::EventFilter::default(), 1, 2)
            .unwrap();
        assert_eq!(page1.total, 3);
        assert_eq!(page1.page, 1);
        assert_eq!(page1.limit, 2);
        assert_eq!(page1.events.len(), 2);
        assert_eq!(page1.events[0].id, e3.id);
        assert_eq!(page1.events[0].event_type, CameraEventType::Tamper);
        assert_eq!(page1.events[1].id, e2.id);
        assert_eq!(page1.events[1].camera_name, "NVR [CH2]");
        assert_eq!(page1.events[1].objects.len(), 1);
        assert_eq!(page1.events[1].objects[0].class, ObjectClass::Person);

        let page2 = store
            .get_events_paginated(&app_core::domain::event::EventFilter::default(), 2, 2)
            .unwrap();
        assert_eq!(page2.events.len(), 1);
        assert_eq!(page2.events[0].id, e1.id);

        let fetched = store.get_event_by_id(e2.id).unwrap().unwrap();
        assert_eq!(fetched.snapshot_path.as_deref(), Some("2026-12-03/2_2.jpg"));
        assert_eq!(fetched.snapshot_size_bytes, 2048);
    }

    #[test]
    fn test_db_store_enables_wal_on_file_and_foreign_key_cascade() {
        let temp_dir = std::env::temp_dir().join(format!(
            "oet_db_wal_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();
        let db_path = temp_dir.join("test.db");

        {
            let store = DbStore::new_at_path(&db_path).unwrap();
            let conn = store.connection.lock().unwrap();
            let journal_mode: String = conn
                .query_row("PRAGMA journal_mode;", [], |row| row.get(0))
                .unwrap();
            let foreign_keys: i64 = conn
                .query_row("PRAGMA foreign_keys;", [], |row| row.get(0))
                .unwrap();
            assert_eq!(journal_mode.to_ascii_lowercase(), "wal");
            assert_eq!(foreign_keys, 1);
            drop(conn);

            let inserted = store
                .insert_event(&NewStoredEvent {
                    camera_id: 1,
                    camera_name: "Front".to_string(),
                    event_type: CameraEventType::Motion,
                    timestamp: Utc::now(),
                    snapshot_path: None,
                    snapshot_size_bytes: 0,
                    objects: vec![Object {
                        class: ObjectClass::Car,
                        confidence: 0.85,
                        bbox: BoundingBox {
                            x1: 0.0,
                            y1: 0.0,
                            x2: 10.0,
                            y2: 10.0,
                        },
                    }],
                })
                .unwrap();

            let conn = store.connection.lock().unwrap();
            conn.execute("DELETE FROM events WHERE id = ?1", [inserted.id])
                .unwrap();
            let child_count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM event_objects WHERE event_id = ?1",
                    [inserted.id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(child_count, 0);
        }

        let _ = std::fs::remove_dir_all(&temp_dir);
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

    #[test]
    fn test_db_store_filters_events_individually_and_combined_without_duplicates() {
        use app_core::domain::event::EventFilter;

        let store = DbStore::new_in_memory().unwrap();
        let t1 = Utc.with_ymd_and_hms(2026, 12, 1, 9, 0, 0).unwrap();
        let t2 = Utc.with_ymd_and_hms(2026, 12, 2, 12, 0, 0).unwrap();
        let t3 = Utc.with_ymd_and_hms(2026, 12, 2, 15, 0, 0).unwrap();
        let t4 = Utc.with_ymd_and_hms(2026, 12, 3, 18, 0, 0).unwrap();

        let e1 = store
            .insert_event(&NewStoredEvent {
                camera_id: 1,
                camera_name: "Front".to_string(),
                event_type: CameraEventType::Motion,
                timestamp: t1,
                snapshot_path: None,
                snapshot_size_bytes: 0,
                objects: vec![make_obj(ObjectClass::Car)],
            })
            .unwrap();

        let e2 = store
            .insert_event(&NewStoredEvent {
                camera_id: 2,
                camera_name: "Driveway".to_string(),
                event_type: CameraEventType::ManualDetection,
                timestamp: t2,
                snapshot_path: None,
                snapshot_size_bytes: 0,
                objects: vec![
                    make_obj(ObjectClass::Person),
                    make_obj(ObjectClass::Person),
                    make_obj(ObjectClass::Car),
                ],
            })
            .unwrap();

        let e3 = store
            .insert_event(&NewStoredEvent {
                camera_id: 2,
                camera_name: "Driveway".to_string(),
                event_type: CameraEventType::Tamper,
                timestamp: t3,
                snapshot_path: None,
                snapshot_size_bytes: 0,
                objects: vec![],
            })
            .unwrap();

        let e4 = store
            .insert_event(&NewStoredEvent {
                camera_id: 2,
                camera_name: "Driveway".to_string(),
                event_type: CameraEventType::Motion,
                timestamp: t4,
                snapshot_path: None,
                snapshot_size_bytes: 0,
                objects: vec![make_obj(ObjectClass::Person), make_obj(ObjectClass::Dog)],
            })
            .unwrap();

        // Date range filter (inclusive)
        let range_page = store
            .get_events_paginated(
                &EventFilter {
                    from: Some(t2),
                    to: Some(t3),
                    ..Default::default()
                },
                1,
                10,
            )
            .unwrap();
        assert_eq!(range_page.total, 2);
        assert_eq!(
            range_page.events.iter().map(|e| e.id).collect::<Vec<_>>(),
            vec![e3.id, e2.id]
        );

        // Camera filter
        let cam_page = store
            .get_events_paginated(
                &EventFilter {
                    camera_id: Some(1),
                    ..Default::default()
                },
                1,
                10,
            )
            .unwrap();
        assert_eq!(cam_page.total, 1);
        assert_eq!(cam_page.events[0].id, e1.id);

        // Event type filter
        let type_page = store
            .get_events_paginated(
                &EventFilter {
                    event_type: Some(CameraEventType::Tamper),
                    ..Default::default()
                },
                1,
                10,
            )
            .unwrap();
        assert_eq!(type_page.total, 1);
        assert_eq!(type_page.events[0].id, e3.id);

        // ObjectClass filter must NOT duplicate e2 (which has 2 Person + 1 Car) and must keep all objects
        let obj_page = store
            .get_events_paginated(
                &EventFilter {
                    object_class: Some(ObjectClass::Person),
                    ..Default::default()
                },
                1,
                1,
            )
            .unwrap();
        assert_eq!(obj_page.total, 2);
        assert_eq!(obj_page.events.len(), 1);
        assert_eq!(obj_page.events[0].id, e4.id);

        let obj_page2 = store
            .get_events_paginated(
                &EventFilter {
                    object_class: Some(ObjectClass::Person),
                    ..Default::default()
                },
                2,
                1,
            )
            .unwrap();
        assert_eq!(obj_page2.total, 2);
        assert_eq!(obj_page2.events.len(), 1);
        assert_eq!(obj_page2.events[0].id, e2.id);
        assert_eq!(obj_page2.events[0].objects.len(), 3);

        // Combined filter
        let combined_page = store
            .get_events_paginated(
                &EventFilter {
                    from: Some(t2),
                    to: Some(t4),
                    camera_id: Some(2),
                    event_type: Some(CameraEventType::Motion),
                    object_class: Some(ObjectClass::Dog),
                },
                1,
                10,
            )
            .unwrap();
        assert_eq!(combined_page.total, 1);
        assert_eq!(combined_page.events[0].id, e4.id);
    }

    #[test]
    fn test_db_store_delete_event_removes_row_cascades_objects_and_returns_deleted_event() {
        let store = DbStore::new_in_memory().unwrap();
        let inserted = store
            .insert_event(&NewStoredEvent {
                camera_id: 4,
                camera_name: "Backyard [CH1]".to_string(),
                event_type: CameraEventType::Motion,
                timestamp: Utc.with_ymd_and_hms(2026, 12, 3, 12, 0, 0).unwrap(),
                snapshot_path: Some("2026-12-03/4_123.jpg".to_string()),
                snapshot_size_bytes: 512,
                objects: vec![Object {
                    class: ObjectClass::Person,
                    confidence: 0.91,
                    bbox: BoundingBox {
                        x1: 1.0,
                        y1: 2.0,
                        x2: 3.0,
                        y2: 4.0,
                    },
                }],
            })
            .unwrap();

        let deleted = store
            .delete_event(inserted.id)
            .unwrap()
            .expect("existing event should be returned on delete");
        assert_eq!(deleted.id, inserted.id);
        assert_eq!(
            deleted.snapshot_path.as_deref(),
            Some("2026-12-03/4_123.jpg")
        );
        assert_eq!(deleted.objects.len(), 1);
        assert!(store.get_event_by_id(inserted.id).unwrap().is_none());

        let conn = store.connection.lock().unwrap();
        let child_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM event_objects WHERE event_id = ?1",
                [inserted.id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(child_count, 0);
        drop(conn);

        assert!(store.delete_event(inserted.id).unwrap().is_none());
        assert!(store.delete_event(999_999).unwrap().is_none());
    }

    #[test]
    fn test_db_store_migrates_legacy_settings_table_and_persists_event_retention() {
        use app_core::domain::config::{CleanupMode, EventRetentionConfig};

        let conn = Connection::open_in_memory().unwrap();
        DbStore::configure_connection(&conn).unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                polling_seconds INTEGER NOT NULL,
                between_seconds INTEGER NOT NULL,
                send_errors BOOLEAN NOT NULL,
                auto_renewal BOOLEAN NOT NULL,
                recording_clip INTEGER NOT NULL,
                detector_enable BOOLEAN NOT NULL,
                detector_min_confidence DECIMAL NOT NULL,
                detector_types TEXT NOT NULL,
                manual_detection_enable BOOLEAN NOT NULL DEFAULT 0,
                manual_detection_interval INTEGER NOT NULL DEFAULT 30,
                manual_detection_types TEXT NOT NULL DEFAULT '',
                updated_by_chat_id INTEGER NOT NULL
            );
            INSERT INTO settings (
                id, polling_seconds, between_seconds, send_errors, auto_renewal,
                recording_clip, detector_enable, detector_min_confidence, detector_types,
                manual_detection_enable, manual_detection_interval, manual_detection_types,
                updated_by_chat_id
            ) VALUES (1, 2, 300, 1, 0, 15, 1, 0.5, 'person', 0, 30, '', 0);",
        )
        .unwrap();

        let store = DbStore {
            connection: Mutex::new(conn),
        };
        store.create_tables();

        let loaded = store
            .get_config()
            .unwrap()
            .expect("settings row should exist");
        assert_eq!(loaded.events.max_storage_mb, 1024);
        assert_eq!(loaded.events.max_age_days, 30);
        assert_eq!(loaded.events.cleanup_mode, CleanupMode::DeleteAll);

        let mut updated = loaded.clone();
        updated.events = EventRetentionConfig {
            max_storage_mb: 512,
            max_age_days: 7,
            cleanup_mode: CleanupMode::DeleteSnapshotOnly,
        };
        store.update_config(0, &updated);

        let reloaded = store
            .get_config()
            .unwrap()
            .expect("updated settings row should exist");
        assert_eq!(reloaded.events.max_storage_mb, 512);
        assert_eq!(reloaded.events.max_age_days, 7);
        assert_eq!(
            reloaded.events.cleanup_mode,
            CleanupMode::DeleteSnapshotOnly
        );
    }

    #[test]
    fn test_db_store_migrates_legacy_cameras_table_and_persists_timelapse_enabled() {
        let conn = Connection::open_in_memory().unwrap();
        DbStore::configure_connection(&conn).unwrap();
        conn.execute_batch(
            "CREATE TABLE cameras (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT,
                uri TEXT,
                address TEXT NOT NULL UNIQUE,
                username TEXT,
                password TEXT,
                snapshot_uri TEXT NULL,
                snapshot_method TEXT NOT NULL DEFAULT 'api',
                rtsp_uri TEXT NULL,
                multi_channel_detection BOOLEAN NOT NULL DEFAULT 0
            );
            INSERT INTO cameras (name, uri, address, username, password)
            VALUES ('Front', 'http://192.168.1.10', 'uuid:10', 'admin', 'secret');",
        )
        .unwrap();

        let store = DbStore {
            connection: Mutex::new(conn),
        };
        store.create_tables();

        let cameras = store.get_cameras().unwrap();
        assert_eq!(cameras.len(), 1);
        assert!(cameras[0].timelapse_enabled);

        store.update_timelapse_enabled(cameras[0].id, false);
        let updated = store.get_cameras().unwrap();
        assert!(!updated[0].timelapse_enabled);

        // Newly inserted cameras default to timelapse_enabled = true
        let new_id = store
            .insert_camera(
                "Back",
                "uuid:11",
                &CameraConnectionData {
                    uri: "http://192.168.1.11".to_string(),
                    username: "admin".to_string(),
                    password: "secret".to_string(),
                },
                &None,
                &None,
            )
            .unwrap();
        let all = store.get_cameras().unwrap();
        let inserted = all.iter().find(|c| c.id == new_id).unwrap();
        assert!(inserted.timelapse_enabled);
    }

    #[test]
    fn test_db_store_migrates_legacy_settings_table_and_persists_timelapse_config() {
        use app_core::domain::config::TimelapseConfig;

        let conn = Connection::open_in_memory().unwrap();
        DbStore::configure_connection(&conn).unwrap();
        conn.execute_batch(
            "CREATE TABLE settings (
                id INTEGER PRIMARY KEY CHECK (id = 1),
                polling_seconds INTEGER NOT NULL,
                between_seconds INTEGER NOT NULL,
                send_errors BOOLEAN NOT NULL,
                auto_renewal BOOLEAN NOT NULL,
                recording_clip INTEGER NOT NULL,
                detector_enable BOOLEAN NOT NULL,
                detector_min_confidence DECIMAL NOT NULL,
                detector_types TEXT NOT NULL,
                manual_detection_enable BOOLEAN NOT NULL DEFAULT 0,
                manual_detection_interval INTEGER NOT NULL DEFAULT 30,
                manual_detection_types TEXT NOT NULL DEFAULT '',
                events_max_storage_mb INTEGER NOT NULL DEFAULT 1024,
                events_max_age_days INTEGER NOT NULL DEFAULT 30,
                events_cleanup_mode TEXT NOT NULL DEFAULT 'delete_all',
                updated_by_chat_id INTEGER NOT NULL
            );
            INSERT INTO settings (
                id, polling_seconds, between_seconds, send_errors, auto_renewal,
                recording_clip, detector_enable, detector_min_confidence, detector_types,
                manual_detection_enable, manual_detection_interval, manual_detection_types,
                events_max_storage_mb, events_max_age_days, events_cleanup_mode,
                updated_by_chat_id
            ) VALUES (1, 2, 300, 1, 0, 15, 1, 0.5, 'person', 0, 30, '', 1024, 30, 'delete_all', 0);",
        )
        .unwrap();

        let store = DbStore {
            connection: Mutex::new(conn),
        };
        store.create_tables();

        let loaded = store
            .get_config()
            .unwrap()
            .expect("settings row should exist");
        assert!(!loaded.timelapse.enable);
        assert!(loaded.timelapse.send_in_daily_report);
        assert_eq!(loaded.timelapse.interval_minutes, 30);
        assert_eq!(loaded.timelapse.target_duration_per_camera_seconds, 10);
        assert_eq!(loaded.timelapse.retention_days, 7);

        let mut updated = loaded.clone();
        updated.timelapse = TimelapseConfig {
            enable: true,
            send_in_daily_report: false,
            interval_minutes: 15,
            target_duration_per_camera_seconds: 20,
            retention_days: 14,
        };
        store.update_config(0, &updated);

        let reloaded = store
            .get_config()
            .unwrap()
            .expect("updated settings row should exist");
        assert_eq!(reloaded.timelapse, updated.timelapse);
    }

    #[test]
    fn test_db_store_empty_detector_and_manual_detection_types_roundtrip_as_empty() {
        let store = DbStore::new_in_memory().unwrap();
        let mut cfg = BotConfig {
            polling_seconds: 1,
            between_seconds: 600,
            send_errors: false,
            auto_renewal: false,
            recording_clip: 10,
            detector: DetectorConfig {
                enable: true,
                min_confidence: 0.5,
                types: vec![ObjectClass::Person],
            },
            manual_detection: ManualDetectionConfig {
                enable: true,
                interval_seconds: 30,
                types: vec![],
            },
            events: EventRetentionConfig::default(),
            timelapse: TimelapseConfig::default(),
        };
        store.update_config(0, &cfg);

        let loaded = store.get_config().unwrap().expect("settings row should exist");
        assert!(
            loaded.manual_detection.types.is_empty(),
            "empty manual_detection.types must not deserialize as Unknown, got {:?}",
            loaded.manual_detection.types
        );

        // Explicit Unknown must still round-trip when selected manually
        cfg.manual_detection.types = vec![ObjectClass::Person, ObjectClass::Unknown];
        store.update_config(0, &cfg);
        let reloaded = store.get_config().unwrap().expect("settings row should exist");
        assert_eq!(
            reloaded.manual_detection.types,
            vec![ObjectClass::Person, ObjectClass::Unknown]
        );
    }

    #[test]
    fn test_db_store_aggregates_daily_event_summaries_within_half_open_utc_window() {
        use app_core::domain::daily_report::local_day_utc_window;
        use chrono::{FixedOffset, NaiveDate};

        let store = DbStore::new_in_memory().unwrap();
        let tz = FixedOffset::east_opt(2 * 3600).unwrap();
        let date = NaiveDate::from_ymd_opt(2026, 12, 6).unwrap();
        let (start_utc, end_utc) = local_day_utc_window(date, &tz).unwrap();

        // Just before start_utc -> belongs to previous day (excluded)
        store
            .insert_event(&NewStoredEvent {
                camera_id: 1,
                camera_name: "Front".to_string(),
                event_type: CameraEventType::Motion,
                timestamp: start_utc - chrono::Duration::seconds(1),
                snapshot_path: None,
                snapshot_size_bytes: 0,
                objects: vec![make_obj(ObjectClass::Person)],
            })
            .unwrap();

        // Exactly at start_utc -> included
        store
            .insert_event(&NewStoredEvent {
                camera_id: 1,
                camera_name: "Front".to_string(),
                event_type: CameraEventType::Motion,
                timestamp: start_utc,
                snapshot_path: None,
                snapshot_size_bytes: 0,
                objects: vec![make_obj(ObjectClass::Person), make_obj(ObjectClass::Car)],
            })
            .unwrap();

        // Mid-day on same camera -> included
        store
            .insert_event(&NewStoredEvent {
                camera_id: 1,
                camera_name: "Front".to_string(),
                event_type: CameraEventType::ManualDetection,
                timestamp: start_utc + chrono::Duration::hours(10),
                snapshot_path: None,
                snapshot_size_bytes: 0,
                objects: vec![make_obj(ObjectClass::Person), make_obj(ObjectClass::Person)],
            })
            .unwrap();

        // Just before end_utc on camera 2 -> included
        store
            .insert_event(&NewStoredEvent {
                camera_id: 2,
                camera_name: "Gate".to_string(),
                event_type: CameraEventType::Tamper,
                timestamp: end_utc - chrono::Duration::milliseconds(1),
                snapshot_path: None,
                snapshot_size_bytes: 0,
                objects: vec![],
            })
            .unwrap();

        // Exactly at end_utc -> belongs to next day (excluded by half-open [start, end))
        store
            .insert_event(&NewStoredEvent {
                camera_id: 2,
                camera_name: "Gate".to_string(),
                event_type: CameraEventType::Motion,
                timestamp: end_utc,
                snapshot_path: None,
                snapshot_size_bytes: 0,
                objects: vec![make_obj(ObjectClass::Dog)],
            })
            .unwrap();

        let summaries = store.get_daily_event_summaries(start_utc, end_utc).unwrap();
        assert_eq!(summaries.len(), 2);

        let cam1 = summaries.get(&1).expect("camera 1 summary");
        assert_eq!(cam1.camera_id, 1);
        assert_eq!(cam1.total_events, 2);
        assert_eq!(cam1.by_event_type.get(&CameraEventType::Motion), Some(&1));
        assert_eq!(
            cam1.by_event_type.get(&CameraEventType::ManualDetection),
            Some(&1)
        );
        assert_eq!(cam1.by_event_type.get(&CameraEventType::Tamper), None);
        assert_eq!(
            cam1.by_object_class,
            vec![(ObjectClass::Person, 3), (ObjectClass::Car, 1)]
        );

        let cam2 = summaries.get(&2).expect("camera 2 summary");
        assert_eq!(cam2.camera_id, 2);
        assert_eq!(cam2.total_events, 1);
        assert_eq!(cam2.by_event_type.get(&CameraEventType::Tamper), Some(&1));
        assert!(cam2.by_object_class.is_empty());
    }

    #[test]
    fn test_db_store_daily_reports_ledger_seeding_idempotency_and_null_sent_at_handling() {
        let store = DbStore::new_in_memory().unwrap();
        let t1 = Utc.with_ymd_and_hms(2026, 12, 7, 10, 0, 0).unwrap();
        let t2 = Utc.with_ymd_and_hms(2026, 12, 8, 0, 0, 2).unwrap();

        assert_eq!(store.get_latest_sent_daily_report_date().unwrap(), None);
        assert!(!store.is_daily_report_sent("2026-12-06").unwrap());

        // Fresh empty database seeds yesterday's baseline once.
        assert!(store.seed_daily_report_baseline_if_empty("2026-12-06", t1).unwrap());
        assert!(!store.seed_daily_report_baseline_if_empty("2026-12-07", t2).unwrap());
        assert_eq!(
            store.get_latest_sent_daily_report_date().unwrap().as_deref(),
            Some("2026-12-06")
        );
        assert!(store.is_daily_report_sent("2026-12-06").unwrap());

        // A pre-existing row with report_sent_at = NULL (e.g. on-demand preview) does not count as sent.
        {
            let conn = store.connection.lock().unwrap();
            conn.execute(
                "INSERT INTO daily_reports (report_date, report_sent_at, timelapse_video_path, camera_count, frame_count, duration_secs, file_size_bytes)
                 VALUES ('2026-12-07', NULL, '/tmp/2026-12-07.mp4', 2, 48, 20.0, 12345)",
                [],
            )
            .unwrap();
        }
        assert!(!store.is_daily_report_sent("2026-12-07").unwrap());
        assert_eq!(
            store.get_latest_sent_daily_report_date().unwrap().as_deref(),
            Some("2026-12-06")
        );

        // Marking 2026-12-07 sent updates report_sent_at while preserving video metadata.
        store.mark_daily_report_sent("2026-12-07", t2).unwrap();
        store.mark_daily_report_sent("2026-12-07", t2).unwrap();
        assert!(store.is_daily_report_sent("2026-12-07").unwrap());
        assert_eq!(
            store.get_latest_sent_daily_report_date().unwrap().as_deref(),
            Some("2026-12-07")
        );
        let rec = store.get_daily_report_record("2026-12-07").unwrap().unwrap();
        assert_eq!(rec.report_sent_at, Some(t2));
        assert_eq!(
            rec.timelapse_video_path.as_deref(),
            Some("/tmp/2026-12-07.mp4")
        );
        assert_eq!(rec.camera_count, 2);
        assert_eq!(rec.frame_count, 48);
        assert_eq!(rec.file_size_bytes, 12345);
    }

    #[test]
    fn test_db_store_daily_timelapse_metadata_upsert_list_and_clear_preserves_sent_at() {
        let store = DbStore::new_in_memory().unwrap();
        let sent_at = Utc.with_ymd_and_hms(2026, 12, 7, 0, 0, 2).unwrap();
        store.mark_daily_report_sent("2026-12-06", sent_at).unwrap();

        // Upsert on already-sent row preserves report_sent_at
        store
            .upsert_daily_timelapse_metadata(
                "2026-12-06",
                "/data/timelapse/videos/2026-12-06.mp4",
                3,
                144,
                30.5,
                2_500_000,
            )
            .unwrap();
        let rec06 = store.get_daily_report_record("2026-12-06").unwrap().unwrap();
        assert_eq!(rec06.report_sent_at, Some(sent_at));
        assert_eq!(
            rec06.timelapse_video_path.as_deref(),
            Some("/data/timelapse/videos/2026-12-06.mp4")
        );
        assert_eq!(rec06.camera_count, 3);
        assert_eq!(rec06.frame_count, 144);
        assert!((rec06.duration_secs - 30.5).abs() < 1e-6);
        assert_eq!(rec06.file_size_bytes, 2_500_000);

        // Upsert on unsent row (e.g. today's on-demand build) leaves report_sent_at = None
        store
            .upsert_daily_timelapse_metadata(
                "2026-12-07",
                "/data/timelapse/videos/2026-12-07.mp4",
                2,
                20,
                10.0,
                900_000,
            )
            .unwrap();
        assert!(!store.is_daily_report_sent("2026-12-07").unwrap());

        // List returns newest first
        let list = store.list_daily_timelapses().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].report_date, "2026-12-07");
        assert_eq!(list[1].report_date, "2026-12-06");

        // Clearing metadata removes video info while preserving report_sent_at
        assert!(store.clear_daily_timelapse_metadata("2026-12-06").unwrap());
        let cleared = store.get_daily_report_record("2026-12-06").unwrap().unwrap();
        assert_eq!(cleared.report_sent_at, Some(sent_at));
        assert_eq!(cleared.timelapse_video_path, None);
        assert_eq!(cleared.camera_count, 0);
        assert_eq!(cleared.frame_count, 0);
        assert_eq!(cleared.file_size_bytes, 0);
        assert!(store.is_daily_report_sent("2026-12-06").unwrap());

        let list_after = store.list_daily_timelapses().unwrap();
        assert_eq!(list_after.len(), 1);
        assert_eq!(list_after[0].report_date, "2026-12-07");
    }

    #[test]
    fn test_db_store_daily_report_subscriptions_deduplicate_and_remove() {
        let store = DbStore::new_in_memory().unwrap();
        let id1 = store.insert_daily_report_subscription(187388769);
        let id2 = store.insert_daily_report_subscription(187388769);
        assert_eq!(id1, id2);
        store.insert_daily_report_subscription(372221537);

        let subs = store.get_daily_report_subscriptors().unwrap();
        assert_eq!(subs, vec![187388769, 372221537]);

        store.remove_daily_report_subscription(187388769);
        assert_eq!(store.get_daily_report_subscriptors().unwrap(), vec![372221537]);
    }
}
