# Architectural Decision Records (ADRs)

This directory records significant architectural and protocol-level decisions made in `onvif-events-telegram`, including their context, trade-offs, and code references.

## Index

| ID | Title | Status | Date |
|----|-------|--------|------|
| [ADR-001](./ADR-001-trait-based-di-and-pure-core.md) | Trait-Based Dependency Injection and Pure `app-core` | Accepted | 2024–2026 |
| [ADR-002](./ADR-002-memory-repository-plus-sqlite.md) | `MemoryRepository` RAM Cache Backed by SQLite Without ORM | Accepted | 2024–2026 |
| [ADR-003](./ADR-003-offline-yolo11n-onnx-runtime.md) | Offline YOLO11n Object Detection via ONNX Runtime | Accepted | 2024–2026 |
| [ADR-004](./ADR-004-shared-services-axum-jwt-and-embedded-spa.md) | Shared `app-services`, Axum REST API with JWT, and Embedded Web SPA | Accepted | 2026-11-23 |
| [ADR-005](./ADR-005-single-api-camera-client-factory.md) | Single `ApiCameraClient` Factory and Cache in `MediaService` | Accepted | 2026-11-29 |
| [ADR-006](./ADR-006-icsee-xmeye-default-credentials-workaround.md) | Legacy ONVIF Default Credentials (`oet1`/`oet12345`) for iCSee/XMeye | Accepted (Legacy Workaround) | 2026-11-29 |
| [ADR-007](./ADR-007-vendor-protocol-workarounds.md) | Vendor-Specific Protocol and Timing Workarounds | Accepted | 2026-11-16 |
| [ADR-008](./ADR-008-docker-host-network-and-cargo-chef.md) | Docker `cargo-chef` Multi-Stage Build and `network_mode: host` | Accepted | 2024–2026 |
| [ADR-009](./ADR-009-live-rtsp-web-streaming.md) | Live RTSP Web Streaming via Multiplexed Binary WebSocket & Shared FFmpeg Fan-out | Accepted (Pending Impl) | 2026-11-29 |
| [ADR-010](./ADR-010-event-history-persistence-and-retention.md) | Event History Persistence, Snapshot Storage, and Retention | Accepted | 2026-12-03 |
| [ADR-011](./ADR-011-recording-playback-windowing-and-cache.md) | Hybrid Windowed H.264 MP4 Recording Playback, Bounded Cache, and Day Timeline | Accepted (Implemented) | 2026-12-04 |
| [ADR-012](./ADR-012-daily-report-sqlite-and-timelapse.md) | SQLite-Backed Daily Report and Concatenated Daily Timelapse | Accepted (Pending Impl) | 2026-12-07 |

---

## Lightweight ADR Template

When introducing a major architectural shift or relaxing a [Constitution invariant](../CONSTITUTION.md), create `ADR-NNN-short-kebab-title.md` using this format:

```markdown
# ADR-NNN: Short Title

- **Status**: Proposed | Accepted | Superseded by ADR-XXX
- **Date**: YYYY-MM-DD

## Context
What problem or constraint prompted this decision?

## Decision
What concrete approach was chosen?

## Alternatives Considered
What other options were evaluated and why were they rejected?

## Consequences
- **Positive**: ...
- **Negative / Trade-offs**: ...

## Code References
- `path/to/file.rs`
```
