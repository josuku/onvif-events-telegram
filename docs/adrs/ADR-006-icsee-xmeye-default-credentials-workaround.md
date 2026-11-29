# ADR-006: Legacy ONVIF Default Credentials (`oet1`/`oet12345`) for iCSee/XMeye

- **Status**: Accepted (Legacy Workaround)
- **Date**: 2026-11-29 (historical origin retroactively documented)

## Context

Low-cost Chinese cameras running iCSee/XMeye firmware (reporting ONVIF manufacturer `"H264"`) frequently return snapshot URIs whose embedded credentials fail HTTP authentication, even when the camera's primary RTSP credentials are valid. Early investigation uncovered a flaw in those cameras' ONVIF server allowing `devicemgmt::CreateUsers` to create a new administrator account without valid prior ONVIF authentication, after which substituting those credentials into the snapshot URI query parameters restored HTTP snapshot downloads.

## Decision

Retain `DEFAULT_USERNAME` (`"oet1"`) and `DEFAULT_PASSWORD` (`"oet12345"`) in `onvif/src/onvif_rs_service_clients.rs` strictly as a legacy recovery mechanism for iCSee/XMeye cameras:
- Guarded in `OnvifRsCameraClient::create_user_and_fix_snapshot_uri()` by `is_xmeye_manufacturer(&device_info.manufacturer)` (`"H264"`).
- Bounded automatically during snapshot resolution by `MAX_SNAPSHOT_URI_RECOVERY_ATTEMPTS = 3`, or invoked manually via `/fixsnapshot` / `POST /api/v1/cameras/{id}/fix-snapshot-uri`.
- Prohibited from being replicated or expanded to new hardcoded credentials elsewhere in the codebase.

## Alternatives Considered

- **Removing the workaround completely**: Breaks zero-config snapshot recovery on existing iCSee/XMeye deployments where RTSP fallback is slower or undesired.
- **Generating random credentials and persisting per camera**: Cleaner long-term, but unnecessary complexity for a legacy vendor quirk already isolated to `"H264"` devices.

## Consequences

- **Positive**: Existing iCSee/XMeye cameras recover working HTTP snapshot URIs automatically; non-XMeye cameras never trigger unauthenticated user creation.
- **Negative / Trade-offs**: Creates a known fixed account (`oet1`/`oet12345`) on vulnerable `"H264"` cameras on the local network; operators who prefer avoiding this can switch the camera to `SnapshotMethod::Rtsp` (`/configsnapshot <id> rtsp`).

## Code References

- `onvif/src/onvif_rs_service_clients.rs`
- `onvif/src/onvif_rs_camera_client.rs`
- `app-services/src/camera_service.rs`
