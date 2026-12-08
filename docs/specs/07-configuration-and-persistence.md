# Spec 07 — Configuration, Persistence & Logging

## Purpose

Define the `config.yaml` configuration schema, precedence rules between static YAML defaults and SQLite runtime overrides, secret redaction, SQLite persistence (`DbStore`), and daily log rotation.

## Actors & Interfaces

- **Domain Models**: `AppConfig`, `TelegramConfig`, `HttpConfig`, `AuthConfig`, `StreamingConfig`, `EventsConfig`, `BotConfig`, `DetectorConfig`, `ManualDetectionConfig`, `EventRetentionConfig`, `CleanupMode` (`app-core/src/domain/config.rs`)
- **Config Service**: `ConfigService` (`app-services/src/config_service.rs`)
- **Storage**: `MemoryRepository` (`repository/src/memory_repository.rs`), `DbStore` (`repository/src/db_store.rs`)
- **Example Template**: [`config.yaml.example`](../../config.yaml.example)

## Behavior & Business Rules

### 1. Configuration Schema (`AppConfig`)

Deserialized with `serde_yaml` from the CLI argument path (`onvif-events-telegram <CONFIG_FILE>`):

- **`telegram` (`TelegramConfig`)**:
  - `bot_token: String` (redacted in `Debug` as `"[REDACTED]"`)
  - `user_ids: Vec<String>` (allowed Telegram chat IDs)
- **`http` (`HttpConfig`, `#[serde(default)]`)**:
  - `enabled: bool` (default `true`)
  - `host: String` (default `"0.0.0.0"`)
  - `port: u16` (default `8080`)
  - `auth: AuthConfig` (`#[serde(default)]`): `enabled` (`true`), `username` (`"admin"`), `password` (`"admin"`, redacted in `Debug`), `jwt_secret` (redacted in `Debug`), `token_expiration_hours` (`24`)
  - `streaming: StreamingConfig` (`#[serde(default)]`): `grid` / `hd` stream profiles and `live_yolo_interval_ms` (`1500`)
- **`events` (`EventsConfig`, `#[serde(default)]`)**:
  - `snapshots_dir: String` (default `"./data/snapshots"`)
- **`default_config` (mapped to `AppConfig.bot_config` via `#[serde(rename = "default_config")]`)**:
  - `polling_seconds: u64`
  - `between_seconds: u64`
  - `send_errors: bool`
  - `auto_renewal: bool`
  - `recording_clip: u64`
  - `detector`: `enable: bool`, `min_confidence: f32`, `types: Vec<ObjectClass>`
  - `manual_detection` (`#[serde(default)]`): `enable: bool` (`false`), `interval_seconds: u64` (`30`), `types: Vec<ObjectClass>` (`[]`)
  - `events` (`EventRetentionConfig`, `#[serde(default)]`): `max_storage_mb: u64` (`1024`, `0` = unlimited), `max_age_days: u64` (`30`, `0` = unlimited), `cleanup_mode: CleanupMode` (`delete_all` | `delete_snapshot_only`)

> [!IMPORTANT]
> `default_config.detector.types` in `config.yaml` seeds `MemoryRepository::get_detector_types()` (which always appends `unknown` if absent so users can explicitly select or filter it), powering both `/getconfig` available types and `GET /api/v1/config/detector-types` in the Web Dashboard. Ensure `config.yaml` lists the COCO classes you want selectable in the UI (see `config.yaml.example`).

### 2. Precedence & Reset Lifecycle

```mermaid
flowchart LR
    YAML["config.yaml (startup)"] -->|"default_config"| DEF["MemoryRepository.default_config"]
    YAML -->|"initial config"| MEM["MemoryRepository.config"]
    DB["SQLite settings (id = 1)"] -->|"if row exists on load_from_store()"| MEM
    UPD["Telegram / REST updates"] -->|"mutate RAM + update_config()"| DB
    RST["reset_config()"] -->|"delete_config() + copy default_config"| MEM
```

1. On startup, `MemoryRepository::new()` stores `config.bot_config` in both `config` and `default_config`.
2. `load_from_store()` reads `settings WHERE id = 1` from `./repo_store.db`. If present, it overrides `MemoryRepository.config`; otherwise `config.yaml` defaults remain active.
3. Runtime changes via Telegram or REST update `MemoryRepository.config` and write the singleton row `id = 1` in SQLite (`detector_types` and `manual_detection_types` are serialized as comma-separated `kebab-case` strings via `object_classes_to_string()`).
4. `reset_config()` deletes `settings WHERE id = 1` in SQLite (`DbStore::delete_config()`) and restores `MemoryRepository.config` from `default_config`.

### 3. SQLite Persistence & Migrations

- `DbStore::new()` opens `./repo_store.db` in the current working directory with `PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON;`.
- `create_tables()` creates `cameras`, `camera_subscriptions`, `daily_report_subscriptions`, `settings`, `events`, and `event_objects` if absent:
  - Runs idempotent `ALTER TABLE ADD COLUMN` statements (ignoring errors when columns already exist) for `snapshot_method`, `rtsp_uri`, `multi_channel_detection` on `cameras`, and `manual_detection_*`, `events_max_storage_mb`, `events_max_age_days`, `events_cleanup_mode` on `settings`.
  - `event_objects` references `events(id) ON DELETE CASCADE`, with indexes on `events(timestamp DESC)`, `events(camera_id, timestamp DESC)`, `events(event_type, timestamp DESC)`, `event_objects(object_class, event_id)`, and `event_objects(event_id)`.

### 4. Logging (`main.rs::init_logging`)

- Creates `./logs/` if missing and configures `tracing_subscriber::registry()` with:
  - `EnvFilter::try_from_default_env()` defaulting to `"info"` (`RUST_LOG`).
  - Console layer (`pretty`, ANSI colors, file + line numbers).
  - Non-blocking daily rolling file layer (`logs/onvif-events.log.YYYY-MM-DD`, `max_log_files(30)`).
- Startup logs `AppConfig` via `{:?}` safely because `TelegramConfig` and `AuthConfig` redact secrets.

## Verification

- Run `cargo test -p app-core` (11 unit tests covering secret redaction, config backwards compatibility, and event domain models), `cargo test -p repository` (5 SQLite `DbStore` event/migration/WAL tests), and `cargo test -p onvif-events-telegram` (verifies `config.yaml.example` parses into `AppConfig`).
- Confirm `config.yaml`, `repo_store.db`, `data/`, and `logs/` remain untracked in `.gitignore`.
