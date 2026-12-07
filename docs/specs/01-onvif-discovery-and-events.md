# Spec 01 — ONVIF Discovery, Subscriptions & Event Polling

## Purpose

Discover ONVIF cameras on the local network, maintain resilient `PullPoint` event subscriptions, normalize camera timestamps, capture snapshots (API with RTSP fallback), and publish motion/tamper events onto `EventBus`.

## Actors & Interfaces

- **Traits**: `OnvifRsDiscoveryClient` (`app-core/src/traits/discovery_client.rs`), `OnvifCameraClient` (`app-core/src/traits/onvif_camera_client.rs`)
- **Implementations**: `OnvifDiscoveryClient` (`onvif/src/onvif_rs_discovery_client.rs`), `OnvifRsCameraClient` (`onvif/src/onvif_rs_camera_client.rs`), `OnvifRsServiceClients` (`onvif/src/onvif_rs_service_clients.rs`)
- **Orchestrators**: `detection_checker.rs`, `subscription_manager.rs`, `MemoryRepository::update_repository_cameras()`

## Behavior & Business Rules

### 1. WS-Discovery & IP Change Tracking

1. `get_primary_ipv4_address()` (`app-core/src/helpers/network.rs`) skips virtual interfaces (`veth*`, `tun*`, `docker*`, `vEthernet*`, `*tailscale*`) and selects the first physical IPv4 interface.
2. `OnvifDiscoveryClient::camera_discovery()` attempts WS-Discovery multicast (`3702/UDP`). If zero devices respond, it falls back to unicast discovery across the interface subnet — **except** when `netmask == 255.255.255.255` (`/32`, common on Docker Desktop for Windows), where unicast is skipped to prevent a division-by-zero panic in `onvif-rs`.
3. `MemoryRepository::update_repository_cameras()` matches discovered devices against existing cameras by `address` (WS-Discovery UUID) or base URI:
   - **New camera**: connects with empty credentials first; if `get_snapshot_uri()` returns a URL containing `?user=...&password=...`, extracts those credentials and rebuilds the client; stores `device_info` and `rtsp_uri`.
   - **Existing camera with changed IP/URI**: updates the ONVIF client URI, invalidates `api_camera_client` / `device_info`, and rewrites the host in `snapshot_uri`.

### 2. ONVIF Service Initialization & Clock Skew

- `OnvifRsServiceClients::new()` connects to `/onvif/device_service` using `AuthType::Any` and queries `GetSystemDateAndTime`.
- If the camera's UTC clock differs from the host clock by more than `60` seconds, `set_fix_time_gap(Some(diff))` is applied to `devicemgmt` and all discovered service clients (`event`, `deviceio`, `media`, `media2`, `imaging`, `ptz`, `analytics`).
- Service `x_addr` values outside the camera's `base_uri` are rejected.

### 3. PullPoint Subscriptions, Polling & Event Parsing

- `create_event_pull_message_client()` calls `CreatePullPointSubscription` with `PULL_SUBSCRIPTION_TIMEOUT = "PT30M"` (falling back to explicit `AuthType::Digest` on `/onvif/event_service` if required, e.g., Dahua).
- It probes the subscription with `PullMessages { message_limit: 0, timeout: 1s }` using `AuthType::UsernameToken`, falling back to `AuthType::Digest` if rejected.
- `get_event_message()` polls `PullMessages { message_limit: 256, timeout: 1s }`.
- Supported event topics in `parse_event_type()`:
  - `tns1:RuleEngine/TamperDetector/Tamper` with truthy `SimpleItem` `IsTamper` (`"true"` / `"1"`, case-insensitive) → `CameraEventType::Tamper` (takes precedence over `Motion` when both arrive in the same `PullMessagesResponse` batch so `Motion` cannot shadow `Tamper`)
  - `tns1:RuleEngine/CellMotionDetector/Motion` with truthy `SimpleItem` `IsMotion` (`"true"` / `"1"`, case-insensitive) → `CameraEventType::Motion`
- Event timestamps pass through `correct_fixed_offset_bug()`: if the difference from host UTC is an integer number of hours (±`5` minutes tolerance), the timestamp is shifted by that whole-hour offset to fix cameras reporting local time as UTC.

### 4. Backoff, Error Alerts & Subscription Renewal

- `check_for_detections_in_cameras()` spawns one parallel `tokio::spawn` task per camera with at least one subscriber.
- On `PullMessages` error:
  - Increments `event_subscription_failures`.
  - Attempts immediate `unsubscribe()` + client recreation for the first `3` consecutive failures (`MAX_EVENT_SUBSCRIPTION_RECOVERY_ATTEMPTS = 3`).
  - After `3` failures, backs off to one reconnect attempt every `30` polling cycles (`EVENT_SUBSCRIPTION_RECOVERY_BACKOFF_CYCLES = 30`).
- If failures persist beyond `5` minutes and `BotConfig.send_errors == true`, publishes `EventBusMessage::Error` once (`last_error_notified = true`). When polling succeeds again, publishes a recovery message (`recovered: true`).
- `renew_subscriptions()` runs every `25` minutes (`RENEW_INTERVAL_SECS = 1500` < `PT30M`); when `BotConfig.auto_renewal == true`, it calls `renew_subscription("PT30M")` on subscribed cameras.
- On `Ctrl+C` / `SIGTERM`, `close_subscriptions()` unsubscribes all subscribed cameras before exit.

### 5. Snapshot Capture & Multi-Channel RTSP

- `CameraData::get_snapshot()`:
  - `SnapshotMethod::Api`: downloads HTTP `snapshot_uri` (with `reqwest` 10 s timeout and `diqwest` `DigestAuthSession` when required). On failure, **falls back automatically to `SnapshotMethod::Rtsp`**.
  - `SnapshotMethod::Rtsp`: captures one JPEG frame using `ffmpeg -y -rtsp_transport tcp -i <uri_with_creds> -frames:v 1 -update 1 -q:v 2` with a `15s` timeout. RTSP URIs stored in DB/memory have credentials stripped and injected at capture time.
- During snapshot URI resolution, if an iCSee/XMeye (`manufacturer == "H264"`) URI fails auth, `OnvifRsCameraClient` attempts `create_user_and_fix_snapshot_uri()` up to `MAX_SNAPSHOT_URI_RECOVERY_ATTEMPTS = 3` times (see [ADR-006](../adrs/ADR-006-icsee-xmeye-default-credentials-workaround.md)).
- When `BotConfig.detector.enable && camera.multi_channel_detection && within_throttle`, `detection_checker` captures every RTSP profile from `get_rtsp_channels()` sequentially (`400ms` delay between channels), runs YOLO on each, and publishes non-empty matches with `bypass_notification_throttle: true`.

## Edge Cases & Error Handling

- Missing `ffmpeg` in `PATH` yields an explicit error naming `ffmpeg`.
- Cameras with no media profiles return an error on RTSP URI resolution without crashing the polling loop.
- `unsubscribe()` failures during shutdown or client replacement are logged as warnings and ignored.

## Verification

- Discover cameras via Telegram `/getcameras` and inspect status indicators (`🟢` reachable + no error, `🟠` reachable + sync error, `🔴` unreachable).
- Verify clock-skew and backoff behavior in `logs/onvif-events.log.*` with `RUST_LOG=debug`.
