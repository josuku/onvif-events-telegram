# ADR-011: Hybrid Windowed H.264 MP4 Recording Playback, Bounded Cache, and Day Timeline

- **Status**: Accepted (Pending Impl)
- **Date**: 2026-12-04

## Context

The embedded Web Dashboard (`#recordings` tab in `api-http/web/`) currently only lists recordings around a narrow `[date - clip, date + clip]` search window and triggers full clip file downloads. Operators cannot watch recorded footage in the browser, inspect a 24-hour recording timeline per day, seek directly into recorded intervals, watch in fullscreen with timeline controls, or visually mark and download a custom clip range.

Supporting in-browser recording playback across the existing camera fleet introduces several protocol and media constraints:

1. **Mixed recording lengths**: Some cameras record short motion-triggered clips (10 s–5 min), while others record continuous footage in long 15–60 minute blocks. Downloading or transcoding a full 60-minute file before playback begins creates unacceptable startup latency.
2. **Heterogeneous vendor APIs (`ApiCameraClient`)**:
   - **Dahua RPC2** downloads whole `.dav` files via `/cgi-bin/RPC_Loadfile`.
   - **Hikvision / TVT / Interlogix ISAPI** downloads raw MP4 blocks via `/ISAPI/ContentMgmt/download`, and currently filters `CMSearchDescription` strictly by `//metadata.psia.org/VideoMotion`, which can hide continuous recordings.
   - **XMeye / iCSee DVRIP** downloads raw HEVC (`.h265x`) over TCP via `download_file_by_time(begin, end)` without a standard RTSP playback URI.
3. **Browser codec compatibility**: H.265/HEVC does not play reliably in native `<video>` elements across common desktop browsers (Firefox, Chrome without hardware decode), requiring guaranteed H.264 video with AAC audio when present.
4. **Constitutional & architectural constraints**:
   - Keep `app-core` pure ([CONSTITUTION.md](../CONSTITUTION.md) Invariant #1) and keep `ApiCameraClient` construction/orchestration centralized in `MediaService` ([ADR-005](./ADR-005-single-api-camera-client-factory.md)).
   - Preserve zero-build-step Vanilla JS ES Modules in `api-http/web/` ([CONSTITUTION.md](../CONSTITUTION.md) Invariant #6) and backwards-compatible `#[serde(default)]` configuration ([CONSTITUTION.md](../CONSTITUTION.md) Invariant #8).
   - Keep Telegram bot recording limits (`MAX_DOWNLOAD_SECONDS = 600` and `49 MB` split) unchanged.
   - Structure frontend and API seams cleanly so future **timeline zoom** and **N-camera synchronized playback** can be layered without rewrites.

## Decision

1. **Hybrid Windowed H.264 MP4 Playback + HTTP `206 Partial Content`**:
   - Serve bounded `Playback Window` MP4 files (default `120 s`, configurable via `http.recording_playback.window_seconds`) encoded with `-movflags +faststart` and delivered over `GET /api/v1/cameras/{id}/recordings/playback` with `Accept-Ranges: bytes` (`206 Partial Content`) for native HTML5 `<video>` playback.
   - Trigger automatic lookahead prefetching (`prefetch_lead_seconds`, default `20 s` before the active window ends) so long continuous segments play smoothly across window boundaries and automatically advance to the next recorded interval of the day.
2. **Guaranteed Browser-Compatible H.264 + AAC Pipeline**:
   - Inspect source media streams with `ffprobe`. If the video track is already `h264`, perform a fast stream copy (`-c:v copy +faststart`); if it is HEVC/H.265 (e.g., XMeye `.h265x`) or another non-H.264 codec, transcode to H.264 (`libx264 -preset veryfast -crf 23`).
   - Preserve audio as AAC (`-c:a aac -b:a 64k`) whenever an audio stream is present so the web player exposes full volume/mute controls.
3. **Bounded Disk `Playback Cache` with Single-Flight Deduplication & Raw Reuse**:
   - Persist temporary playback artifacts under `data/playback_cache/` (covered by `.gitignore`'s `data/` rule), bounded by LRU disk quota (`cache_max_mb: 500`) and TTL (`cache_ttl_minutes: 30`), configurable under optional `http.recording_playback` (`#[serde(default)]`) in `config.yaml`.
   - Enforce per-key **single-flight deduplication** so concurrent seeks and prefetch requests for the same segment or window trigger only one camera download / FFmpeg job.
   - For **Dahua** and **Hikvision**, retain the downloaded raw segment in the `Playback Cache` so subsequent seeks, adjacent playback windows, and clip exports within that block slice locally via `ffmpeg` in under a second without re-downloading from the camera. For **XMeye / DVRIP**, continue requesting only the bounded `[start, end]` window via `download_file_by_time` while preserving the `clamp_end - 1s` workaround ([ADR-007](./ADR-007-vendor-protocol-workarounds.md)).
4. **Normalized UTC `RecordingSegment` Range Queries & `ISAPI Broad Search Fallback`**:
   - Introduce pure domain `RecordingSegment` (`name`, UTC `DateTime<Utc>` `begin`/`end`, `duration_secs`, `size_mb`) in `app-core` and `ApiCameraClient::get_recordings_range(start, end)` so clients query exact local 24-hour boundaries converted to UTC RFC3339 (`from`/`to`) without client-side timezone heuristics.
   - Update `HikvisionIsapiApiCameraClient` to omit the strict `//metadata.psia.org/VideoMotion` filter on broad searches so continuous and motion recordings are returned alike, falling back automatically to the `VideoMotion` filter if a camera firmware rejects or returns empty on the broad query ([CONSTITUTION.md](../CONSTITUTION.md) Invariant #5).
5. **Single-Segment `Clip Selection` Reuse**:
   - Expose `GET /api/v1/cameras/{id}/recordings/clip?start=<RFC3339>&end=<RFC3339>` restricted to a single continuous `RecordingSegment` and capped at `MAX_DOWNLOAD_SECONDS = 600` (10 minutes, no multi-file concatenation in Phase 1), reusing cached raw segments in `Playback Cache` whenever available.
6. **Extensible Frontend Modules & Hybrid Fullscreen HUD**:
   - Separate `Day Timeline` viewport geometry (`[viewStartMs, viewEndMs]` in `recording-timeline.js`, structured for future zoom) and per-camera player state (`RecordingPlayer` in `recording-player.js`, structured for future N-camera layouts) inside `api-http/web/js/`.
   - Reuse the [Spec 08](../specs/08-live-streaming.md) hybrid `FullscreenViewerController` pattern (native Fullscreen API + mobile landscape lock + 90°-rotated portrait CSS fallback for iOS Safari + auto-hiding HUD) so fullscreen mode retains the interactive timeline and playback controls.

## Alternatives Considered

- **Whole-file-only download and playback**: Rejected because 15–60 minute continuous recordings cause excessive wait times before playback starts, especially when XMeye HEVC footage must be transcoded.
- **Live FFmpeg fMP4/MSE or HLS streaming from seek points**: Rejected because MSE has inconsistent iOS Safari support, HLS adds 3–8 s latency and segment churn, XMeye `dvrip-rs` downloads to filesystem paths rather than byte pipes, and every seek would tear down and reopen camera sessions.
- **MJPEG over WebSocket (reusing Spec 08)**: Rejected for recording playback because it lacks audio, lowers framerate, increases CPU load during scrubbing, and loses native `<video>` range buffering and playback-rate controls.
- **Multi-segment FFmpeg concatenation for web clips**: Deferred to keep Phase 1 clipping simple, fast, and deterministic within a single `RecordingSegment` and the `600 s` cap.

## Consequences

- **Positive**: Smooth browser playback with audio, playback speed control, and instant local scrubbing within cached blocks; works uniformly across Dahua, Hikvision/TVT/Interlogix, and XMeye cameras; bounded disk usage with zero external media servers or frontend build tools; clean architectural seams for timeline zoom and multi-camera playback.
- **Negative / Trade-offs**: Consumes up to `cache_max_mb` (default `500 MB`) of temporary disk space under `data/playback_cache/`; first playback of an uncached HEVC/long-block segment still incurs initial camera download/transcode latency; seeking across uncached non-adjacent intervals requires fetching a new window; Phase 1 clipping cannot span across two separate recording files.

## Code References

- `app-core/src/domain/camera.rs` (`RecordingSegment`)
- `app-core/src/domain/config.rs` (`RecordingPlaybackConfig`, `HttpConfig.recording_playback`)
- `app-core/src/traits/api_camera_client.rs` (`ApiCameraClient::get_recordings_range`)
- `api-camera/src/lib.rs`, `api-camera/src/dahua_rpc_api_client.rs`, `api-camera/src/hikvision_isapi_client.rs`, `api-camera/src/dvrip_xmeye_client.rs`
- `app-services/src/media_service.rs`, `app-services/src/playback_cache.rs`
- `api-http/src/routes/media_routes.rs`, `api-http/src/dto.rs`, `api-http/src/lib.rs`
- `api-http/web/js/components/recordings.js`, `api-http/web/js/recording-timeline.js`, `api-http/web/js/recording-player.js`
- `config.yaml.example`
