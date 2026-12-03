# ADR-010: Event History Persistence, Snapshot Storage, and Retention

- **Status**: Accepted (Pending Impl)
- **Date**: 2026-12-03

## Context
Previously, `CameraEvent` messages published to `EventBus` were consumed exclusively by `TelegramBot::event_listener` for throttled Telegram notifications and then discarded. There was no historical record of detections, detected YOLO objects, or snapshots available for later review or filtering in the Web Dashboard.

## Decision
1. **Independent `EventBus` Consumer**: Introduce an `EventPersister` consumer subscribed to `EventBus` in parallel with `TelegramBot::event_listener`. It persists all `EventBusMessage::CameraEvent` items (`Motion`, `Tamper`, `ManualDetection`) that pass upstream ONVIF/YOLO filtering, ignoring `EventBusMessage::Error`. Notification delivery status is not tracked in Phase 1 to keep the persister decoupled from `TelegramNotifier`.
2. **SQLite Persistence (`DbStore`) + Disk Snapshots**:
   - Continue using SQLite (`DbStore` in `repository`) with `PRAGMA journal_mode=WAL` and targeted indexes (`timestamp`, `camera_id`, `event_type`, and normalized/indexed object classes) behind a clean repository/service boundary (`EventService` in `app-services`) so future DB migration remains straightforward.
   - Store the concrete event `camera_name` (preserving multi-channel suffixes such as `"Camera [CH2]"` alongside `camera_id`), `event_type`, UTC `timestamp`, `snapshot_path`, `snapshot_size_bytes`, and full detected `Object` details (`class`, `confidence`, `BoundingBox`).
   - Store JPEG snapshots on disk under a configurable `events.snapshots_dir` path in `config.yaml` rather than as SQLite BLOBs.
3. **Configurable Retention & Cleanup**:
   - Support retention limits by `max_storage_mb` and/or `max_age_days` (FIFO purge of oldest events when exceeded), and a configurable `cleanup_mode` (`delete_all` by default, or `delete_snapshot_only` which removes the JPEG file while keeping the database record).
   - `snapshots_dir` lives in `config.yaml` (`events` section), while retention settings (`max_storage_mb`, `max_age_days`, `cleanup_mode`) have defaults in `config.yaml` (`default_config`) and are editable at runtime from the Web UI (`BotConfig` / `ConfigService`), without adding Telegram bot commands.
4. **Web UI & REST API (`api-http`)**:
   - Expose paginated event querying/filtering (UTC date range converted from browser local time, `camera_id`, `event_type`, `object_class`), snapshot serving, storage usage stats, and manual event deletion.
   - Add an `Events` tab in `api-http/web/` with manual refresh, storage monitor, modal detail view (with objects/confidence), and a contextual link to `Recordings` when the event timestamp falls within the camera's available SD recording summary window.

## Alternatives Considered
- **Persist only Telegram-notified events**: Rejected because `between_seconds` throttling hides real detections during cooldown periods and couples persistence to per-`chat_id` notification state.
- **PostgreSQL / MySQL**: Rejected for Phase 1 because `onvif-events-telegram` is a single-node binary with embedded SQLite (`ADR-002`); SQLite in `WAL` mode with retention handles expected throughput without external services.
- **Store snapshots as SQLite BLOBs**: Rejected to avoid bloating `repo_store.db`, slowing backups/queries, and complicating disk quota enforcement.

## Consequences
- **Positive**: Decoupled event history, full YOLO object inspection, bounded disk usage, and zero new external infrastructure dependencies.
- **Negative / Trade-offs**: Cloning `snapshot: Vec<u8>` across two `EventBus` subscribers adds a small memory copy per event (mitigated by optionally switching `CameraEvent.snapshot` to `Arc<Vec<u8>>`). Disk cleanup must keep SQLite and filesystem state consistent.

## Code References
- `app-core/src/domain/event_bus.rs`
- `app-core/src/domain/camera.rs`
- `repository/src/db_store.rs`
- `app-services/src/`
- `api-http/src/`
- `api-http/web/`
