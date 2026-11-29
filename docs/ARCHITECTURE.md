# System Architecture — `onvif-events-telegram`

This document describes the module boundaries, trait contracts, concurrency model, data flows, and deployment topology of `onvif-events-telegram`.

---

## 1. Workspace Structure (9 Crates)

The repository is organized as a Cargo workspace (`resolver = "3"`):

| Crate | Rust Edition | Responsibility | Key Dependencies |
|-------|--------------|----------------|------------------|
| `app-core` | 2024 | Pure domain models, 6 trait interfaces, `EventBus`, caption/network helpers | `serde`, `chrono`, `tokio` (sync/time), `thiserror`, optional `utoipa` |
| `app-services` | 2024 | Shared application services (`CameraService`, `MediaService`, `ConfigService`, `AuthService`) and single `ApiCameraClient` factory | `app-core`, `api-camera`, `onvif`, `repository`, `jsonwebtoken` |
| `api-camera` | 2024 | Proprietary camera clients (Dahua RPC2, Hikvision/Interlogix/TVT ISAPI, XMeye DVRIP) and FFmpeg utilities | `app-core`, `reqwest`, `diqwest`, `dvrip-rs`, `quick-xml`, `md5` |
| `api-http` | 2024 | Axum REST API (`/api/v1/*`), OpenAPI/Swagger UI, JWT middleware, and embedded Web SPA (`api-http/web/`) | `app-core` (`utoipa`), `app-services`, `axum`, `utoipa-swagger-ui`, `rust-embed` |
| `onvif` | 2021 | ONVIF WS SOAP clients (`onvif-rs`), PullPoint event subscriptions, snapshot/RTSP resolution, WS-Discovery | `app-core`, `onvif-rs` (`package = "onvif"`), `schema`, `reqwest`, `diqwest` |
| `telegram` | 2021 | Telegram bot command/callback dispatcher (`teloxide`) and throttled `TelegramNotifier` | `app-core`, `repository`, `teloxide` |
| `repository` | 2024 | In-memory state (`MemoryRepository`) backed by SQLite persistence (`DbStore`) | `app-core`, `onvif`, `rusqlite` (`bundled`) |
| `ultralytics-detector` | 2024 | Offline YOLO11n object detection using ONNX Runtime (`load-dynamic`) | `app-core`, `ultralytics-inference`, `ort`, `image`, `tempfile` |
| `onvif-events-telegram` | 2021 | Main binary: logging, config loading, DI wiring, 6-branch `tokio::select!`, polling/manual detection loops, `CommandProcessor` | All workspace crates, `serde_yaml`, `tracing-subscriber`, `tracing-appender` |

### Crate Dependency Graph

```mermaid
graph TD
    BIN["onvif-events-telegram (binary)"]
    CORE["app-core (domain + traits)"]
    SVCS["app-services (services layer)"]
    HTTP["api-http (Axum + Swagger + SPA)"]
    CAM["api-camera (Dahua / Hikvision / XMeye)"]
    ONVIF["onvif (onvif-rs SOAP + discovery)"]
    TG["telegram (teloxide bot + notifier)"]
    REPO["repository (MemoryRepository + SQLite)"]
    YOLO["ultralytics-detector (YOLO11n ONNX)"]

    BIN --> CORE
    BIN --> SVCS
    BIN --> HTTP
    BIN --> CAM
    BIN --> ONVIF
    BIN --> TG
    BIN --> REPO
    BIN --> YOLO

    SVCS --> CORE
    SVCS --> CAM
    SVCS --> ONVIF
    SVCS --> REPO

    HTTP -->|"feature: utoipa"| CORE
    HTTP --> SVCS

    CAM --> CORE
    ONVIF --> CORE
    TG --> CORE
    TG --> REPO
    REPO --> CORE
    REPO --> ONVIF
    YOLO --> CORE
```

---

## 2. Dependency Injection & Trait Boundaries

`app-core/src/traits/` decouples business orchestration from concrete I/O implementations using `Arc<dyn Trait>` and `#[async_trait]`:

| Trait | Source (`app-core/src/traits/`) | Methods | Concrete Implementation(s) |
|-------|---------------------------------|---------|----------------------------|
| `CommandProcessor` | `command_processor.rs` | 32 async | `AppCommandProcessor` (`onvif-events-telegram`) |
| `Notifier` | `notifier.rs` | 5 async | `TelegramNotifier` (`telegram`) |
| `OnvifCameraClient` | `onvif_camera_client.rs` | 11 async + 2 sync | `OnvifRsCameraClient` (`onvif`) |
| `ApiCameraClient` | `api_camera_client.rs` | 7 async | `DahuaRpcApiCameraClient`, `HikvisionIsapiApiCameraClient`, `DvrIpXmeyeApiCameraClient` (`api-camera`) |
| `ObjectDetector` | `object_detector.rs` | 1 sync (`&mut self`) | `UltralyticsDetector` (`ultralytics-detector`) |
| `OnvifRsDiscoveryClient` | `discovery_client.rs` | 1 static async | `OnvifDiscoveryClient` (`onvif`) |

---

## 3. Runtime Concurrency & Locking Model

### 3.1 Main Loop (`tokio::select!`)

`onvif-events-telegram/src/main.rs` initializes logging, reads `config.yaml`, opens `./repo_store.db`, hydrates `MemoryRepository`, constructs services and `AppState`, and runs **six concurrent branches**:

```mermaid
flowchart TD
    START["main()"] --> LOG["init_logging()\nstdout + daily rolling logs (max 30)"]
    LOG --> CFG["read_config(config.yaml)"]
    CFG --> INIT["DbStore + MemoryRepository::load_from_store()\nEventBus(100) + UltralyticsDetector\nServices + AppCommandProcessor + TelegramBot"]
    INIT --> SELECT["tokio::select! (6 concurrent branches)"]

    SELECT --> B1["start_bot()\nteloxide dispatcher + EventBus listener"]
    SELECT --> B2["start_http_server()\nAxum REST + Swagger UI + SPA\n(pending() if disabled or bind error)"]
    SELECT --> B3["start_polling()\ncheck_for_detections_in_cameras + manage_daily_report"]
    SELECT --> B4["start_manual_detection_loop()\nsequential YOLO background scan"]
    SELECT --> B5["renew_subscriptions()\nevery 25 min if auto_renewal = true"]
    SELECT --> B6["shutdown_signal()\nCtrl+C / SIGTERM -> close_subscriptions()"]
```

### 3.2 `EventBus` & Synchronization Primitives

- **`EventBus`** (`app-core/src/domain/event_bus.rs`): `tokio::sync::broadcast::channel` with capacity `100`, carrying `EventBusMessage::CameraEvent(CameraEvent)` and `EventBusMessage::Error(ErrorMessage)`.
- **`MemoryRepository`** (`repository/src/memory_repository.rs`): Protects `cameras`, `config`, `default_config`, and `daily_report_subscriptors` with `tokio::sync::Mutex`.
- **`DbStore`** (`repository/src/db_store.rs`): Wraps `rusqlite::Connection` in `std::sync::Mutex` and executes synchronous SQLite queries from `MemoryRepository` methods.
- **`ObjectDetector`**: Shared as `Arc<tokio::sync::Mutex<dyn ObjectDetector>>` because `YOLOModel::predict()` requires `&mut self` and runs sequentially across polling, manual detection, Telegram `/detect`, and REST `POST /detect`.

---

## 4. Core End-to-End Flows

### 4.1 ONVIF Event → YOLO → Telegram Notification

```mermaid
sequenceDiagram
    participant Poll as start_polling()
    participant Checker as detection_checker
    participant Cam as OnvifRsCameraClient
    participant Yolo as UltralyticsDetector
    participant Bus as EventBus(100)
    participant Notif as TelegramNotifier

    Poll->>Checker: check_for_detections_in_cameras()
    par Per subscribed camera (tokio::spawn)
        Checker->>Cam: get_event_message() [PullMessages 1s]
        Cam-->>Checker: Motion / Tamper event
        Checker->>Cam: get_snapshot() [API -> RTSP fallback]
        Cam-->>Checker: JPEG bytes
        opt detector.enable == true
            Checker->>Yolo: lock + detect(bytes, min_confidence, types)
            Yolo-->>Checker: Vec<Object>
        end
        Checker->>Bus: publish(CameraEvent)
        opt detector.enable && multi_channel_detection && within_throttle
            Checker->>Cam: get_snapshots_all_channels() [400ms delay]
            Checker->>Yolo: detect per channel
            Checker->>Bus: publish(CameraEvent, bypass_throttle=true)
        end
    end
    Bus-->>Notif: EventBus listener receives CameraEvent
    Notif->>Notif: Enforce between_seconds per (camera_id, chat_id)
    Notif-->>Notif: send_photo with inline "Get Recording" button
```

### 4.2 REST API & Embedded Web SPA Request Flow

```mermaid
sequenceDiagram
    participant Browser as Web SPA / API Client
    participant AuthMW as auth_middleware
    participant Router as Axum Routes (api-http)
    participant Svc as app-services
    participant Repo as MemoryRepository / Camera

    Browser->>Router: HTTP request (/api/v1/* or static SPA asset)
    alt Static SPA asset or POST /api/v1/auth/login
        Router-->>Browser: Served via WebAssets (rust-embed) or JWT issued
    else Protected /api/v1/* or /swagger-ui
        Router->>AuthMW: Extract token (Bearer -> Cookie -> ?token=)
        alt Auth disabled or valid JWT
            AuthMW->>Router: Forward (+ AuthClaims extension if JWT present)
            Router->>Svc: CameraService / MediaService / ConfigService / AuthService
            Svc->>Repo: Read/mutate state or invoke ONVIF/ApiCameraClient
            Repo-->>Svc: Result / DTO / bytes
            Svc-->>Browser: JSON / image/jpeg / video/mp4
        else Missing or invalid JWT
            AuthMW-->>Browser: 401 Unauthorized (SPA opens login dialog)
        end
    end
```

### 4.3 Recording Search & Download Pipeline

1. Caller (Telegram `/downloadrecording`, inline `recording|...` callback, or REST `GET /api/v1/cameras/{id}/recordings/download`) resolves clip duration (`clip_seconds` or `BotConfig.recording_clip`).
2. `MediaService::get_api_camera_client(camera_id)` returns the cached `Arc<dyn ApiCameraClient>` from `CameraData` or inspects `DeviceInfo.manufacturer` once (`"Dahua"`, `"H264"`, `"Interlogix" | "TVT" | "Hikvision"`), caching it via `MemoryRepository::set_api_camera_client()`.
3. Vendor client queries recordings covering `[time - clip, min(time + clip, now)]` clamped to `MAX_DOWNLOAD_SECONDS = 600`.
4. Vendor client downloads raw footage (`.dav`, ISAPI stream, or `.h265x` segments) and calls `api_camera::ffmpeg_trim_and_convert()` (fast `-c:v copy +faststart`, falling back to `libx264` on failure).
5. For Telegram delivery, `AppCommandProcessor` runs `api_camera::split_video_if_needed()` (`ffprobe` + `ffmpeg -f segment`) whenever file size exceeds `49 MB`, uploads parts with a `300s` HTTP client timeout, and deletes temporary files afterward.

---

## 5. Persistence Schema (`./repo_store.db`)

`DbStore` initializes four SQLite tables and performs idempotent `ALTER TABLE ADD COLUMN` migrations on startup:

| Table | Purpose | Notable Columns |
|-------|---------|-----------------|
| `cameras` | Registered ONVIF cameras | `id` (PK), `name`, `uri`, `address` (UNIQUE), `username`, `password`, `snapshot_uri`, `snapshot_method` (`api`), `rtsp_uri`, `multi_channel_detection` |
| `camera_subscriptions` | Telegram chat subscriptions per camera | `id` (PK), `camera_id` (FK → `cameras.id`), `chat_id` |
| `daily_report_subscriptions` | Telegram chats receiving daily summaries | `id` (PK), `chat_id` |
| `settings` | Singleton runtime config overrides (`CHECK (id = 1)`) | `polling_seconds`, `between_seconds`, `send_errors`, `auto_renewal`, `recording_clip`, `detector_*`, `manual_detection_*`, `updated_by_chat_id` |

---

## 6. Build & Deployment Architecture

- **Windows Build**: `.cargo/config.toml` sets an 8 MB thread stack (`/STACK:8000000` for MSVC, `--stack,8000000` for GNU).
- **ONNX Runtime Dynamic Loading**: `onvif-events-telegram/build.rs` copies the platform library (`onnxruntime.dll`, `libonnxruntime.so`, or `libonnxruntime.dylib` v1.28.0) from `ultralytics-runtime/` into the Cargo target profile directory.
- **Docker**: Multi-stage `Dockerfile` using `rust:1.89-slim-bookworm` + `cargo-chef` for cached dependency compilation, copying only the release binary, `libonnxruntime.so`, `models/`, `config.yaml.example`, and `ffmpeg` into `debian:bookworm-slim` (`TZ=Europe/Madrid`, `EXPOSE 3702/udp`).
- **Docker Compose**: Uses `network_mode: host` on Linux so UDP multicast WS-Discovery (`239.255.255.250:3702`) reaches LAN cameras directly, mounting `config.yaml` (`:ro`), `data/repo_store.db`, and `data/logs`.
