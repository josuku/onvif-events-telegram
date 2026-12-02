# Spec 08 — Live RTSP Web Streaming & Live YOLO Overlay

> **Status**: Implemented (see [ADR-009](../adrs/ADR-009-live-rtsp-web-streaming.md))

## Purpose

Allow users to opt into low-latency (~0.5–1 s) live video directly inside the embedded Web Dashboard for one camera, a subset of cameras, or all cameras (`"Live All"`), while preserving snapshot-first defaults, respecting camera RTSP connection limits, and optionally rendering periodic YOLO bounding boxes without impacting ONVIF alarm latency.

## Actors & Interfaces

- **Domain Config**: `HttpConfig.streaming` (`StreamingConfig`, `StreamProfileConfig`) in `app-core/src/domain/config.rs`
- **Service Layer**: `StreamManager` in `app-services/src/stream_manager.rs` (shared via `AppState`)
- **HTTP / WebSocket Routes**: `api-http/src/routes/stream_routes.rs`
  - `GET /api/v1/stream/ws` — Multiplexed binary WebSocket (protected by `auth_middleware`)
  - `GET /api/v1/cameras/{id}/stream?quality=grid|hd` — Optional single-camera MJPEG endpoint for external clients (protected by `auth_middleware`)
- **Web Dashboard**: `api-http/web/js/api.js`, `api-http/web/js/components/cameras.js`, `api-http/web/index.html`, `api-http/web/css/style.css`

## Domain Model & Configuration

### `StreamingConfig` (Optional `http.streaming` in `config.yaml`, `#[serde(default)]`)

```yaml
http:
  enabled: true
  host: 0.0.0.0
  port: 8080
  auth: ...
  streaming:                      # optional; defaults apply when omitted
    grid:
      width: 640                  # scale=<width>:-2
      fps: 5
      jpeg_quality: 5             # ffmpeg -q:v (2..31; lower = higher quality)
    hd:
      width: 1280
      fps: 10
      jpeg_quality: 3
    live_yolo_interval_ms: 1500   # clamped >= 500 ms
```

- `StreamQuality` enum: `Grid` (`0u8` on wire) | `Hd` (`1u8` on wire).
- `StreamKey`: `(CameraId, StreamQuality)`.

## Architecture & Data Flow

```mermaid
sequenceDiagram
    participant UI as Web SPA (#cameras)
    participant WS as /api/v1/stream/ws
    participant SM as StreamManager
    participant FF as ffmpeg (RTSP -> MJPEG pipe)
    participant Yolo as ObjectDetector (try_lock)

    UI->>WS: Connect WebSocket (cookie / ?token=)
    UI->>WS: JSON {"type":"play","camera_id":1,"quality":"grid"}
    WS->>SM: subscribe(1, Grid)
    opt No active producer for (1, Grid)
        SM->>FF: Spawn ffmpeg -rtsp_transport tcp -i <rtsp_with_creds>
    end
    loop Frame fan-out (~5 fps grid / ~10 fps hd)
        FF-->>SM: JPEG frame (0xFFD8..0xFFD9)
        SM-->>WS: Broadcast (camera_id, quality, Bytes)
        WS-->>UI: Binary WS frame [u64 BE | u8 | jpeg]
    end
    opt Modal Live YOLO toggle ON
        UI->>WS: JSON {"type":"set_yolo","camera_id":1,"enabled":true}
        loop Every live_yolo_interval_ms
            SM->>Yolo: try_lock() on latest buffered JPEG
            alt Lock acquired
                Yolo-->>SM: Vec<Object>
                SM-->>WS: JSON {"type":"detections","camera_id":1,"objects":[...]}
                WS-->>UI: Draw boxes on #dialog-detection-canvas
            else Detector busy with ONVIF / /detect
                SM->>SM: Skip cycle (never block security alerts)
            end
        end
    end
```

## Wire Protocol & Endpoints

### 1. Multiplexed WebSocket (`GET /api/v1/stream/ws`)

Protected by `auth_middleware` (accepting `HttpOnly` cookie `token`, `Authorization: Bearer`, or `?token=<jwt>`).

#### Client → Server (Text JSON)

- Play camera:
  `{"type":"play","camera_id":1,"quality":"grid"}` (`"grid"` or `"hd"`, optional `"yolo": false`)
- Stop camera (stops playback for this WebSocket session only; shared `StreamManager` continues running while other viewers remain connected):
  `{"type":"stop","camera_id":1,"quality":"grid"}`
- Stop all cameras (for this WebSocket session only):
  `{"type":"stop_all"}`
- Toggle Live YOLO:
  `{"type":"set_yolo","camera_id":1,"quality":"hd","enabled":true}`

#### Server → Client (Binary Video Frame)

| Byte Offset | Size | Field | Encoding |
|-------------|------|-------|----------|
| `0..8` | 8 bytes | `camera_id` | `i64` / `u64` big-endian |
| `8` | 1 byte | `quality` | `0` (`grid`), `1` (`hd`) |
| `9..` | N bytes | `jpeg_bytes` | Complete JPEG image (`FF D8 ... FF D9`) |

#### Server → Client (Text JSON)

- Stream status:
  `{"type":"status","camera_id":1,"quality":"grid","state":"connecting"|"streaming"|"stopped"|"error","message":"..."}`
- Live YOLO detections:
  `{"type":"detections","camera_id":1,"objects":[{"class":"person","confidence":0.87,"x1":120.0,"y1":45.0,"x2":290.0,"y2":410.0}]}`

### 2. Optional Single-Camera MJPEG Endpoint (`GET /api/v1/cameras/{id}/stream`)

- Query param: `?quality=grid|hd` (defaults to `grid`).
- Responds with `Content-Type: multipart/x-mixed-replace; boundary=frame`, `Cache-Control: no-store`, streaming frames from the same `StreamManager` fan-out channel.

## FFmpeg Producer & Fan-out Lifecycle

1. **RTSP URI Resolution**:
   - Reads `camera.rtsp_uri` from `MemoryRepository`.
   - If `None`, queries `camera.onvif_client.get_rtsp_uri().await` on demand and persists it via `MemoryRepository::update_rtsp_uri_from_camera()`.
   - Injects camera credentials into the RTSP URI in memory immediately before spawning `ffmpeg` (never logged, mirroring `OnvifRsCameraClient::with_credentials()`).
2. **FFmpeg Command**:
   ```text
   ffmpeg -nostdin -loglevel error -rtsp_transport tcp -i <rtsp_uri_with_creds> \
     -an -vf scale=<width>:-2,fps=<fps> -f image2pipe -vcodec mjpeg -q:v <jpeg_quality> pipe:1
   ```
3. **Frame Extraction & Fan-out**:
   - Async reader scans stdout for JPEG SOI (`0xFF 0xD8`) and EOI (`0xFF 0xD9`) markers, wraps each frame in `Bytes` (`Arc`-backed zero-copy sharing), stores it as `latest_frame` for that `StreamKey`, and sends it over a bounded `tokio::sync::broadcast::Sender<Bytes>` (small capacity, e.g., `4`).
   - Slow WebSocket clients drop lagged frames rather than accumulating latency.
4. **Shared Process & Cleanup**:
   - Multiple tabs or endpoints requesting the same `(CameraId, StreamQuality)` share **one** `ffmpeg` process.
   - `Command::kill_on_drop(true)` and synchronous child termination on guard drop ensure child processes never leak if the task aborts or the server exits.
   - When switching qualities for the same camera (`grid ↔ hd`), `StreamManager::subscribe()` tears down any idle sibling-quality worker (`active_viewers == 0`) before spawning the new `ffmpeg` process so single-session cameras do not reject concurrent RTSP connections.
   - When subscriber count reaches `0`, `StreamManager` waits a short grace window (~`2s`) before terminating `ffmpeg` (avoiding rapid kill/respawn on brief reconnects).
   - No maximum duration timeout cuts off an actively viewed stream.

## Live YOLO Overlay Rules

- Explicit `"Live YOLO"` toggle inside `#media-dialog`, **disabled by default** when entering Live mode.
- Runs on a `tokio::time::interval(Duration::from_millis(live_yolo_interval_ms))` task scoped to active `(ws_session, camera_id)` YOLO requests.
- Reads the latest buffered JPEG from `StreamManager` (no extra ONVIF/RTSP snapshot calls) and attempts `object_detector.try_lock()`.
- If `try_lock()` fails (detector is busy handling an ONVIF `Motion`/`Tamper` alert, `manual_detection`, or `POST /detect`), that tick is skipped.
- Filters detections with current `BotConfig.detector.min_confidence` and `BotConfig.detector.types`.

## Web SPA UX & Auto-Pause Rules

1. **Default State**: `#cameras` loads snapshots as before (`<img>` thumbnails).
2. **Card Controls**: Each camera card has a `Live` / `Stop` toggle button, a `Snapshot` button, a `Detect` button, and a preview overlay with quick actions (`Fullscreen`, `Snapshot`, `Detect`).
3. **Global Control**: Panel header includes `"Live All"` / `"Stop All"` toggling `grid` streams across all loaded cards.
4. **Expanded Modal (`#media-dialog`) & `Modal Focus Rule`**:
   - Clicking a `live` or `connecting` camera card preview opens `#media-dialog` directly in live mode **reusing the active `grid` stream seamlessly** (zero stream teardown, zero RTSP reconnection, and bridging the card's latest visible frame) while pausing only *other* background `grid` subscriptions. Clicking a `snapshot` card preview or explicitly pressing `Snapshot` / `Detect` honors that mode.
   - Supports switching between `Snapshot` and `Live` modes (starting in `grid` by default), toggling optional `HD: OFF / HD: ON` (`grid ↔ hd` non-overlapping handoff via `LiveStreamClient.switchQuality()`), toggling `"Live YOLO"` when Live mode is active, and entering the `Fullscreen Video Viewer`.
   - Closing the modal while live/connecting keeps the modal camera streaming in `grid` uninterrupted (or switches `hd → grid` cleanly without overlap if `HD` was enabled) and restores other paused `grid` streams (without issuing spurious `/snapshot` requests while paused). If the operator explicitly stopped live playback (`Stop`, `Refresh Snapshot`, or `Run YOLO Detect`), that camera remains in `Snapshot` mode on close while other paused `grid` cameras resume.
5. **`Fullscreen Video Viewer`**:
   - Can be entered from `#media-dialog` (`Live` or `Snapshot`/YOLO states) or directly from a camera card's quick-fullscreen overlay button (respecting the card's current state: `Snapshot` -> fullscreen snapshot, `live`/`connecting` -> fullscreen reusing the active `grid` stream seamlessly while pausing only *other* background `grid` streams).
   - Exiting modal-launched fullscreen returns to the open detail modal keeping its current mode and quality; exiting card-launched fullscreen closes `#media-dialog` and returns directly to the Cameras grid applying the `Modal Focus Rule`.
   - Uses native Fullscreen API + `screen.orientation.lock('landscape')` (`unlock()` on exit) on capable small/coarse-pointer viewports, syncing with `fullscreenchange` (`Escape` / OS back). When Fullscreen API is unavailable or rejected (e.g., iOS Safari), activates a fixed CSS fallback locking background scroll and rotating `.media-viewport-container` 90° in portrait (`100dvh × 100dvw`), resetting to `0°` when physically rotated to landscape, keeping `<img>` and `#dialog-detection-canvas` aligned.
   - Renders auto-hiding floating top/bottom HUD bars (camera name, status badge, `Exit`; `Live / Stop`, `HD: OFF / HD: ON`, `Live YOLO: ON/OFF`, `Refresh Snapshot`) respecting `safe-area-inset-*`, hiding after ~`3s` of inactivity during `live` playback and revealing on tap, pointer movement, or keyboard focus.
6. **Auto-Pause Lifecycle**:
   - Leaving `#cameras` for `#detector`, `#recordings`, or `#settings` automatically pauses active streams (`stop_all`) and exits fullscreen.
   - Browser `document.visibilitychange` (`hidden`) starts a `10s` grace timer (`Visibility Grace Period`); if still hidden after `10s`, streams pause automatically (and active fullscreen exits cleanly), resuming `grid` streams if the tab becomes visible again while on `#cameras`.
   - `401` auth reset and `beforeunload` exit fullscreen, unlock orientation, and close the WebSocket cleanly.
7. **Frame Rendering**: Incoming binary frames are converted to a `Blob` (`image/jpeg`) and rendered via `URL.createObjectURL(blob)` onto the card `<img>` or `#dialog-snapshot-img` (revoking the previous object URL immediately on `onload` to prevent memory leaks).

## Edge Cases & Error Handling

- **FFmpeg crash / camera disconnect**: `StreamManager` broadcasts a JSON `"error"` status to subscribed WebSocket clients (and logs via `tracing::warn!`) instead of leaving UI spinners hung.
- **Camera missing `rtsp_uri`**: Attempting to stream triggers on-demand ONVIF `get_rtsp_uri()` resolution; if that fails, the WebSocket returns a `"status": "error"` message explaining that no RTSP URI is available.
- **Credential change (`PUT /cameras/{id}/credentials` or `/setcredentials`)**: Must stop any active `StreamManager` producers for that `camera_id` so `ffmpeg` restarts with the new credentials if re-subscribed.
- **WebSocket reconnection**: If the WebSocket drops unexpectedly while streams are active, the SPA retries with bounded backoff and re-sends active subscriptions (or surfaces a `401` login prompt if JWT expired).

## Verification Plan

- Unit tests in `app-services` for JPEG SOI/EOI frame scanner, `StreamingConfig` serde defaults, and `StreamManager` subscriber reference counting / grace-period teardown.
- Unit tests in `api-http` for binary frame header encoding (`[u64 BE | u8 | payload]`) and WS JSON control message parsing.
- Manual integration verification against 5–10 cameras (or multiple test RTSP streams): confirm 1 `ffmpeg` process per active `(camera_id, quality)`, REST calls stay responsive during `"Live All"`, modal `hd` pauses background `grid` streams, switching tabs/hiding tab >10 s stops `ffmpeg`, and `"Live YOLO"` skips cleanly when detector mutex is held.
