# Domain Glossary — `onvif-events-telegram`

Canonical Ubiquitous Language across code, documentation, Telegram bot, REST API, and Web Dashboard.

---

## Core & Camera Identity

| Term | Code Symbol | Definition |
|------|-------------|------------|
| **Camera ID** | `CameraId` (`i64`) | Unique auto-incremented SQLite primary key identifying a registered camera. |
| **Camera Data** | `CameraData` | In-memory aggregate holding identity, URIs, `SnapshotMethod`, `DeviceInfo`, `OnvifCameraClient`, optional cached `ApiCameraClient`, subscribers, and `CameraStatus`. |
| **Connection Data** | `CameraConnectionData` | Base ONVIF endpoint URI plus camera username and password. |
| **Device Info** | `DeviceInfo` | Hardware metadata queried via ONVIF `GetDeviceInformation` (`manufacturer`, `model`, `firmware_version`, `serial_number`); determines which `ApiCameraClient` adapter is selected. |
| **Discovery Device** | `DiscoveryDevice` | Candidate camera returned by WS-Discovery (`address` UUID, optional `name`, `urls`). |
| **Snapshot Method** | `SnapshotMethod` (`Api` \| `Rtsp`) | Primary strategy for capturing still frames: ONVIF `GetSnapshotUri` HTTP download (with automatic RTSP fallback) vs. direct RTSP frame grab via `ffmpeg`. |

---

## ONVIF & Event Pipeline

| Term | Code Symbol | Definition |
|------|-------------|------------|
| **PullPoint Subscription** | `CreatePullPointSubscription` | Stateful ONVIF event channel (`PT30M` initial termination time) created per subscribed camera. |
| **PullMessages** | `PullMessages` | Long-poll SOAP request (`1s` timeout, max `256` messages) used by `detection_checker` to fetch `Motion` and `Tamper` events. |
| **Event Bus** | `EventBus` / `EventBusMessage` | `tokio::sync::broadcast` channel (capacity `100`) decoupling event producers (`detection_checker`, `manual_detection_checker`) from `TelegramNotifier`. |
| **Camera Event Type** | `CameraEventType` | Event classification: `Motion` (`CellMotionDetector/Motion`), `Tamper` (`TamperDetector/Tamper`), or `ManualDetection` (periodic YOLO background scan). |
| **Subscription Backoff** | `MAX_EVENT_SUBSCRIPTION_RECOVERY_ATTEMPTS` | Recovery policy on `PullMessages` errors: `3` immediate reconnect attempts, then backing off to 1 attempt every `30` polling cycles. |
| **Auto-Renewal** | `auto_renewal` / `renew_subscriptions` | Periodic ONVIF `Renew` (`PT30M`) sent every `25` minutes when `BotConfig.auto_renewal` is `true`. |
| **Multi-Channel Detection** | `multi_channel_detection` | Per-camera flag (requires `SnapshotMethod::Rtsp`) that scans all ONVIF RTSP profiles sequentially (`400ms` delay) after an event passes throttle. |
| **Fixed-Offset Clock Correction** | `correct_fixed_offset_bug()` | Whole-hour timestamp adjustment (±`5` min tolerance) compensating for cameras whose ONVIF event `current_time` uses local time instead of UTC. |

---

## Object Detection (YOLO)

| Term | Code Symbol | Definition |
|------|-------------|------------|
| **Object Detector** | `ObjectDetector` / `UltralyticsDetector` | Synchronous `&mut self` inference contract running `models/yolo11n.onnx` via `ultralytics-inference` and ONNX Runtime 1.28.0. |
| **Object & Object Class** | `Object` / `ObjectClass` | Filtered detection (`class`, `confidence`, `BoundingBox` in pixel coordinates) matching one of 80 COCO `kebab-case` classes (or `Unknown`). |
| **Manual Background Detection** | `manual_detection` (`manual_detection_checker`) | Optional sequential background loop scanning subscribed cameras with YOLO every `interval_seconds` (min `5s`, `250ms` cooldown between cameras) without waiting for ONVIF events. |
| **Live YOLO Overlay** | `live_yolo_interval_ms` | Modal- and fullscreen-only toggle in [Spec 08](./specs/08-live-streaming.md) running `ObjectDetector::try_lock()` periodically over the latest buffered live stream frame. |

---

## Recordings & Vendor APIs

| Term | Code Symbol | Definition |
|------|-------------|------------|
| **API Camera Client** | `ApiCameraClient` | Trait abstracting proprietary vendor capabilities (recording summary/list/download, optical zoom, reboot), instantiated exclusively by `MediaService::get_api_camera_client()`. |
| **Clip Window** | `get_clip_interval_clamped()` | Search/trim interval `[time - clip, min(time + clip, now)]` capped at `MAX_DOWNLOAD_SECONDS = 600`. |
| **Half-Open Recording Match** | `[begin, end)` | Boundary selection rule (`begin <= target < end`) preventing events at exact clip boundaries from matching the previous file. |
| **Fast Remux / Fallback Transcode** | `ffmpeg_trim_and_convert()` | Two-stage MP4 conversion: stream copy (`-c:v copy +faststart`) first, falling back to `libx264` (`veryfast`, CRF `23`) on error. |
| **Telegram Video Split** | `split_video_if_needed()` | `ffprobe` + `ffmpeg` segmentation triggered when an MP4 exceeds `49 MB` (`MAX_FILE_SIZE_BYTES`) to stay within Telegram's 50 MB bot upload limit. |
| **`fake_utc`** | `local_time_labeled_as_utc` | Flag enabled for Hikvision/TVT `"TVF-1103"` cameras that format local recording timestamps with a misleading `Z` UTC suffix. |
| **`Dirs` Fallback** | `DEFAULT_DAHUA_SD_DIR` | Dahua RPC2 workaround retrying `mediaFileFind` without `Dirs: ["/mnt/sd"]` when cameras lack a mounted SD card. |
| **XMeye `clamp_end - 1s`** | `dvrip_xmeye_client.rs` | Workaround subtracting `1s` when a download range ends at `seg_end`, preventing DVRIP cameras from entering continuous live-streaming mode. |

---

## Recording Playback & Clipping

| Term | Code Symbol | Definition |
|------|-------------|------------|
| **Recording Segment** | `RecordingSegment` | Normalized camera recording interval with canonical UTC `[begin, end)` timestamps, duration in seconds, size in MB, and vendor file/URI identifier returned by range queries. |
| **Day Timeline** | `RecordingTimeline` | Interactive 24-hour local-day view (`[viewStart, viewEnd]`, structured for future zoom) rendering painted `RecordingSegment` intervals, a seekable playhead, and optional clip handles. |
| **Playback Window** | `PlaybackWindow` / `window_seconds` | Bounded browser-compatible H.264/AAC MP4 slice (default `120s`) generated on demand from a `RecordingSegment`, served with HTTP `206 Partial Content` and lookahead prefetching. |
| **Playback Cache** | `PlaybackCache` / `http.recording_playback` | Bounded temporary disk cache (`data/playback_cache/`, LRU `cache_max_mb` + `cache_ttl_minutes`) with single-flight deduplication storing reusable raw camera downloads and H.264 MP4 playback windows. |
| **Clip Selection** | `ClipRange` | User-selected `[start, end]` download interval constrained within a single `RecordingSegment` and `MAX_DOWNLOAD_SECONDS` (`600s`), adjustable via draggable timeline handles and `HH:MM:SS` inputs. |
| **ISAPI Broad Search Fallback** | `HikvisionIsapiApiCameraClient` | Recording search strategy that omits the strict `//metadata.psia.org/VideoMotion` filter to return continuous and motion recordings alike, falling back automatically to `VideoMotion` on firmwares that require it. |

---

## Live Streaming

| Term | Code Symbol | Definition |
|------|-------------|------------|
| **Stream Manager** | `StreamManager` | Service in `app-services` owning active `ffmpeg` RTSP→MJPEG processes, reference-counted subscribers, and `latest_frame` buffers. |
| **Stream Quality** | `StreamQuality` (`Grid` \| `Hd`) | Quality profile: `grid` (`640px`, `5` fps) for multi-camera cards vs. `hd` (`1280px`, `10` fps) for the expanded modal. |
| **Stream Key** | `(CameraId, StreamQuality)` | Identity of a single shared `ffmpeg` producer; multiple tabs/clients share one process via broadcast fan-out. |
| **Multiplexed Binary WebSocket** | `/api/v1/stream/ws` | Single WebSocket connection multiplexing binary JPEG frames (`[u64 BE camera_id | u8 quality | jpeg]`) and JSON control/YOLO messages to bypass the HTTP/1.1 6-connection browser limit. |
| **Visibility Grace Period** | `10s` hidden timer | Client-side delay after `document.visibilityState === 'hidden'` before auto-pausing live streams, avoiding teardown on quick alt-tabs. |
| **Modal Focus Rule** | `ModalContinuityCoordinator` | Grid ↔ Modal ↔ Fullscreen continuity policy: expanding a `live`/`connecting` card reuses its active `grid` stream seamlessly (zero reconnects) while pausing only *other* background `grid` streams; an optional `HD` toggle switches `grid ↔ hd` without RTSP overlap; closing restores other paused `grid` streams and keeps the modal camera live in `grid` unless explicitly stopped. |
| **Fullscreen Video Viewer** | `FullscreenViewerController` | Hybrid fullscreen viewer launched from `#media-dialog` or a card's quick-fullscreen button, using native Fullscreen API + `screen.orientation.lock('landscape')` or a 90°-rotated portrait CSS fallback (iOS Safari) with auto-hiding HUD controls and aligned `Live YOLO Overlay` `<canvas>`. |

---

## Notifications, Auth & Persistence

| Term | Code Symbol | Definition |
|------|-------------|------------|
| **Notification Throttle** | `between_seconds` | Per-`(camera_id, chat_id)` cooldown enforced by `TelegramNotifier` to prevent alert floods during sustained motion. |
| **Daily Report** | `manage_daily_report()` | Restart-resilient summary message sent to subscribed Telegram chats after local calendar date rollover, aggregating persisted `events` and `event_objects` from SQLite for the previous local day (with optional `Daily Timelapse` video attachment). |
| **Memory Repository** | `MemoryRepository` | `tokio::sync::Mutex`-guarded in-memory cache of cameras, clients, subscriptions, and active `BotConfig`. |
| **DB Store** | `DbStore` | Synchronous SQLite persistence wrapper (`./repo_store.db`, `std::sync::Mutex<Connection>`) backing `MemoryRepository` and event history. |
| **Config Precedence** | `default_config` vs `settings` | `config.yaml` provides immutable `default_config`; SQLite `settings (id = 1)` overrides active `BotConfig` across restarts until `/resetconfig`. |
| **Stored Event** | `StoredEvent` | Persisted `CameraEvent` record in SQLite (`id`, `camera_id`, `camera_name`, `event_type`, UTC `timestamp`, `snapshot_path`, `snapshot_size_bytes`, and detected `Object` list). |
| **Event Persister** | `EventPersister` | Independent `EventBus` subscriber that writes incoming `CameraEvent` records to SQLite and JPEG snapshots to `events.snapshots_dir`. |
| **Event Retention Policy** | `max_storage_mb` / `max_age_days` | FIFO cleanup rules enforced periodically to bound snapshot disk usage and database growth. |
| **Cleanup Mode** | `CleanupMode` (`DeleteAll` \| `DeleteSnapshotOnly`) | Retention action on expired events: remove both DB row and JPEG file (`DeleteAll`, default) or delete only the JPEG file (`DeleteSnapshotOnly`). |

---

## Daily Timelapse

| Term | Code Symbol | Definition |
|------|-------------|------------|
| **Daily Timelapse** | `TimelapseService` / `DailyTimelapse` | Single daily `1280x720` H.264 MP4 formed by sequentially concatenating per-camera time-lapse segments (ordered by `CameraId`) with discrete `drawtext` camera/timestamp overlays. |
| **Timelapse Capture** | `timelapse_enabled` / `interval_minutes` | Dedicated 24-hour periodic still capture (local clock-aligned, `5..=180` min, default `30`, completely independent of ONVIF/YOLO event snapshots) persisted on disk under `<timelapse.dir>/snapshots/YYYY-MM-DD/<camera_id>/`. |
| **Timelapse Target Duration** | `target_duration_per_camera_seconds` | Configurable playback duration per camera segment (default `10s`, range `3..=60`) used to compute per-frame hold time clamped to `[0.05s, 2.0s]`. |
| **Timelapse Retention** | `retention_days` / `timelapse.dir` | Storage lifecycle rule that deletes a completed day's raw snapshots after its MP4 is built and retains generated MP4 videos for `retention_days` (default `7`; `0` deletes immediately after Telegram delivery). |
