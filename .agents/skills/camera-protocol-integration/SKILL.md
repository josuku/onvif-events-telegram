---
name: camera-protocol-integration
description: >-
  Guides adding a new camera manufacturer, extending proprietary API clients in
  api-camera, or updating ONVIF client behavior in onvif. Use when implementing
  or modifying recording search, video download, zoom, reboot, snapshot, or
  vendor-specific protocol workarounds.
---

# Camera Protocol Integration

Use this runbook when integrating a new camera manufacturer or extending `ApiCameraClient` / `OnvifCameraClient` while respecting [ADR-005](../../../docs/adrs/ADR-005-single-api-camera-client-factory.md) and [ADR-007](../../../docs/adrs/ADR-007-vendor-protocol-workarounds.md).

## Steps

1. **Review protocol contracts and existing quirks**:
   - Read [03-recordings-and-camera-apis.md](../../../docs/specs/03-recordings-and-camera-apis.md) and [01-onvif-discovery-and-events.md](../../../docs/specs/01-onvif-discovery-and-events.md).
2. **Implement or update the vendor client (`api-camera` or `onvif`)**:
   - Place proprietary HTTP/TCP clients in `api-camera/src/` implementing `ApiCameraClient`.
   - Normalize hosts cleanly and enforce explicit network/connect timeouts (`10s`–`15s` control, `300s` downloads).
   - Match recordings using half-open intervals `[begin, end)` (`begin <= target < end`) to avoid boundary off-by-one downloads.
   - Clamp download intervals via `api_camera::get_clip_interval_clamped()` (`MAX_DOWNLOAD_SECONDS = 600`) and transcode via `api_camera::ffmpeg_trim_and_convert()`.
   - Document any vendor quirk (e.g., `fake_utc`, `Dirs` fallback, `clamp_end - 1s`, hex file sizes) and update `docs/adrs/ADR-007-vendor-protocol-workarounds.md` if introducing a new workaround.
   - Do NOT hardcode credentials; never expand `oet1`/`oet12345` beyond `is_xmeye_manufacturer` (see [ADR-006](../../../docs/adrs/ADR-006-icsee-xmeye-default-credentials-workaround.md)).
3. **Wire exclusively through `MediaService`**:
   - Register manufacturer matching (`device_info.manufacturer` / `device_info.model`) **only** inside `MediaService::get_api_camera_client()` in `app-services/src/media_service.rs`.
   - Ensure the client is cached via `MemoryRepository::set_api_camera_client()`.
4. **Add fixture-based unit tests**:
   - Follow `api-camera/src/hikvision_isapi_client.rs` tests to add unit tests covering XML/JSON/binary response parsing, timestamp timezone conversion, and clip-window clamping without requiring physical hardware.

## Validation

Run `cargo test -p api-camera -p onvif -p app-services` followed by `cargo test --workspace` and update the protocol support table in `MEMORY.md` and `docs/specs/03-recordings-and-camera-apis.md`.
