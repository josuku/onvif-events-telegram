# ADR-001: Trait-Based Dependency Injection and Pure `app-core`

- **Status**: Accepted
- **Date**: 2024–2026 (retroactively documented 2026-11-29)

## Context

`onvif-events-telegram` integrates multiple external protocols and libraries (`teloxide`, `onvif-rs`, `dvrip-rs`, `reqwest`, `rusqlite`, `ort`, `axum`). Tightly coupling domain types or orchestration loops to concrete I/O clients makes testing difficult and forces heavy recompilations across crates.

## Decision

Isolate all domain entities, error types, helpers, and behavioral contracts inside `app-core` with zero infrastructure dependencies, exposing 6 `Send + Sync` traits (`CommandProcessor`, `Notifier`, `OnvifCameraClient`, `ApiCameraClient`, `ObjectDetector`, `OnvifRsDiscoveryClient`). Infrastructure crates implement these traits and are wired together in `onvif-events-telegram/src/main.rs` via `Arc<dyn Trait>`.

The sole optional dependency flag on `app-core` is `utoipa` (for deriving OpenAPI `ToSchema` on domain DTOs reused by `api-http`).

## Alternatives Considered

- **Single monolithic crate**: Simpler initially, but causes slow rebuilds and blurs boundaries between Telegram, HTTP, ONVIF, and vendor APIs.
- **Concrete struct injection without traits**: Prevents creating lightweight test doubles/mocks for camera and notification behavior.

## Consequences

- **Positive**: Clean separation of concerns; `app-core` compiles quickly and stays portable; domain tests require no network or hardware.
- **Negative / Trade-offs**: Async trait methods rely on `#[async_trait]`, incurring minor heap allocation (`BoxFuture`) per call, which is negligible relative to camera/network I/O.

## Code References

- `app-core/Cargo.toml`
- `app-core/src/traits/`
- `app-core/src/domain/`
- `onvif-events-telegram/src/main.rs`
