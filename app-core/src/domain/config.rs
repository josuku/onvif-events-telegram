use crate::domain::object::ObjectClass;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AppConfig {
    pub telegram: TelegramConfig,
    #[serde(default)]
    pub http: HttpConfig,
    #[serde(default)]
    pub events: EventsConfig,
    #[serde(default)]
    pub timelapse: TimelapseStorageConfig,
    #[serde(rename = "default_config")]
    pub bot_config: BotConfig,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct TimelapseStorageConfig {
    #[serde(default = "default_timelapse_dir")]
    pub dir: String,
}

fn default_timelapse_dir() -> String {
    "./data/timelapse".to_string()
}

impl Default for TimelapseStorageConfig {
    fn default() -> Self {
        Self {
            dir: default_timelapse_dir(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct EventsConfig {
    #[serde(default = "default_snapshots_dir")]
    pub snapshots_dir: String,
}

fn default_snapshots_dir() -> String {
    "./data/snapshots".to_string()
}

impl Default for EventsConfig {
    fn default() -> Self {
        Self {
            snapshots_dir: default_snapshots_dir(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct HttpConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub streaming: StreamingConfig,
    #[serde(default)]
    pub recording_playback: RecordingPlaybackConfig,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            host: "0.0.0.0".to_string(),
            port: 8080,
            auth: AuthConfig::default(),
            streaming: StreamingConfig::default(),
            recording_playback: RecordingPlaybackConfig::default(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct RecordingPlaybackConfig {
    #[serde(default = "default_playback_window_seconds")]
    pub window_seconds: u64,
    #[serde(default = "default_prefetch_lead_seconds")]
    pub prefetch_lead_seconds: u64,
    #[serde(default = "default_playback_cache_dir")]
    pub cache_dir: String,
    #[serde(default = "default_playback_cache_max_mb")]
    pub cache_max_mb: u64,
    #[serde(default = "default_playback_cache_ttl_minutes")]
    pub cache_ttl_minutes: u64,
}

fn default_playback_window_seconds() -> u64 {
    120
}

fn default_prefetch_lead_seconds() -> u64 {
    20
}

fn default_playback_cache_dir() -> String {
    "data/playback_cache".to_string()
}

fn default_playback_cache_max_mb() -> u64 {
    500
}

fn default_playback_cache_ttl_minutes() -> u64 {
    30
}

impl Default for RecordingPlaybackConfig {
    fn default() -> Self {
        Self {
            window_seconds: default_playback_window_seconds(),
            prefetch_lead_seconds: default_prefetch_lead_seconds(),
            cache_dir: default_playback_cache_dir(),
            cache_max_mb: default_playback_cache_max_mb(),
            cache_ttl_minutes: default_playback_cache_ttl_minutes(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct StreamProfileConfig {
    pub width: u32,
    pub fps: u32,
    pub jpeg_quality: u8,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct StreamingConfig {
    #[serde(default = "default_grid_profile")]
    pub grid: StreamProfileConfig,
    #[serde(default = "default_hd_profile")]
    pub hd: StreamProfileConfig,
    #[serde(default = "default_live_yolo_interval_ms")]
    pub live_yolo_interval_ms: u64,
}

fn default_grid_profile() -> StreamProfileConfig {
    StreamProfileConfig {
        width: 640,
        fps: 5,
        jpeg_quality: 5,
    }
}

fn default_hd_profile() -> StreamProfileConfig {
    StreamProfileConfig {
        width: 1280,
        fps: 10,
        jpeg_quality: 3,
    }
}

fn default_live_yolo_interval_ms() -> u64 {
    1500
}

impl Default for StreamingConfig {
    fn default() -> Self {
        Self {
            grid: default_grid_profile(),
            hd: default_hd_profile(),
            live_yolo_interval_ms: default_live_yolo_interval_ms(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct AuthConfig {
    pub enabled: bool,
    pub username: String,
    pub password: String,
    #[serde(default = "default_jwt_secret")]
    pub jwt_secret: String,
    #[serde(default = "default_token_expiration_hours")]
    pub token_expiration_hours: u64,
}

impl std::fmt::Debug for AuthConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthConfig")
            .field("enabled", &self.enabled)
            .field("username", &self.username)
            .field("password", &"[REDACTED]")
            .field("jwt_secret", &"[REDACTED]")
            .field("token_expiration_hours", &self.token_expiration_hours)
            .finish()
    }
}

fn default_jwt_secret() -> String {
    "onvif-events-telegram-jwt-secret-key-change-me".to_string()
}

fn default_token_expiration_hours() -> u64 {
    24
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            username: "admin".to_string(),
            password: "admin".to_string(),
            jwt_secret: default_jwt_secret(),
            token_expiration_hours: default_token_expiration_hours(),
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct TelegramConfig {
    pub bot_token: String,
    pub user_ids: Vec<String>,
}

impl std::fmt::Debug for TelegramConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TelegramConfig")
            .field("bot_token", &"[REDACTED]")
            .field("user_ids", &self.user_ids)
            .finish()
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct BotConfig {
    pub polling_seconds: u64,
    pub between_seconds: u64,
    pub send_errors: bool,
    pub auto_renewal: bool,
    pub recording_clip: u64,
    pub detector: DetectorConfig,
    #[serde(default)]
    pub manual_detection: ManualDetectionConfig,
    #[serde(default)]
    pub events: EventRetentionConfig,
    #[serde(default)]
    pub timelapse: TimelapseConfig,
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct TimelapseConfig {
    #[serde(default)]
    pub enable: bool,
    #[serde(default = "default_timelapse_send_in_daily_report")]
    pub send_in_daily_report: bool,
    #[serde(default = "default_timelapse_interval_minutes")]
    pub interval_minutes: u64,
    #[serde(default = "default_timelapse_target_duration_per_camera_seconds")]
    pub target_duration_per_camera_seconds: u64,
    #[serde(default = "default_timelapse_retention_days")]
    pub retention_days: u64,
}

#[derive(Serialize, Deserialize, Default, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct TimelapseConfigUpdate {
    pub enable: Option<bool>,
    pub send_in_daily_report: Option<bool>,
    pub interval_minutes: Option<u64>,
    pub target_duration_per_camera_seconds: Option<u64>,
    pub retention_days: Option<u64>,
}

impl TimelapseConfig {
    pub const MIN_INTERVAL_MINUTES: u64 = 5;
    pub const MAX_INTERVAL_MINUTES: u64 = 180;
    pub const MIN_TARGET_DURATION_SECONDS: u64 = 3;
    pub const MAX_TARGET_DURATION_SECONDS: u64 = 60;

    /// Applies any populated fields from `update` onto this config.
    pub fn apply_update(&mut self, update: &TimelapseConfigUpdate) {
        if let Some(v) = update.enable {
            self.enable = v;
        }
        if let Some(v) = update.send_in_daily_report {
            self.send_in_daily_report = v;
        }
        if let Some(v) = update.interval_minutes {
            self.interval_minutes = v;
        }
        if let Some(v) = update.target_duration_per_camera_seconds {
            self.target_duration_per_camera_seconds = v;
        }
        if let Some(v) = update.retention_days {
            self.retention_days = v;
        }
    }

    /// Validates runtime bounds for capture interval (`5..=180` min) and per-camera duration (`3..=60` s).
    pub fn validate(&self) -> anyhow::Result<()> {
        if !(Self::MIN_INTERVAL_MINUTES..=Self::MAX_INTERVAL_MINUTES)
            .contains(&self.interval_minutes)
        {
            anyhow::bail!(
                "interval_minutes must be between {} and {} (got {})",
                Self::MIN_INTERVAL_MINUTES,
                Self::MAX_INTERVAL_MINUTES,
                self.interval_minutes
            );
        }
        if !(Self::MIN_TARGET_DURATION_SECONDS..=Self::MAX_TARGET_DURATION_SECONDS)
            .contains(&self.target_duration_per_camera_seconds)
        {
            anyhow::bail!(
                "target_duration_per_camera_seconds must be between {} and {} (got {})",
                Self::MIN_TARGET_DURATION_SECONDS,
                Self::MAX_TARGET_DURATION_SECONDS,
                self.target_duration_per_camera_seconds
            );
        }
        Ok(())
    }
}

fn default_timelapse_send_in_daily_report() -> bool {
    true
}

fn default_timelapse_interval_minutes() -> u64 {
    30
}

fn default_timelapse_target_duration_per_camera_seconds() -> u64 {
    10
}

fn default_timelapse_retention_days() -> u64 {
    7
}

impl Default for TimelapseConfig {
    fn default() -> Self {
        Self {
            enable: false,
            send_in_daily_report: default_timelapse_send_in_daily_report(),
            interval_minutes: default_timelapse_interval_minutes(),
            target_duration_per_camera_seconds:
                default_timelapse_target_duration_per_camera_seconds(),
            retention_days: default_timelapse_retention_days(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub enum CleanupMode {
    #[default]
    DeleteAll,
    DeleteSnapshotOnly,
}

impl CleanupMode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::DeleteAll => "delete_all",
            Self::DeleteSnapshotOnly => "delete_snapshot_only",
        }
    }
}

impl std::fmt::Display for CleanupMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for CleanupMode {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "delete_all" => Ok(Self::DeleteAll),
            "delete_snapshot_only" => Ok(Self::DeleteSnapshotOnly),
            other => anyhow::bail!("invalid cleanup mode: '{other}'"),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct EventRetentionConfig {
    #[serde(default = "default_max_storage_mb")]
    pub max_storage_mb: u64,
    #[serde(default = "default_max_age_days")]
    pub max_age_days: u64,
    #[serde(default)]
    pub cleanup_mode: CleanupMode,
}

fn default_max_storage_mb() -> u64 {
    1024
}

fn default_max_age_days() -> u64 {
    30
}

impl Default for EventRetentionConfig {
    fn default() -> Self {
        Self {
            max_storage_mb: default_max_storage_mb(),
            max_age_days: default_max_age_days(),
            cleanup_mode: CleanupMode::default(),
        }
    }
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct DetectorConfig {
    pub enable: bool,
    pub min_confidence: f32,
    pub types: Vec<ObjectClass>,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]
pub struct ManualDetectionConfig {
    pub enable: bool,
    pub interval_seconds: u64,
    pub types: Vec<ObjectClass>,
}

impl Default for ManualDetectionConfig {
    fn default() -> Self {
        Self {
            enable: false,
            interval_seconds: 30,
            types: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_app_config_debug_redacts_secrets() {
        let cfg = AppConfig {
            telegram: TelegramConfig {
                bot_token: "123456:SECRET_TELEGRAM_TOKEN".to_string(),
                user_ids: vec!["42".to_string()],
            },
            http: HttpConfig {
                enabled: true,
                host: "0.0.0.0".to_string(),
                port: 8080,
                auth: AuthConfig {
                    enabled: true,
                    username: "admin".to_string(),
                    password: "SUPER_SECRET_PASSWORD".to_string(),
                    jwt_secret: "SUPER_SECRET_JWT_KEY".to_string(),
                    token_expiration_hours: 24,
                },
                streaming: StreamingConfig::default(),
                recording_playback: RecordingPlaybackConfig::default(),
            },
            events: EventsConfig::default(),
            timelapse: TimelapseStorageConfig::default(),
            bot_config: BotConfig {
                polling_seconds: 1,
                between_seconds: 600,
                send_errors: true,
                auto_renewal: false,
                recording_clip: 10,
                detector: DetectorConfig {
                    enable: false,
                    min_confidence: 0.5,
                    types: vec![],
                },
                manual_detection: ManualDetectionConfig::default(),
                events: EventRetentionConfig::default(),
                timelapse: TimelapseConfig::default(),
            },
        };

        let debug_output = format!("{:?}", cfg);
        assert!(debug_output.contains("[REDACTED]"));
        assert!(!debug_output.contains("SECRET_TELEGRAM_TOKEN"));
        assert!(!debug_output.contains("SUPER_SECRET_PASSWORD"));
        assert!(!debug_output.contains("SUPER_SECRET_JWT_KEY"));
    }

    #[test]
    fn test_bot_config_deserializes_without_manual_detection() {
        let json = r#"{
            "polling_seconds": 2,
            "between_seconds": 300,
            "send_errors": true,
            "auto_renewal": false,
            "recording_clip": 15,
            "detector": {
                "enable": true,
                "min_confidence": 0.6,
                "types": ["person"]
            }
        }"#;

        let bot_config: BotConfig = serde_json::from_str(json)
            .expect("BotConfig should deserialize without manual_detection");
        assert_eq!(bot_config.polling_seconds, 2);
        assert!(!bot_config.manual_detection.enable);
        assert_eq!(bot_config.manual_detection.interval_seconds, 30);
        assert!(bot_config.manual_detection.types.is_empty());
    }

    #[test]
    fn test_http_config_deserializes_without_streaming() {
        let json = r#"{
            "enabled": true,
            "host": "127.0.0.1",
            "port": 9090
        }"#;

        let http_config: HttpConfig = serde_json::from_str(json)
            .expect("HttpConfig should deserialize without streaming");
        assert_eq!(http_config.streaming.grid.width, 640);
        assert_eq!(http_config.streaming.grid.fps, 5);
        assert_eq!(http_config.streaming.grid.jpeg_quality, 5);
        assert_eq!(http_config.streaming.hd.width, 1280);
        assert_eq!(http_config.streaming.hd.fps, 10);
        assert_eq!(http_config.streaming.hd.jpeg_quality, 3);
        assert_eq!(http_config.streaming.live_yolo_interval_ms, 1500);
    }

    #[test]
    fn test_streaming_config_deserializes_partial_overrides() {
        let json = r#"{
            "grid": { "width": 480, "fps": 4, "jpeg_quality": 6 },
            "live_yolo_interval_ms": 2000
        }"#;

        let streaming: StreamingConfig = serde_json::from_str(json)
            .expect("StreamingConfig should deserialize partial overrides");
        assert_eq!(streaming.grid.width, 480);
        assert_eq!(streaming.grid.fps, 4);
        assert_eq!(streaming.grid.jpeg_quality, 6);
        assert_eq!(streaming.hd.width, 1280);
        assert_eq!(streaming.hd.fps, 10);
        assert_eq!(streaming.hd.jpeg_quality, 3);
        assert_eq!(streaming.live_yolo_interval_ms, 2000);
    }

    #[test]
    fn test_app_config_deserializes_without_events_uses_default_snapshots_dir() {
        let json = r#"{
            "telegram": {
                "bot_token": "tok",
                "user_ids": ["1"]
            },
            "default_config": {
                "polling_seconds": 1,
                "between_seconds": 600,
                "send_errors": true,
                "auto_renewal": false,
                "recording_clip": 10,
                "detector": {
                    "enable": false,
                    "min_confidence": 0.5,
                    "types": []
                }
            }
        }"#;

        let cfg: AppConfig =
            serde_json::from_str(json).expect("AppConfig should deserialize without events section");
        assert_eq!(cfg.events.snapshots_dir, "./data/snapshots");
    }

    #[test]
    fn test_app_config_deserializes_explicit_events_snapshots_dir() {
        let json = r#"{
            "telegram": {
                "bot_token": "tok",
                "user_ids": ["1"]
            },
            "events": {
                "snapshots_dir": "/var/lib/oet/snapshots"
            },
            "default_config": {
                "polling_seconds": 1,
                "between_seconds": 600,
                "send_errors": true,
                "auto_renewal": false,
                "recording_clip": 10,
                "detector": {
                    "enable": false,
                    "min_confidence": 0.5,
                    "types": []
                }
            }
        }"#;

        let cfg: AppConfig =
            serde_json::from_str(json).expect("AppConfig should deserialize explicit events");
        assert_eq!(cfg.events.snapshots_dir, "/var/lib/oet/snapshots");
    }

    #[test]
    fn test_bot_config_deserializes_without_events_retention_uses_defaults() {
        let json = r#"{
            "polling_seconds": 2,
            "between_seconds": 300,
            "send_errors": true,
            "auto_renewal": false,
            "recording_clip": 15,
            "detector": {
                "enable": true,
                "min_confidence": 0.6,
                "types": ["person"]
            }
        }"#;

        let bot_config: BotConfig = serde_json::from_str(json)
            .expect("BotConfig should deserialize without events retention");
        assert_eq!(bot_config.events.max_storage_mb, 1024);
        assert_eq!(bot_config.events.max_age_days, 30);
        assert_eq!(bot_config.events.cleanup_mode, CleanupMode::DeleteAll);
    }

    #[test]
    fn test_event_retention_config_deserializes_cleanup_modes_and_partial_overrides() {
        let json = r#"{
            "max_storage_mb": 512,
            "cleanup_mode": "delete_snapshot_only"
        }"#;

        let retention: EventRetentionConfig = serde_json::from_str(json)
            .expect("EventRetentionConfig should deserialize partial overrides");
        assert_eq!(retention.max_storage_mb, 512);
        assert_eq!(retention.max_age_days, 30);
        assert_eq!(retention.cleanup_mode, CleanupMode::DeleteSnapshotOnly);
        assert_eq!(retention.cleanup_mode.as_str(), "delete_snapshot_only");
        assert_eq!(
            "delete_all".parse::<CleanupMode>().unwrap(),
            CleanupMode::DeleteAll
        );
        assert_eq!(
            "delete_snapshot_only".parse::<CleanupMode>().unwrap(),
            CleanupMode::DeleteSnapshotOnly
        );
    }

    #[test]
    fn test_http_config_deserializes_without_recording_playback_uses_defaults() {
        let json = r#"{
            "enabled": true,
            "host": "127.0.0.1",
            "port": 8080
        }"#;

        let http_config: HttpConfig = serde_json::from_str(json)
            .expect("HttpConfig should deserialize without recording_playback");
        assert_eq!(http_config.recording_playback.window_seconds, 120);
        assert_eq!(http_config.recording_playback.prefetch_lead_seconds, 20);
        assert_eq!(
            http_config.recording_playback.cache_dir,
            "data/playback_cache"
        );
        assert_eq!(http_config.recording_playback.cache_max_mb, 500);
        assert_eq!(http_config.recording_playback.cache_ttl_minutes, 30);
    }

    #[test]
    fn test_recording_playback_config_deserializes_partial_overrides() {
        let json = r#"{
            "window_seconds": 90,
            "cache_max_mb": 1024
        }"#;

        let cfg: RecordingPlaybackConfig = serde_json::from_str(json)
            .expect("RecordingPlaybackConfig should deserialize partial overrides");
        assert_eq!(cfg.window_seconds, 90);
        assert_eq!(cfg.prefetch_lead_seconds, 20);
        assert_eq!(cfg.cache_dir, "data/playback_cache");
        assert_eq!(cfg.cache_max_mb, 1024);
        assert_eq!(cfg.cache_ttl_minutes, 30);
    }

    #[test]
    fn test_app_config_deserializes_without_timelapse_uses_default_dir() {
        let json = r#"{
            "telegram": {
                "bot_token": "tok",
                "user_ids": ["1"]
            },
            "default_config": {
                "polling_seconds": 1,
                "between_seconds": 600,
                "send_errors": true,
                "auto_renewal": false,
                "recording_clip": 10,
                "detector": {
                    "enable": false,
                    "min_confidence": 0.5,
                    "types": []
                }
            }
        }"#;

        let cfg: AppConfig = serde_json::from_str(json)
            .expect("AppConfig should deserialize without timelapse section");
        assert_eq!(cfg.timelapse.dir, "./data/timelapse");
    }

    #[test]
    fn test_app_config_deserializes_explicit_timelapse_dir() {
        let json = r#"{
            "telegram": {
                "bot_token": "tok",
                "user_ids": ["1"]
            },
            "timelapse": {
                "dir": "/var/lib/oet/timelapse"
            },
            "default_config": {
                "polling_seconds": 1,
                "between_seconds": 600,
                "send_errors": true,
                "auto_renewal": false,
                "recording_clip": 10,
                "detector": {
                    "enable": false,
                    "min_confidence": 0.5,
                    "types": []
                }
            }
        }"#;

        let cfg: AppConfig = serde_json::from_str(json)
            .expect("AppConfig should deserialize explicit timelapse section");
        assert_eq!(cfg.timelapse.dir, "/var/lib/oet/timelapse");
    }

    #[test]
    fn test_bot_config_deserializes_without_timelapse_uses_defaults() {
        let json = r#"{
            "polling_seconds": 2,
            "between_seconds": 300,
            "send_errors": true,
            "auto_renewal": false,
            "recording_clip": 15,
            "detector": {
                "enable": true,
                "min_confidence": 0.6,
                "types": ["person"]
            }
        }"#;

        let bot_config: BotConfig = serde_json::from_str(json)
            .expect("BotConfig should deserialize without timelapse");
        assert!(!bot_config.timelapse.enable);
        assert!(bot_config.timelapse.send_in_daily_report);
        assert_eq!(bot_config.timelapse.interval_minutes, 30);
        assert_eq!(bot_config.timelapse.target_duration_per_camera_seconds, 10);
        assert_eq!(bot_config.timelapse.retention_days, 7);
    }

    #[test]
    fn test_timelapse_config_validates_interval_and_duration_bounds() {
        let valid = TimelapseConfig::default();
        assert!(valid.validate().is_ok());

        let min_bounds = TimelapseConfig {
            interval_minutes: 5,
            target_duration_per_camera_seconds: 3,
            ..Default::default()
        };
        assert!(min_bounds.validate().is_ok());

        let max_bounds = TimelapseConfig {
            interval_minutes: 180,
            target_duration_per_camera_seconds: 60,
            ..Default::default()
        };
        assert!(max_bounds.validate().is_ok());

        let low_interval = TimelapseConfig {
            interval_minutes: 4,
            ..Default::default()
        };
        assert!(low_interval.validate().is_err());

        let high_interval = TimelapseConfig {
            interval_minutes: 181,
            ..Default::default()
        };
        assert!(high_interval.validate().is_err());

        let low_duration = TimelapseConfig {
            target_duration_per_camera_seconds: 2,
            ..Default::default()
        };
        assert!(low_duration.validate().is_err());

        let high_duration = TimelapseConfig {
            target_duration_per_camera_seconds: 61,
            ..Default::default()
        };
        assert!(high_duration.validate().is_err());
    }

    #[test]
    fn test_timelapse_config_apply_update_applies_partial_overrides() {
        let mut cfg = TimelapseConfig::default();
        cfg.apply_update(&TimelapseConfigUpdate {
            enable: Some(true),
            interval_minutes: Some(15),
            retention_days: Some(0),
            ..Default::default()
        });
        assert_eq!(
            cfg,
            TimelapseConfig {
                enable: true,
                send_in_daily_report: true,
                interval_minutes: 15,
                target_duration_per_camera_seconds: 10,
                retention_days: 0,
            }
        );
    }
}
