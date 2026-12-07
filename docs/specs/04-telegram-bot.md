# Spec 04 — Telegram Bot & Notifications

## Purpose

Provide interactive camera management, live snapshots, on-demand/background YOLO detection, recording browsing/downloading, and throttled event alerts over Telegram using `teloxide`.

## Actors & Interfaces

- **Crate**: `telegram` (`TelegramBot` in `telegram_bot.rs`, `TelegramNotifier` in `telegram_notifier.rs`)
- **Contract**: `CommandProcessor` (`app-core/src/traits/command_processor.rs`) implemented by `AppCommandProcessor` (`onvif-events-telegram/src/app_command_processor.rs`), `Notifier` (`app-core/src/traits/notifier.rs`)
- **Report Loop**: `daily_report.rs`

## Behavior & Business Rules

### 1. Access Control

- Every command and callback verifies `msg.chat.id.0` against `telegram.user_ids` from `config.yaml`. Unauthorized chats are rejected and logged as errors; unknown `/commands` from allowed chats receive a hint pointing to `/help`.

### 2. Command Catalog (30 `BotCommand` Variants)

| Category | Command & Arguments | Behavior |
|----------|---------------------|----------|
| **General** | `/help` | Sends MarkdownV2 command summary |
| **Cameras** | `/getcameras [extended]` | Runs WS-Discovery, syncs repository, lists cameras with reachability status (`🟢` / `🟠` / `🔴`) |
| | `/addcamera <uri> [user] [pass]` | Registers camera via ONVIF |
| | `/deletecamera <camera_id>` | Removes camera and its subscriptions |
| | `/setcameraname <camera_id> <name>` | Updates camera display name |
| | `/setcredentials <camera_id> <user> <pass>` | Updates ONVIF/API credentials and invalidates cached `ApiCameraClient` |
| | `/fixsnapshot <camera_id>` | Runs iCSee/XMeye `create_user_and_fix_snapshot_uri` or resolves URI |
| | `/setzoom <camera_id> <1-100>` | Adjusts optical zoom via `MediaService` |
| | `/reboot <camera_id>` | Reboots camera via `MediaService` and verifies offline drop within `30s` |
| **Events** | `/subscribe <camera_id>` | Subscribes chat to camera notifications |
| | `/unsubscribe <camera_id>` | Unsubscribes chat from camera |
| | `/getsnapshot [camera_id]` | Captures and sends snapshot for one or all cameras |
| | `/detect [camera_id]` | Runs on-demand YOLO detection on one or all cameras |
| | `/manualdetection enable [interval] [types...]` | Enables background sequential YOLO scan (optional interval e.g. `30s` / `1m` and class list) |
| | `/manualdetection disable` | Disables background sequential YOLO scan |
| | `/manualdetection [status]` | Displays current background scan status and target classes |
| | `/dailyreport <true\|false>` | Subscribes/unsubscribes chat to daily summary reports |
| **Recordings** | `/getrecordingsummary <camera_id> [days]` | Shows file count, total MB/GB, and date range (default `30` days) |
| | `/getrecordinglist <camera_id> <date> [clip_seconds]` | Lists matching recordings paginated 10 per message with inline download & navigation buttons |
| | `/downloadrecording <camera_id> <date> [clip_seconds]` | Downloads and sends MP4 clip(s) for the requested time |
| **Config** | `/getconfig` | Displays active `BotConfig` (including `manual_detection`) and available YOLO classes |
| | `/resetconfig` | Deletes SQLite `settings` row and restores `default_config` from `config.yaml` |
| | `/configpollingtime <seconds>` | Updates `polling_seconds` |
| | `/configbetweentime <seconds>` | Updates `between_seconds` notification cooldown |
| | `/configsenderrors <true\|false>` | Enables/disables camera sync error notifications |
| | `/configautorenewal <true\|false>` | Enables/disables 25-min ONVIF subscription renewal |
| | `/configrecordingclip <seconds>` | Updates default `recording_clip` duration |
| | `/configdetectorenable <true\|false>` | Enables/disables YOLO filtering on ONVIF events |
| | `/configdetectorminconfidence <0-1>` | Updates YOLO confidence threshold |
| | `/configdetectortypes <a,b,...>` | Updates active YOLO target classes |
| | `/configsnapshot <camera_id> <api\|rtsp>` | Sets primary snapshot method per camera |
| | `/configmultichannel <camera_id> <true\|false>` | Enables/disables extra RTSP channel scanning (requires `rtsp` snapshot method) |

### 3. Flexible Date & Clip Parsing

`parse_recording_params()` and `parse_datetime_query()` accept:
- **RFC3339**: e.g., `2026-11-05T15:30:00Z` or explicit timezone offsets.
- **Naive date/time**: `YYYY-MM-DDTHH:MM:SS`, `YYYY-MM-DD_HH:MM:SS`, `YYYY-MM-DD HH:MM:SS`, `YYYY-MM-DD HH:MM`, `YYYY-MM-DD`.
- **Relative keywords**: `now`, `30m ago`, `2 hours ago`, `last 30m`, `last 2h`.
- **Day keywords (+ optional time)**: `today`, `yesterday`, `last monday`..`sunday` (supports both English and Spanish weekday names like `lunes`, `sábado`).
- Optional trailing clip duration token: `30s`, `2m`, or bare seconds `45`.

### 4. Inline Callbacks, Pagination & Video Upload

- **Notification photo**: Attaches a `"📹 Get Recording"` callback (`recording|<camera_id>|<rfc3339>`).
- **Recording list**: Paginates 10 items per message (`recpage|<camera_id>|<rfc3339>|<clip>|<page>`) with `⏮️ 1`, `◀️ Prev`, `Next ▶️`, `⏭️ <last>` buttons and per-file download buttons (`recording|<camera_id>|<rfc3339>|<file_duration_secs>`). Local camera timestamps (`%Y-%m-%d %H:%M:%S`) are converted from `Local` to `Utc` when building callbacks.
- **Granular markup updates**: Clicking a download button answers the callback immediately, updates only the clicked button to `⏳ Downloading...` (`noop`), spawns the download/FFmpeg/split task, and updates the button to `✅ Downloaded` or `❌ <error>`.
- **Video upload timeout**: `TelegramNotifier::send_video_message()` always uses a dedicated `reqwest` client with a `300s` timeout (`bot_to_send_video`), whether replying to a button (`Some(message_id)`) or responding to `/downloadrecording` (`None`).

### 5. Throttling & Daily Report

- `TelegramNotifier::send_text_with_picture_message()` enforces `between_seconds` per `(camera_id, chat_id)` unless `should_bypass_notification_throttle()` is `true` (always `true` for `CameraEventType::Tamper` events and for multi-channel extra RTSP detections).
- `manage_daily_report()` checks on every polling iteration whether the local calendar date (`chrono::Local`) has rolled over since `last_polling`. If so, it sends per-camera detection counts, connection state, and `time_ago` sync age to subscribed chats, then clears `today_notifications`.

## Verification

- Run `cargo test -p telegram` (executes 11 unit tests covering ISO8601, relative/weekday keyword parsing, and recording parameter extraction).
