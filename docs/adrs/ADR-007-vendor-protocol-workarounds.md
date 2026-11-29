# ADR-007: Vendor-Specific Protocol and Timing Workarounds

- **Status**: Accepted
- **Date**: 2026-11-16 (consolidated 2026-11-29)

## Context

Real-world IP cameras from Dahua, Hikvision/Interlogix/TVT, and XMeye/iCSee deviate significantly from ONVIF and HTTP standards in timestamps, storage paths, stream boundaries, and discovery behavior. Generic implementations without vendor workarounds fail silently, download the wrong clip, or hang indefinitely.

## Decision

Encapsulate verified hardware workarounds inside their respective protocol adapters and document each constraint explicitly:

1. **Dahua `Dirs` fallback (`dahua_rpc_api_client.rs`)**: Query `mediaFileFind` with `Dirs: ["/mnt/sd"]` and types `["dav", "mp4"]` first; if the camera rejects it (e.g., `Component error: interface not found!` when no SD is mounted), retry without `Dirs` using `["dav"]`.
2. **Half-open clip boundary `[begin, end)` (`dahua_rpc_api_client.rs`, `hikvision_isapi_client.rs`, `dvrip_xmeye_client.rs`)**: Match consecutive recordings using `begin <= target && target < end` so an event occurring on an exact file boundary selects the starting clip rather than the ending previous clip.
3. **Hikvision/TVT `fake_utc` (`hikvision_isapi_client.rs`, `media_service.rs`)**: Models matching `"TVF-1103"` return local timestamps suffixed with `Z`; `fake_utc = true` compensates using the host's local UTC offset (`fake_utc_with_offset` / `correct_fake_utc`).
4. **XMeye DVRIP `clamp_end - 1s` & hex `FileLength` (`dvrip_xmeye_client.rs`)**: Subtract 1 second when `clamp_end == seg_end` to prevent the camera from entering continuous live-streaming mode; parse `FileLength` as hexadecimal KB; preserve partial bytes on segment timeout.
5. **ONVIF event fixed-offset clock fix (`onvif_rs_camera_client.rs`)**: `correct_fixed_offset_bug()` snaps ONVIF event timestamps off by whole hours (±5 min tolerance) to UTC.
6. **WS-Discovery `/32` netmask guard (`onvif_rs_discovery_client.rs`)**: Skip unicast fallback when `netmask == 255.255.255.255` (Docker Desktop on Windows) to prevent a zero-division panic in `onvif-rs`.

## Alternatives Considered

- **Global configuration flags for every quirk**: Burdens users with opaque low-level settings when vendor/model detection (`DeviceInfo`) or automatic fallback already resolves them.

## Consequences

- **Positive**: High compatibility across tested firmware (`IPC-HFW2320R-ZS`, `TVF-1103`, XMeye `H264`) without manual user tuning.
- **Negative / Trade-offs**: Model-specific checks (like `model.contains("TVF-1103")`) may need expansion if additional camera models exhibit the same firmware bug.

## Code References

- `api-camera/src/dahua_rpc_api_client.rs`
- `api-camera/src/hikvision_isapi_client.rs`
- `api-camera/src/dvrip_xmeye_client.rs`
- `onvif/src/onvif_rs_camera_client.rs`
- `onvif/src/onvif_rs_discovery_client.rs`
