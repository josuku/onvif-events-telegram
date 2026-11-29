use crate::domain::object::ObjectClass;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct AppConfig {
    pub telegram: TelegramConfig,
    #[serde(default)]
    pub http: HttpConfig,
    #[serde(rename = "default_config")]
    pub bot_config: BotConfig,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct HttpConfig {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    #[serde(default)]
    pub auth: AuthConfig,
}

impl Default for HttpConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            host: "0.0.0.0".to_string(),
            port: 8080,
            auth: AuthConfig::default(),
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
            },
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
}
