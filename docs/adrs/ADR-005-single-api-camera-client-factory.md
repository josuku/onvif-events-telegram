# ADR-005: Single `ApiCameraClient` Factory and Cache in `MediaService`

- **Status**: Accepted
- **Date**: 2026-11-29

## Context

Previously, manufacturer-to-client instantiation (`Dahua`, `H264`, `Interlogix | TVT | Hikvision`) was duplicated between `AppCommandProcessor::make_api_camera_client()` and `MediaService::get_or_create_api_camera_client()`. Furthermore, both functions mutated a cloned `CameraData` without storing the resulting `Arc<dyn ApiCameraClient>` or `DeviceInfo` back in `MemoryRepository`, causing repeated ONVIF `GetDeviceInformation` calls on every command or HTTP request.

## Decision

Consolidate all `ApiCameraClient` creation inside `MediaService::get_api_camera_client()`, remove `make_api_camera_client()` from `AppCommandProcessor`, and persist the created `DeviceInfo` and `Arc<dyn ApiCameraClient>` in `MemoryRepository::set_api_camera_client()`. Cache entries are automatically invalidated when `update_camera_credentials()` or `replace_camera_client()` runs. `MediaService` also exposes `set_optical_zoom()` and `reboot_camera()` so Telegram and future HTTP routes share the exact same path.

## Alternatives Considered

- **Keeping a separate factory in `onvif-events-telegram`**: Guarantees drift when new manufacturers or model quirks (e.g., `fake_utc`) are added.
- **Separate `HashMap<CameraId, Arc<dyn ApiCameraClient>>` inside `MediaService`**: Splits camera lifecycle state between `MemoryRepository` and `MediaService`, complicating cache invalidation on credential/IP updates.

## Consequences

- **Positive**: Single source of truth for vendor dispatch; avoids redundant ONVIF queries; automatic cache invalidation tied to `CameraData`.
- **Negative / Trade-offs**: `AppCommandProcessor` depends on `MediaService` for recording, zoom, and reboot operations.

## Code References

- `app-services/src/media_service.rs`
- `repository/src/memory_repository.rs`
- `onvif-events-telegram/src/app_command_processor.rs`
