# ADR-009: Live RTSP Web Streaming via Multiplexed Binary WebSocket & Shared FFmpeg Fan-out

- **Status**: Accepted (Implemented)
- **Date**: 2026-11-29 (Updated 2026-11-30)

## Context

The embedded Web Dashboard (`api-http/web/`) displays camera snapshots by default and supports on-demand `/detect` and snapshot refreshes, but cannot stream live video. We need on-demand live RTSP viewing in the browser with these constraints:

1. **Snapshot-first default**: Camera cards load snapshots by default; live video starts only when explicitly requested (per camera, via global `"Live All"`, or in the expanded preview modal).
2. **Scale**: Support 5–10 simultaneous live camera cards on an x86_64 server with medium/high CPU.
3. **Media requirements**: Video-only, low latency (~0.5–1 s), compatible with desktop and mobile browsers (iOS/Android/Chrome/Firefox).
4. **Single-binary / single-container architecture**: Reuse Rust + existing `ffmpeg` without adding external sidecar services (`go2rtc`, `mediamtx`) or a Node.js frontend build step ([CONSTITUTION.md](../CONSTITUTION.md) Invariant #6).
5. **Browser & camera connection limits**:
   - Axum serves HTTP/1.1, where browsers enforce a **6-connection-per-origin limit**; opening 6–10 separate HTTP MJPEG streams would stall cameras 7–10 and block REST `fetch()` calls.
   - Low-cost IP cameras frequently reject >2 concurrent RTSP sessions.
6. **Live YOLO overlay**: When enabled inside the expanded modal, periodic YOLO bounding boxes must not starve or delay real ONVIF security alerts.

## Decision

1. **Multiplexed Binary WebSocket as Primary SPA Transport + Optional MJPEG Endpoint**:
   - Expose `GET /api/v1/stream/ws` (enabling `axum`'s `ws` feature) to multiplex up to 10+ live streams over **one** connection per browser tab using binary JPEG frames (`[camera_id: u64 BE | quality: u8 | jpeg_bytes]`) and JSON control/status/detection messages.
   - Optionally expose `GET /api/v1/cameras/{id}/stream?quality=grid|hd` (`multipart/x-mixed-replace; boundary=frame`) for external clients (e.g., Home Assistant, VLC) backed by the exact same producer fan-out.
2. **Two Quality Profiles (`grid` and `hd`) with Optional Config (`http.streaming`)**:
   - `grid` (default: width `640`, `5` fps, `-q:v 5`) for multi-camera dashboard cards.
   - `hd` (default: width `1280`, `10` fps, `-q:v 3`) for the expanded modal.
   - Configurable via an optional `http.streaming` block (`#[serde(default)]`) in `config.yaml` with `live_yolo_interval_ms` (default `1500` ms, minimum `500` ms).
   - Uses stored `cameras.rtsp_uri` (injecting credentials only at `ffmpeg` spawn time, never logged), falling back to on-demand `onvif_client.get_rtsp_uri()` resolution and persisting it to SQLite if `rtsp_uri` is `None`.
3. **Shared `StreamManager` Fan-out & Lifecycle Rules**:
   - Maintain at most **one `ffmpeg` process per `(CameraId, StreamQuality)`** inside `app-services` (`StreamManager`), fanning out frames via a small bounded `tokio::sync::broadcast` channel (dropping lagged frames so latency stays ~0.5–1 s).
   - Terminate `ffmpeg` (`kill_on_drop(true)`) after the last subscriber disconnects (following a ~2 s grace window to avoid process thrashing on quick reconnects), with **no arbitrary session duration cap** while actively watched.
   - **Modal focus rule**: Clicking a `live` or `connecting` camera card preview opens the expanded modal (or card-launched fullscreen) reusing the camera's active `grid` stream seamlessly without stopping or reconnecting RTSP (bridging the card's latest visible frame) while pausing only *other* background `grid` subscriptions. An optional `HD: OFF / HD: ON` toggle inside the modal and fullscreen HUD switches `grid ↔ hd` cleanly without concurrent RTSP overlap (tearing down idle sibling-quality workers in `StreamManager` before opening the new quality). Closing the modal keeps the modal's camera streaming in `grid` uninterrupted (or hands back `hd → grid` if `HD` was toggled on) and resumes other paused `grid` streams unless explicitly stopped (`Stop`, `Refresh Snapshot`, or `Run YOLO Detect`).
   - **Auto-pause in SPA**: Automatically stop/pause streams when leaving `#cameras`, when the browser tab stays hidden (`visibilitychange`) for >10 s (auto-resuming when visible again on `#cameras`), on `401` auth reset, and on `beforeunload`.
4. **Non-Blocking Live YOLO Overlay in Modal**:
   - Controlled by an explicit `"Live YOLO"` toggle (**OFF by default** when opening Live mode).
   - Evaluates the **latest JPEG frame already buffered in `StreamManager`** every `live_yolo_interval_ms` using **`object_detector.try_lock()`** — skipping the cycle if the detector is busy processing an ONVIF event or `/detect`.
5. **`Fullscreen Video Viewer` & Hybrid Orientation Engine**:
   - Accessible from both the camera detail modal (`Live` and `Snapshot`/YOLO modes) and a quick-fullscreen overlay button on each camera card (respecting the card's current state and returning straight to the grid on exit when launched from a card, or returning to the modal when launched from the modal).
   - Uses the native Fullscreen API plus `screen.orientation.lock('landscape')` (`unlock()` on exit) on capable small/coarse-pointer viewports, and falls back to a fixed CSS overlay that locks background scroll and rotates the shared `.media-viewport-container` stage 90° in portrait (`100dvh × 100dvw`, resetting to `0°` when physically rotated to landscape) for browsers without Fullscreen API support on non-`<video>` containers (such as iOS Safari).
   - Renders auto-hiding floating top/bottom HUD controls (~3 s inactivity timer during active `live` playback, revealed on tap, pointer movement, or keyboard focus) while keeping `<img>` and `#dialog-detection-canvas` aligned inside the shared stage.

## Alternatives Considered

- **Per-camera HTTP/1.1 MJPEG (`<img src="/cameras/{id}/stream">`) for the grid**: Rejected because browsers cap HTTP/1.1 connections at 6 per origin, starving both cameras 7–10 and concurrent REST API requests.
- **Multiplexed SSE with base64 JPEGs**: Adds ~33% bandwidth and client-side decoding overhead compared to binary WebSocket frames.
- **fMP4 / MediaSource Extensions (MSE)**: Poor iOS Safari support and incompatible with H.265/HEVC cameras (e.g., XMeye/iCSee) without full H.264 video transcoding anyway.
- **HLS (`.m3u8` + `.ts`)**: Introduces 3–8 s glass-to-glass latency and disk segment churn.
- **WebRTC / external `go2rtc` or `mediamtx` sidecar**: Violates the single-binary/single-container goal and complicates Docker/NAT networking.

## Consequences

- **Positive**: Bypasses the HTTP/1.1 6-connection limit cleanly; keeps latency around ~0.5–1 s; protects cheap cameras from duplicate RTSP sessions; works identically across desktop and mobile browsers without npm/bundlers; never delays ONVIF detection alerts.
- **Negative / Trade-offs**: Transcoding 5–10 simultaneous streams to JPEG consumes noticeable CPU while active (mitigated by `grid` downscaling to 640px @ 5 fps and automatic tab/visibility pausing); video-only (no live audio); requires enabling `ws` on `axum` (`tokio-tungstenite`); iOS Safari lacks native Fullscreen API and `screen.orientation.lock()` on `<div>`/`<img>` containers, requiring a CSS 90°-rotated portrait fallback overlay that cannot hide browser URL chrome.

## Code References

- `app-core/src/domain/config.rs` (`StreamingConfig`, `StreamProfileConfig`)
- `app-services/src/stream_manager.rs` (`StreamManager`, `StreamQuality`, frame fan-out & `try_lock()` YOLO loop)
- `api-http/Cargo.toml` (`axum` `ws` feature)
- `api-http/src/routes/stream_routes.rs` (`/api/v1/stream/ws`, `/api/v1/cameras/{id}/stream`)
- `api-http/web/js/live-stream.js` (`LiveStreamClient`, `AutoPauseController`, `ModalContinuityCoordinator`, `FullscreenViewerController`)
- `api-http/web/js/components/cameras.js`, `api-http/web/index.html`, `api-http/web/css/style.css`
