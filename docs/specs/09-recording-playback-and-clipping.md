# Spec 09 — Recording Playback, Day Timeline & Clipping

> **Status**: Implemented (see [ADR-011](../adrs/ADR-011-recording-playback-windowing-and-cache.md))

## Purpose

Enable operators to browse a camera's 24-hour recording timeline day by day inside the embedded Web Dashboard (`#recordings`), play back recorded footage directly in a native HTML5 `<video>` player with audio, speed controls, and hybrid fullscreen HUD, seek to any recorded interval, jump directly from `#events`, and visually select and download single-segment clips across heterogeneous camera protocols (Dahua, Hikvision/TVT/Interlogix, and XMeye/iCSee).

## Actors & Interfaces

- **Domain Models & Config (`app-core`)**:
  - `RecordingSegment` (`app-core/src/domain/camera.rs`)
  - `RecordingPlaybackConfig` under `HttpConfig.recording_playback` (`app-core/src/domain/config.rs`)
  - `ApiCameraClient::get_recordings_range()` (`app-core/src/traits/api_camera_client.rs`)
- **Vendor Adapters & FFmpeg (`api-camera`)**:
  - `DahuaRpcApiCameraClient`, `HikvisionIsapiApiCameraClient`, `DvrIpXmeyeApiCameraClient` (`api-camera/src/`)
  - `ffprobe` codec inspection & H.264/AAC remux/transcode helpers (`api-camera/src/lib.rs`)
- **Service Layer & Cache (`app-services`)**:
  - `PlaybackCache` (`app-services/src/playback_cache.rs`) — bounded LRU + TTL disk cache with single-flight deduplication
  - `MediaService` (`app-services/src/media_service.rs`) — timeline range listing, windowed playback preparation, prefetching, and single-segment clip export
- **HTTP Routes & DTOs (`api-http`)**:
  - `api-http/src/routes/media_routes.rs` — `/timeline`, `/playback`, `/playback/prefetch`, `/clip` (protected by `auth_middleware`)
  - `api-http/src/dto.rs`, `api-http/src/lib.rs`
- **Web Dashboard (`api-http/web/`)**:
  - `js/components/recordings.js`, `js/recording-timeline.js`, `js/recording-player.js`, `js/api.js`, `index.html`, `css/style.css`

## Domain Model & Configuration

### `RecordingSegment` (`app-core/src/domain/camera.rs`)

Normalized recording interval returned by range queries so the Web SPA never has to guess vendor-specific local/UTC string formats:

```rust
pub struct RecordingSegment {
    pub name: String,            // Vendor file path or playback URI
    pub begin: DateTime<Utc>,    // Canonical UTC start
    pub end: DateTime<Utc>,      // Canonical UTC end
    pub duration_secs: u64,
    pub size_mb: f64,
}
```

### `RecordingPlaybackConfig` (`http.recording_playback` in `config.yaml`, `#[serde(default)]`)

```yaml
http:
  enabled: true
  host: 0.0.0.0
  port: 8080
  auth: ...
  recording_playback:             # optional; defaults apply when omitted
    window_seconds: 120           # max duration of each served playback MP4 window
    prefetch_lead_seconds: 20     # trigger next-window prefetch N seconds before window end
    cache_dir: data/playback_cache
    cache_max_mb: 500             # LRU eviction ceiling
    cache_ttl_minutes: 30         # max idle age before cleanup
```

## Architecture & Data Flow

```mermaid
sequenceDiagram
    participant UI as "Web SPA (#recordings)"
    participant API as "api-http (media_routes)"
    participant MS as "MediaService & PlaybackCache"
    participant Cam as "ApiCameraClient (Vendor)"
    participant FF as "ffmpeg / ffprobe"

    UI->>API: GET /recordings/timeline?from=...&to=...
    API->>MS: get_recordings_range(camera_id, from, to)
    MS->>Cam: get_recordings_range(from, to)
    Cam-->>MS: Vec<RecordingSegment> (UTC)
    MS-->>UI: 200 OK JSON intervals

    UI->>API: GET /recordings/playback?...&start=t0&end=t1
    API->>MS: prepare_playback_window(...)
    alt Window MP4 already in PlaybackCache
        MS-->>API: Cached MP4 path
    else Cache miss (single-flight per key)
        opt Raw block not cached (Dahua / Hikvision) or bounded range (XMeye)
            MS->>Cam: Download raw segment / time window
            Cam-->>MS: Raw media file
        end
        MS->>FF: ffprobe codec check + copy H264 or libx264 + AAC +faststart
        FF-->>MS: Browser-ready MP4 window
    end
    API-->>UI: 206 Partial Content (video/mp4, Accept-Ranges: bytes)

    Note over UI,MS: ~20s before window ends
    UI->>API: POST /recordings/playback/prefetch (next window)
    API-->>UI: 202 Accepted (background warm-up)

    opt Operator downloads Clip Selection
        UI->>API: GET /recordings/clip?start=...&end=...
        API->>MS: export_single_segment_clip(camera_id, start, end)
        MS-->>API: Trimmed MP4 (reusing cached raw block if present)
    end
```

## Vendor Protocol Behavior

1. **Dahua RPC2 (`DahuaRpcApiCameraClient`)**:
   - `get_recordings_range(start, end)` converts UTC bounds to camera local time (`find_recordings`) and parses `StartTime`/`EndTime` via `parse_dahua_time()` into canonical UTC `RecordingSegment` values.
   - Raw `.dav` files downloaded for playback are stored in `PlaybackCache` (`raw/`) so seeking, adjacent `120 s` windows, and clip exports inside the same block slice locally via `ffmpeg` without re-downloading over `/cgi-bin/RPC_Loadfile`.
2. **Hikvision / TVT / Interlogix (`HikvisionIsapiApiCameraClient`)**:
   - `get_recordings_range(start, end)` applies `fake_utc_with_offset()` / `correct_fake_utc()` when `local_time_labeled_as_utc` (`TVF-1103`) is enabled.
   - **`ISAPI Broad Search Fallback`**: Broad range queries omit the strict `<metadataList><metadataDescriptor>//metadata.psia.org/VideoMotion</metadataDescriptor></metadataList>` filter so both continuous and motion recordings are returned; if a firmware rejects the broad XML or returns an empty result on error, the client falls back automatically to the `VideoMotion`-filtered query.
   - Downloaded ISAPI raw blocks are cached in `PlaybackCache` (`raw/`) for fast local slicing.
3. **XMeye / iCSee (`DvrIpXmeyeApiCameraClient`)**:
   - `get_recordings_range(start, end)` calls `list_local_files` without the `MAX_FILES = 5` cap and converts local `BeginTime`/`EndTime` strings into UTC `RecordingSegment` entries.
   - Playback windows download only `[start, end]` via `download_file_by_time`, preserving the `clamp_end - 1s` workaround ([ADR-007](../adrs/ADR-007-vendor-protocol-workarounds.md)) and preserving partial bytes on segment error/timeout.
   - Because XMeye outputs raw HEVC (`.h265x`), `ffmpeg` transcodes playback windows to H.264 (`libx264 -preset veryfast`) for universal browser playback.

## REST API Endpoints

All endpoints below are registered in `api-http/src/lib.rs` (including `ApiDoc` OpenAPI schemas) and protected by `auth_middleware` (accepting `HttpOnly` cookie `token`, `Authorization: Bearer <jwt>`, or `?token=<jwt>` for `<video>` and `<a download>` elements):

1. **`GET /api/v1/cameras/{id}/recordings/timeline?from=<RFC3339>&to=<RFC3339>`**
   - Queries `RecordingSegment` intervals intersecting `[from, to]` in UTC.
   - Validates `from < to` and bounds maximum range span (e.g., `<= 48h` to accommodate DST transitions and local midnight offsets).
   - Returns `200 OK` with `Vec<RecordingSegment>` sorted ascending by `begin`.
2. **`GET /api/v1/cameras/{id}/recordings/playback`**
   - Query parameters: `segment_begin=<RFC3339>&segment_end=<RFC3339>&start=<RFC3339>&end=<RFC3339>` (and optional `segment_name` hint).
   - Clamps `[start, end]` to `window_seconds` (default `120 s`) within `[segment_begin, segment_end]`.
   - Prepares or fetches the cached H.264/AAC MP4 window and serves it with `Content-Type: video/mp4`, `Accept-Ranges: bytes`, `200 OK` or `206 Partial Content` (`Content-Range`), and `Cache-Control: private, max-age=300`.
3. **`POST /api/v1/cameras/{id}/recordings/playback/prefetch`**
   - JSON body `{ "segment_begin": "...", "segment_end": "...", "start": "...", "end": "..." }`.
   - Spawns background preparation in `PlaybackCache` (deduplicated via single-flight) and immediately returns `202 Accepted`.
4. **`GET /api/v1/cameras/{id}/recordings/clip?start=<RFC3339>&end=<RFC3339>`**
   - Validates `start < end`, `end - start <= 600` (`MAX_DOWNLOAD_SECONDS`), and that `[start, end]` falls inside a single continuous `RecordingSegment`.
   - Reuses a cached raw segment in `PlaybackCache` when present, trims/converts to H.264/AAC MP4 (`+faststart`), and returns `200 OK` with `Content-Type: video/mp4` and `Content-Disposition: attachment; filename="camera_<id>_<start>_<end>.mp4"`.
5. **Backwards Compatibility**:
   - Existing `GET /api/v1/cameras/{id}/recordings`, `/recordings/summary`, and `/recordings/download` remain unchanged for Telegram and legacy callers.

## Playback Cache, Single-Flight & FFmpeg Pipeline

1. **Disk Layout (`cache_dir`, default `data/playback_cache/`)**:
   - `raw/` — cached vendor raw files (`<camera_id>_<segment_hash>.<ext>`) for Dahua/Hikvision block reuse.
   - `windows/` — browser-ready MP4 windows (`<camera_id>_<window_hash>.mp4`).
   - Temporary `.tmp` files are written atomically and renamed on completion so partial encodes are never served.
2. **Eviction & Startup Cleanup**:
   - On startup, clear stale `.tmp` artifacts and expired entries older than `cache_ttl_minutes` (default `30 min`).
   - Before/after cache writes, update access timestamps (`atime`/in-memory LRU index) and evict oldest entries (expired TTL first, then LRU) until total directory size `<= cache_max_mb` (default `500 MB`).
3. **Single-Flight Deduplication**:
   - An in-memory `HashMap<CacheKey, SharedFuture>` (or `tokio::sync::watch` / `broadcast` per key) guarantees that rapid duplicate requests or overlapping seek + prefetch calls for the same key share one download/FFmpeg task.
4. **FFmpeg H.264/AAC Normalization**:
   - Probe input video & audio streams via `ffprobe`.
   - If `codec_name == "h264"`, try `-c:v copy` with `-movflags +faststart` first (falling back to `libx264 -preset veryfast -crf 23` on failure, matching [CONSTITUTION.md](../CONSTITUTION.md) Invariant #5).
   - If `codec_name != "h264"` (e.g., `hevc` from XMeye), encode directly with `libx264 -preset veryfast -crf 23 -movflags +faststart`.
   - If an audio stream is present, encode/remux audio as `-c:a aac -b:a 64k`; if absent, omit audio mapping cleanly.

## Web SPA UX (`#recordings` Tab)

1. **Camera & Day Selector**:
   - Camera dropdown (`<select>`) + compact day navigation bar: `◀` (previous day), native `<input type="date">` (`max = today`), `▶` (next day, disabled when selected date is today), and `Today` button.
   - Changing the camera or date immediately queries `GET /api/v1/cameras/{id}/recordings/timeline` for local `[00:00:00, 23:59:59.999]` converted to UTC RFC3339.
2. **Native Video Player & Full Controls (`recording-player.js`)**:
   - Renders an HTML5 `<video>` element (native browser controls disabled) with a custom control bar:
     - `Play / Pause`, `Stop`, `-10s`, `+10s`
     - Playback speed selector (`0.5x`, `1x`, `2x`, `4x`)
     - Mute/unmute toggle + volume slider
     - Live absolute wall-clock timestamp (`HH:MM:SS` in local time) + active interval bounds
     - Loading/buffering spinner overlay while fetching/transcoding an uncached window
     - `Fullscreen` button
3. **24-Hour Day Timeline (`recording-timeline.js`) & Zoom/Pan**:
   - Renders a horizontal progress bar representing `[viewStartMs, viewEndMs]` inside `[dayStartMs, dayEndMs]` (defaulting to the full 24-hour local day `00:00:00`–`24:00:00`, clamping segments that cross midnight visually to the day boundary while keeping true UTC segment metadata for requests).
   - Paints all `RecordingSegment` intervals as clickable colored tracks over empty gaps, plus a live playhead marker and adaptive tick marks (`buildAdaptiveTicks`, scaling from `3h` down to `15s` with `HH:MM:SS` precision when zoomed).
   - **Zoom & Pan (Desktop + Isolated Mobile Zone)**:
     - Header zoom controls (`−`, active span readout e.g. `15m (14:10–14:25)`, `+`, `24h` reset) plus keyboard shortcuts (`+` / `−` / `0`), capped between `MIN_VIEW_SPAN_MS` (`60 s`) and the full calendar day.
     - **Desktop**: mouse wheel zooms anchored at the cursor timestamp (`WHEEL_ZOOM_FACTOR`), horizontal wheel pans when zoomed, and left-drag (`> 6 px` threshold) pans the zoomed track.
     - **Mobile**: `.timeline-track` uses `touch-action: none` and blocks Safari `gesturestart`/`gesturechange` **strictly inside the track element** (preserving normal page vertical scrolling everywhere else) to support isolated 2-finger pinch-to-zoom + midpoint pan and 1-finger horizontal panning when zoomed without affecting the rest of the page.
   - Hovering shows a tooltip with the exact local time (`HH:MM:SS`) and `"No recording"` over empty gaps.
   - **Click / Seek Behavior**:
     - Clicking inside a painted interval resolves the exact target timestamp, loads the covering `Playback Window` (seeking within the already-loaded `<video>` if the timestamp lies inside the active window), and starts playback immediately.
     - Clicking an empty gap does **not** start playback and shows non-intrusive `"No recording at HH:MM:SS"` feedback.
   - **Seamless Window & Interval Advancement**:
     - `prefetch_lead_seconds` (`20 s`) before the active `Playback Window` ends, the player sends `POST .../playback/prefetch` for the next `120 s` window (or the start of the next `RecordingSegment` if near segment end).
     - On `<video>` `ended`, the player advances seamlessly to the next window in the segment, or automatically transitions to the next recorded `RecordingSegment` of the day (stopping cleanly after the day's final segment).
4. **Single-Segment Clipping Tool (`Clip Selection`)**:
   - Toggling `"Clip Mode"` displays draggable start/end handles on the timeline over a single `RecordingSegment`, paired with bidirectional `Start (HH:MM:SS)` and `End (HH:MM:SS)` inputs, duration readout, and `"Download Clip"` button. When entering `"Clip Mode"` from the full 24h view, the timeline automatically zooms onto the active clip window (`computeClipFocusViewport`) so both handles start separated and easy to drag on mobile.
   - Enforces single-segment boundaries and the `600 s` (`10 min`) maximum duration in the UI before calling `GET /api/v1/cameras/{id}/recordings/clip`.
5. **Hybrid Fullscreen HUD**:
   - Reuses the [Spec 08](./08-live-streaming.md) `FullscreenViewerController` hybrid strategy: native Fullscreen API + `screen.orientation.lock('landscape')` (`unlock()` on exit) on capable mobile devices, with a fixed 90°-rotated portrait CSS fallback for iOS Safari.
   - Displays an auto-hiding floating HUD (`~3 s` inactivity timeout during playback; stays visible while paused or scrubbing) containing the camera/date header, playback controls, volume, and the interactive `Day Timeline`.
6. **Collapsible Segments Table & Summary Banner**:
   - Retains the `Summary` banner (`GET /api/v1/cameras/{id}/recordings/summary`) and renders the per-file segments table inside a collapsible `<details>` section below the player for diagnostics and direct file download.
7. **Events Deep-Link (`openForEvent`)**:
   - Clicking `View Recording` from `#events` switches to `#recordings`, selects the event's camera and local calendar date, loads the day timeline, seeks to `event_timestamp - 5s` (clamped to the matching segment's start), and starts playback automatically.
   - **No event markers** are painted onto the recording timeline in Phase 1.
8. **Lifecycle & Auto-Pause**:
   - Navigating away from `#recordings`, `401` auth resets, or `beforeunload` pauses playback, aborts pending timeline/prefetch requests (`AbortController`), and exits fullscreen cleanly.
9. **Future Extensibility Seams**:
   - **N-Camera Synchronized Layout**: Per-camera playback state, active window tracking, and prefetch scheduling live inside instantiable `RecordingPlayer` objects (`recording-player.js`), allowing a future multi-camera grid to drive N synchronized players from a shared master clock.

## Edge Cases & Error Handling

- **Midnight-crossing segments & DST**: Querying `from`/`to` in UTC RFC3339 handles `23 h` and `25 h` local DST days cleanly; segments starting before `00:00` or ending after `24:00` are visually clipped to the day bar while passing true segment bounds to `/playback`.
- **Rapid scrubbing / stale requests**: Each seek increments a monotonic `requestSeq` and aborts superseded fetch/prefetch calls so an older slow camera download never overwrites a newer seek target.
- **Unreachable camera / timeout**: All vendor calls retain explicit timeouts ([CONSTITUTION.md](../CONSTITUTION.md) Invariant #4); UI surfaces an inline error banner with retry instead of spinning indefinitely.
- **Expired JWT in `<video>`**: Playback URL errors check auth state (`GET /api/v1/auth/me` or `401` handling) so expired sessions trigger `#login-dialog` cleanly.
- **Disk cache pressure**: Eviction runs under an async lock before returning newly written files, and missing/evicted cache files gracefully regenerate on demand.

## Verification Plan

- **Unit Tests**:
  - `app-core`: `RecordingPlaybackConfig` `#[serde(default)]` deserialization and `RecordingSegment` helpers.
  - `api-camera`: `HikvisionIsapiApiCameraClient` broad search XML builder and `VideoMotion` fallback parser tests; Dahua/XMeye UTC range timestamp normalization tests.
  - `app-services`: `PlaybackCache` LRU/TTL eviction, single-flight deduplication, and single-segment clip bounds validation (`<= 600 s`).
  - `api-http`: Route query validation (`timeline`, `clip` >600 s rejection, `206 Partial Content` byte-range header tests) and `ApiDoc` OpenAPI generation.
- **Manual Integration Verification**:
  - Verify against Dahua, Hikvision/TVT, and XMeye cameras across desktop (Chrome/Firefox) and mobile (Android/iOS Safari): 24h day timeline rendering, gap click rejection, auto-advance across intervals, seamless `120 s` window transition, single-segment clip download, `#events` deep-link playback, and hybrid fullscreen rotation.
