# Project Memory — Onvif Events Telegram

> Living technical reference for `onvif-events-telegram`. Keep it concise; place invariant rules in [`docs/CONSTITUTION.md`](./docs/CONSTITUTION.md), detailed behavior in [`docs/specs/`](./docs/specs/01-onvif-discovery-and-events.md), and architectural rationale in [`docs/adrs/`](./docs/adrs/README.md).

---

## Project Facts

- **Name**: `onvif-events-telegram`
- **Rust Workspace**: 9 crates (edition 2024 in `app-core`, `app-services`, `api-camera`, `api-http`, `repository`, `ultralytics-detector`; edition 2021 in `onvif`, `telegram`, `onvif-events-telegram`)
- **Windows Stack**: 8 MB configured in `.cargo/config.toml`
- **Async Runtime**: `tokio` (`full`) — 11-branch `tokio::select!` in `main.rs`
- **Telegram**: `teloxide 0.13` (31 `BotCommand` variants, inline callbacks & pagination)
- **REST & Web SPA**: `axum 0.8`, `utoipa 5`, `utoipa-swagger-ui 9`, `jsonwebtoken 9.3` (HS256), `rust-embed 8` (`api-http/web/`, Vanilla JS ES Modules)
- **ONVIF**: `onvif-rs` (aliased from `onvif` rev `1b1e6fd` in `onvif/Cargo.toml`)
- **Object Detection**: YOLO11n via `ultralytics-inference 0.0.33` + `ort 2.0.0-rc.13` (`load-dynamic`) + ONNX Runtime 1.28.0 (`ultralytics-detector`)
- **Persistence**: `MemoryRepository` (`tokio::sync::Mutex`) + SQLite via `rusqlite 0.32.1` (`bundled`, `std::sync::Mutex`) in `./repo_store.db`
- **Media Tools**: `ffmpeg` & `ffprobe` in `PATH` (RTSP snapshots, `.dav`/`.h265x` → `.mp4`, >49 MB splitting, `1280x720` daily timelapse concatenation)
- **Logging**: `tracing` + `tracing-subscriber` (`RUST_LOG`, default `info`) + daily rolling files in `logs/` (max 30)
- **Tests**: 195 Rust unit tests across 8 crates + 61 JS unit tests (`api-http/tests-js/*.test.mjs`) + doc-tests (`cargo test --workspace` passes)
- **Deploy**: Multi-stage `Dockerfile` (`cargo-chef`, `rust:1.89-slim-bookworm` → `debian:bookworm-slim`), `docker-compose.yaml` (`network_mode: host`)

---

## Crate Dependency Graph

```text
onvif-events-telegram (binary)
├── app-core              (domain + 6 traits)
├── app-services          (CameraService, MediaService, ConfigService, AuthService)
│   ├── app-core
│   ├── api-camera
│   ├── onvif
│   └── repository
├── api-http              (Axum REST + Swagger UI + JWT + embedded Web SPA)
│   ├── app-core          (feature: utoipa)
│   └── app-services
├── api-camera            (Dahua RPC2, Hikvision ISAPI, XMeye DVRIP + FFmpeg)
│   └── app-core
├── onvif                 (onvif-rs SOAP + WS-Discovery)
│   └── app-core
├── telegram              (teloxide bot + throttled notifier)
│   ├── app-core
│   └── repository
├── repository            (SQLite DbStore + MemoryRepository)
│   ├── app-core
│   └── onvif
└── ultralytics-detector  (YOLO11n ONNX Runtime)
    └── app-core
```

---

## Quick Reference: Traits, Services & Main Loop

- **Traits (`app-core/src/traits/`)**: `CommandProcessor` (32 async), `Notifier` (5 async), `OnvifCameraClient` (11 async + 2 sync), `ApiCameraClient` (7 async), `ObjectDetector` (1 sync `&mut self`), `OnvifRsDiscoveryClient` (1 static async, impl `OnvifDiscoveryClient`).
- **Services (`app-services`)**:
  - `CameraService`: camera CRUD, credentials, snapshot/multi-channel settings, `fix_snapshot_uri`, `get_camera_dto`.
  - `MediaService`: single `get_api_camera_client()` factory (cached in `MemoryRepository`), snapshots, YOLO detection, recording summary/list/download, `set_optical_zoom`, `reboot_camera`.
  - `ConfigService`: get/reset/update `BotConfig` fields (including `events` retention policy).
  - `AuthService`: HS256 JWT login and verification.
  - `StreamManager`: shared RTSP FFmpeg fan-out (`grid`/`hd`) and throttled Live YOLO detections.
  - `EventService` & `EventPersister`: `EventBus` listener persisting events to SQLite + disk JPEGs (`snapshots_dir`), paginated/filtered queries, manual delete/purge, and FIFO retention enforcement.
  - `DailyReportService` & `TimelapseService`: SQLite-backed daily event/object summary (`daily_reports` ledger with restart catch-up), 24h clock-aligned periodic `Timelapse Capture`, FFmpeg `1280x720` concatenated `Daily Timelapse` encoding (via `TimelapseEncoder` seam), Telegram delivery, and `retention_days` cleanup.
- **REST & SPA (`api-http`)**: 41 `/api/v1/*` endpoints + `/swagger-ui` + `/api-docs/openapi.json` + SPA (`Cameras`, `Events`, `YOLO Detector`, `Recordings`, `Timelapses`, `Settings`).
- **Type Aliases (`app-core/src/lib.rs`)**: `CameraId = i64`, `EventId = i64`, `SubscriptionId = i64`, `ChatId = i64`, `MessageId = i32`.
- **Main Loop (`tokio::select!`)**: `start_bot()`, `start_http_server()`, `start_event_persister()`, `start_event_retention_worker()` (every 300 s), `start_polling()` (`detection_checker`), `start_daily_report_loop()`, `start_manual_detection_loop()`, `start_timelapse_capture_loop()`, `start_timelapse_retention_worker()`, `renew_subscriptions()` (every 25 min), `shutdown_signal()` (`close_subscriptions()`).

---

## Architectural Decisions Summary

Full rationale lives in [`docs/adrs/`](./docs/adrs/README.md):

| ADR | Summary |
|-----|---------|
| [ADR-001](./docs/adrs/ADR-001-trait-based-di-and-pure-core.md) | Trait-based DI (`async_trait`) and zero-infra `app-core` |
| [ADR-002](./docs/adrs/ADR-002-memory-repository-plus-sqlite.md) | `MemoryRepository` RAM cache + `DbStore` SQLite without ORM |
| [ADR-003](./docs/adrs/ADR-003-offline-yolo11n-onnx-runtime.md) | Offline YOLO11n inference via `ort` dynamic loading & sequential background scans |
| [ADR-004](./docs/adrs/ADR-004-shared-services-axum-jwt-and-embedded-spa.md) | Shared `app-services`, Axum REST (`utoipa`), HS256 JWT, and `rust-embed` SPA |
| [ADR-005](./docs/adrs/ADR-005-single-api-camera-client-factory.md) | Single `ApiCameraClient` factory in `MediaService` cached in `MemoryRepository` |
| [ADR-006](./docs/adrs/ADR-006-icsee-xmeye-default-credentials-workaround.md) | Legacy `oet1`/`oet12345` ONVIF credentials restricted to iCSee/XMeye (`H264`) |
| [ADR-007](./docs/adrs/ADR-007-vendor-protocol-workarounds.md) | Dahua `Dirs` fallback, `[begin, end)` boundaries, Hikvision `fake_utc` (`TVF-1103`), XMeye `clamp_end - 1s`, ONVIF clock fix, `/32` discovery guard |
| [ADR-008](./docs/adrs/ADR-008-docker-host-network-and-cargo-chef.md) | `cargo-chef` multi-stage Docker build + `network_mode: host` for UDP multicast |
| [ADR-009](./docs/adrs/ADR-009-live-rtsp-web-streaming.md) | *(Design Finalized — Pending Implementation)* Live RTSP Web streaming via multiplexed binary WebSocket (`/api/v1/stream/ws`), `grid`/`hd` FFmpeg fan-out & modal `Live YOLO` |
| [ADR-010](./docs/adrs/ADR-010-event-history-persistence-and-retention.md) | Event history persistence (`EventPersister`, SQLite `events` + `event_objects`, disk JPEGs), REST/Web `Events` tab, and configurable FIFO retention |
| [ADR-011](./docs/adrs/ADR-011-recording-playback-windowing-and-cache.md) | Hybrid windowed H.264 MP4 recording playback (`206`), bounded `PlaybackCache`, day timeline, and clip export |
| [ADR-012](./docs/adrs/ADR-012-daily-report-sqlite-and-timelapse.md) | SQLite-backed `Daily Report` (`daily_reports` ledger), 24h clock-aligned `Timelapse Capture`, `1280x720` concatenated `Daily Timelapse`, Telegram `/timelapse`, and Web `Timelapses` tab |

**Recent Milestones**:
- **2026-12-07 (SQLite Daily Report & Daily Timelapse)**: Implemented `ADR-012`: migrated `Daily Report` from RAM `today_notifications` to SQLite `events`/`event_objects` with `daily_reports` ledger & non-blocking `start_daily_report_loop`; added 24h clock-aligned `Timelapse Capture`, `1280x720` FFmpeg concatenated MP4 (`drawtext` + fallback + `<49 MB` split), `retention_days` lifecycle, Telegram `/timelapse` commands, REST `/api/v1/timelapses*` (with HTTP `206`), and the Web SPA `Timelapses` tab + camera/settings toggles.
- **2026-12-03 (Event History & Retention)**: Implemented `ADR-010`: SQLite `events`/`event_objects` tables (`WAL` + cascade), `EventService` + `EventPersister` + periodic retention worker, `/api/v1/events*` & `PATCH /api/v1/config/events`, and the Web SPA `Events` tab with filtering, detail modal, SD recording link, storage monitor, and retention settings.
- **2026-11-29 (Pre-Phase 2 Refactor & Fixes)**: Unified `ApiCameraClient` factory in `MediaService` with `MemoryRepository` caching; redacted secrets in `AppConfig` `Debug`; added `#[serde(default)]` to `manual_detection`; fixed `start_http_server` early exit, `manual_detection` throttle, `fix_snapshot_uri` persistence, `/api/v1/auth/me` when auth disabled, `snapshot_base64` on `/detect`, `Local → Utc` & duration on Web downloads, 300 s video timeout on `/downloadrecording`, `onvif-rs` alias fixing doc-tests (`E0464`), and removed unused `telegram -> onvif` dependency.
- **2026-11-29 (Phase 2 Documentation & Skills)**: Added `docs/CONSTITUTION.md`, `docs/ARCHITECTURE.md`, `docs/GLOSSARY.md`, specs `01`–`08`, `ADR-001`–`ADR-009`, operations guide, and 4 workspace skills in `.agents/skills/`.

---

## Camera Protocol Support

| Protocol | Crate | `manufacturer` Values | Supported Capabilities |
|----------|-------|-----------------------|------------------------|
| ONVIF WS | `onvif` | Generic ONVIF | WS-Discovery, `PullMessages` events, HTTP/RTSP snapshots, multi-channel RTSP, subscriptions, device info |
| Dahua RPC2 | `api-camera` | `Dahua` | Recordings (summary/list/download `.dav` → `.mp4`), optical zoom (`adjustFocus`), reboot |
| Hikvision ISAPI | `api-camera` | `Hikvision`, `Interlogix`, `TVT` | Recordings (XML search/download), reboot (optical zoom **not implemented**) |
| XMeye DVRIP | `api-camera` | `H264` | Recordings (`MAX_FILES=5` on `get_recordings`; unlimited on `get_recording_list`; `.h265x` → `.mp4`), reboot (optical zoom **not implemented**) |

---

## Lessons Learned

| Issue | Resolution |
|-------|------------|
| Invalid snapshot URI credentials on iCSee/XMeye (`H264`) | Exploit unauthenticated ONVIF `CreateUsers` (`oet1`/`oet12345`) via `/fixsnapshot` or switch to `SnapshotMethod::Rtsp` |
| Whole-hour clock drift in ONVIF events | `correct_fixed_offset_bug()` snaps whole-hour offsets (±5 min tolerance) |
| Hikvision/TVT `TVF-1103` labels local time with `Z` | Enable `fake_utc = true` when `model.contains("TVF-1103")` |
| XMeye DVRIP streams endlessly if `clamp_end == seg_end` | Subtract 1 s from `clamp_end`; parse `FileLength` as hex KB |
| WS-Discovery unicast panics in Docker Desktop (`/32`) | Skip unicast when `netmask == 255.255.255.255` |
| `PullMessages` intermittent failures | 3 immediate retries → backoff to every 30 polling cycles; error alert after 5 min |
| `cargo test --workspace` failed on `onvif` doc-tests (`E0464`) | Alias external dependency as `onvif-rs = { package = "onvif", ... }` in `onvif/Cargo.toml` |
| `BtbN.FFmpeg.LGPL` omits `libx264` (`--disable-libx264`), breaking HEVC playback/downloads | Recommend `BtbN.FFmpeg.GPL` / `Gyan.FFmpeg` in docs and auto-detect/fallback `libx264` → `h264_mf` → `libopenh264` in `api-camera/src/lib.rs` |

---

## Open Technical & Security Debt

- **Camera passwords in SQLite**: Stored in plaintext inside `repo_store.db`.
- **JWT storage in Web SPA**: Stored in `localStorage` and appended as `?token=` on `<img>` and `<a download>` URLs.
- **Permissive CORS & weak example defaults**: `CorsLayer` allows `Any`; `config.yaml.example` / `AuthConfig::default()` use `admin`/`admin`.
- **Monolithic `AppCommandProcessor` (`~1,321` lines)**: Commands like `/getcameras`, `/subscribe`, `/unsubscribe`, `/dailyreport`, and `/manualdetection` still bypass `app-services` to access `MemoryRepository` directly.
- **In-memory REST video download**: `download_recording` reads the entire `.mp4` into RAM via `tokio::fs::read` before responding.
- **`DbStore` error handling**: Heavy use of `.unwrap()` under `std::sync::Mutex<Connection>`.
- **Telegram ↔ REST/SPA parity**: Optical zoom, reboot, discovery trigger, and subscriptions are not exposed via REST/Web yet.

---

## File Locations Quick Reference

```text
config.yaml                                   → Runtime configuration (gitignored)
config.yaml.example                           → Configuration template
repo_store.db                                 → SQLite database (gitignored)
models/yolo11n.onnx                           → YOLO11n ONNX model
logs/                                         → Daily rolling logs (max 30 files, gitignored)
ultralytics-runtime/                          → ONNX Runtime 1.28.0 libs (windows/linux/macos)
api-http/web/                                 → Embedded Web SPA assets (rust-embed)
.cargo/config.toml                            → Windows 8 MB stack configuration
docs/                                         → Constitution, Architecture, Specs, ADRs, Operations
.agents/skills/                               → Workspace skills for recurring workflows
```
