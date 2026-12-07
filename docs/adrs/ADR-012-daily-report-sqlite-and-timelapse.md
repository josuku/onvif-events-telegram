# ADR-012: SQLite-Backed Daily Report and Concatenated Daily Timelapse

- **Status**: Accepted (Pending Impl)
- **Date**: 2026-12-07

## Context

1. **In-memory `Daily Report` limitations**: Currently, `manage_daily_report()` in `onvif-events-telegram/src/daily_report.rs` counts events from `CameraStatus.today_notifications` in RAM. That counter only tracks post-throttle Telegram notifications rather than real detections, double-counts when multiple chats are subscribed, misses throttle-bypassing `ManualDetection` events, loses all daily counts on service restart, and misses delivery completely if the service is offline across local midnight (`00:00`).
2. **Daily visual summary (`Daily Timelapse`)**: Operators want an optional daily video report built from dedicated periodic snapshots captured every 15–60 minutes across 24 hours, assembled into a single concatenated daily MP4 (with ~10 seconds per camera as a starting default), optionally delivered alongside the Telegram `Daily Report`, and accessible in the Web Dashboard.
3. **Architectural & hardware constraints**:
   - Heterogeneous camera resolutions and aspect ratios require normalization before concatenation.
   - `app-core` must remain pure ([CONSTITUTION.md](../CONSTITUTION.md) Invariant #1), shared business logic must live in `app-services` ([CONSTITUTION.md](../CONSTITUTION.md) Invariant #2), and the embedded Web SPA must remain zero-build-step Vanilla JS ES Modules ([CONSTITUTION.md](../CONSTITUTION.md) Invariant #6).
   - Configuration additions must use `#[serde(default)]` for backwards compatibility ([CONSTITUTION.md](../CONSTITUTION.md) Invariant #8).

## Decision

1. **SQLite-Backed `Daily Report` & Restart Resilience**:
   - Aggregate per-camera event counts for the previous local calendar day (`[start_of_day_local -> UTC, end_of_day_local -> UTC)`) directly from SQLite `events` and `event_objects` ([ADR-010](./ADR-010-event-history-persistence-and-retention.md)).
   - Remove `today_notifications` from `CameraStatus` and `clear_today_notifications()` from `MemoryRepository`.
   - Format the report with total persisted events per camera plus a compact breakdown when `> 0` (event types `motion`/`tamper`/`manual` and top detected YOLO object classes), preserving camera connection status and last sync time.
   - Persist daily report / timelapse execution state in SQLite keyed by local calendar date (`YYYY-MM-DD`) so local midnight triggers never duplicate and a service restarting after midnight automatically catches up yesterday's report once (while a fresh install initializes state so it waits for the next midnight).

2. **Dedicated Scheduled `Timelapse Capture` Loop**:
   - Run a dedicated background capture loop in `main.rs` (`tokio::select!`) active when `BotConfig.timelapse.enable == true`.
   - Capture still frames exclusively for the time-lapse (never reusing ONVIF `Motion`/`Tamper` or `ManualDetection` event snapshots) via `MediaService::get_snapshot()`, preserving `SnapshotMethod::Api -> Rtsp` fallback ([CONSTITUTION.md](../CONSTITUTION.md) Invariant #5).
   - Capture 24 hours/day at configurable `interval_minutes` (`5..=180`, default `30`, highlighting `15`/`30`/`60` presets), aligned to local clock boundaries (`:00`, `:15`, `:30`, `:45`, ...) so restarts do not drift capture slots.
   - Add a per-camera `timelapse_enabled` boolean column on SQLite `cameras` table (defaulting to `true` for both existing and newly registered cameras).
   - Persist raw frames on disk under `<timelapse.dir>/snapshots/YYYY-MM-DD/<camera_id>/<HHMMSS>.jpg` so captured frames survive restarts.

3. **Concatenated Single-Video `Daily Timelapse` Pipeline (`FFmpeg`)**:
   - Generate one single daily MP4 (`<timelapse.dir>/videos/YYYY-MM-DD.mp4`) by encoding each `timelapse_enabled` camera's daily frames (ordered by `CameraId`) and concatenating them sequentially.
   - Normalize every camera segment to a common `1280x720` canvas (`scale` + black `pad` preserving aspect ratio, `libx264 -preset veryfast -crf 23`, `yuv420p`, `+faststart`, `-an`) so heterogeneous camera resolutions play reliably in Telegram and HTML5 `<video>`.
   - Configure target duration **per camera** (`target_duration_per_camera_seconds`, default `10`, range `3..=60`), automatically computing per-frame hold duration clamped to `[0.05s, 2.0s]` so sparse capture days do not freeze on a single frame or run too fast.
   - Burn a discrete `drawtext` corner overlay (`Cam <id> - <name> | YYYY-MM-DD HH:MM`), adding `fonts-dejavu-core` to `Dockerfile`, with graceful fallback to unannotated frames if `drawtext`/font rendering is unavailable ([CONSTITUTION.md](../CONSTITUTION.md) Invariant #5).
   - Gracefully skip any enabled camera with `0` captured timelapse snapshots for that day (e.g., offline all day or added/enabled right before midnight); if no cameras captured any snapshots, send only the text daily report.
   - Reuse `api_camera::split_video_if_needed()` (`49 MB` ceiling) before uploading to Telegram.

4. **Configuration, Storage Lifecycle & Retention**:
   - Static base directory in `config.yaml`: `timelapse.dir` (`#[serde(default)]`, default `"./data/timelapse"`).
   - Runtime-configurable `BotConfig.timelapse` (`#[serde(default)]`, persisted in SQLite `settings`): `enable` (default `false`), `send_in_daily_report` (default `true`), `interval_minutes` (default `30`), `target_duration_per_camera_seconds` (default `10`), `retention_days` (default `7`; `0` = delete MP4 immediately after Telegram delivery).
   - Delete a completed past day's raw snapshot directory once its final MP4 has been generated. On-demand generation for the current in-progress day preserves today's raw snapshots. Periodically enforce `retention_days` on stored daily MP4s.

5. **Full Vertical Exposure (Telegram, REST API & Embedded Web SPA)**:
   - Centralize orchestration in `app-services` (e.g., `TimelapseService` / `DailyReportService`, [CONSTITUTION.md](../CONSTITUTION.md) Invariant #2).
   - **Telegram**: Support video captions in `Notifier`, optionally send the daily timelapse alongside the text report to `daily_report_subscriptions` chats when `enable && send_in_daily_report`, and add `/timelapse` commands (status, enable, send toggle, interval, duration, retention, per-camera toggle, on-demand `generate [YYYY-MM-DD]`).
   - **REST API & Web SPA (`api-http`)**: Add `PATCH /api/v1/cameras/{id}/timelapse`, `PATCH /api/v1/config/timelapse`, and `/api/v1/timelapses*` (list, today's capture status, on-demand generate, HTTP `206 Partial Content` stream/download, delete). Add a 6th `Timelapses` tab, Settings panel controls, and per-camera toggle in `api-http/web/` using zero-build-step Vanilla JS ES Modules ([CONSTITUTION.md](../CONSTITUTION.md) Invariant #6).

## Alternatives Considered

- **One Telegram video per camera**: Rejected to avoid flooding Telegram chats with multiple consecutive videos every midnight.
- **Multi-camera grid/mosaic single video**: Rejected because per-camera tiles shrink rapidly as cameras are added and mixed aspect ratios create awkward layouts.
- **Reusing ONVIF/YOLO event snapshots**: Rejected because motion events are irregular and leave quiet hours unrepresented, breaking true periodic time-lapse continuity.
- **Keeping in-memory `today_notifications`**: Rejected because process restarts wipe counters and notification throttling hides real detection volume.
- **Immediate MP4 deletion only**: Rejected as the default because retaining recent MP4s enables playback and download from the Web Dashboard; users wanting ephemeral storage can still set `retention_days = 0`.

## Consequences

- **Positive**: Accurate, restart-resilient daily event statistics; clean single-video daily time-lapse across heterogeneous cameras; local clock alignment keeps capture slots predictable; bounded disk usage via automatic raw snapshot cleanup and MP4 retention; parity across Telegram, REST API, and Web SPA.
- **Negative / Trade-offs**: Periodic snapshot captures and `libx264` daily encoding add bounded network, CPU, and temporary disk I/O; concatenating multiple cameras scales total video length linearly with the number of enabled cameras (triggering `split_video_if_needed()` if a large fleet exceeds `49 MB`).

## Code References

- `app-core/src/domain/config.rs`
- `app-core/src/domain/camera.rs`
- `repository/src/db_store.rs`
- `api-camera/src/lib.rs`
- `app-services/src/`
- `telegram/src/`
- `api-http/src/`
- `api-http/web/`
- `onvif-events-telegram/src/daily_report.rs`
- `onvif-events-telegram/src/main.rs`
- `Dockerfile`
