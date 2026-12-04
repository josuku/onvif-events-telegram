# Documentation Index — `onvif-events-telegram`

Central index of architectural invariants, module specifications, design decisions, operational guides, and agent instructions.

---

## By Audience

| Audience | Start Here | Purpose |
|----------|------------|---------|
| **End Users** | [README.md](../README.md) · [Telegram Bot Spec](./specs/04-telegram-bot.md) · [Web Dashboard Spec](./specs/06-web-dashboard.md) | Bot commands, recording downloads, and Web UI usage |
| **Operators / DevOps** | [Deployment & Troubleshooting](./operations/deployment-and-troubleshooting.md) · [Configuration & Persistence](./specs/07-configuration-and-persistence.md) | `config.yaml`, Docker Compose, ONNX Runtime, FFmpeg, and diagnostics |
| **Developers** | [CONSTITUTION.md](./CONSTITUTION.md) · [ARCHITECTURE.md](./ARCHITECTURE.md) · [ADRs](./adrs/README.md) · [Specs](./specs/01-onvif-discovery-and-events.md) | Invariants, crate layout, protocols, and design rationale |
| **AI Coding Agents** | [AGENTS.md](../AGENTS.md) · [CONSTITUTION.md](./CONSTITUTION.md) · [MEMORY.md](../MEMORY.md) | Workspace rules, testing commands, living state, and [skills](../.agents/skills/verify-workspace/SKILL.md) |

---

## Core Documents

- [Project Constitution](./CONSTITUTION.md) — Non-negotiable architectural invariants and verification rules.
- [System Architecture](./ARCHITECTURE.md) — 9-crate workspace, dependency graph, 6 traits, 6-branch `tokio::select!`, data flows, and SQLite schema.
- [Domain Glossary](./GLOSSARY.md) — Canonical Ubiquitous Language across domain, protocols, streaming, and persistence.
- [Architectural Decision Records (ADRs)](./adrs/README.md) — Historical context and trade-offs behind key technical choices (`ADR-001` through `ADR-011`).

## Functional Specifications (`docs/specs/`)

| Spec | Scope |
|------|-------|
| [01 — ONVIF Discovery & Events](./specs/01-onvif-discovery-and-events.md) | WS-Discovery, PullPoint polling, backoff/recovery, auto-renewal, snapshots & multi-channel RTSP |
| [02 — YOLO11n Object Detection](./specs/02-yolo-object-detection.md) | Offline ONNX Runtime inference, COCO classes, `/detect`, and background `manual_detection` |
| [03 — Recordings & Camera APIs](./specs/03-recordings-and-camera-apis.md) | `ApiCameraClient`, `MediaService` factory/cache, Dahua RPC2, Hikvision ISAPI, XMeye DVRIP & FFmpeg |
| [04 — Telegram Bot & Notifications](./specs/04-telegram-bot.md) | 30 commands, flexible date parser, inline pagination/downloads, throttling & daily reports |
| [05 — REST API & JWT Auth](./specs/05-rest-api-and-auth.md) | Axum router, Swagger UI, HS256 JWT middleware, and 23 `/api/v1/*` endpoints |
| [06 — Embedded Web Dashboard](./specs/06-web-dashboard.md) | `rust-embed` Vanilla JS SPA, 4 tabs, Canvas 2D YOLO overlays & feature parity |
| [07 — Configuration & Persistence](./specs/07-configuration-and-persistence.md) | `config.yaml` schema, secret redaction, SQLite `DbStore` precedence & daily log rotation |
| [08 — Live RTSP Web Streaming *(Planned)*](./specs/08-live-streaming.md) | Multiplexed binary WebSocket (`/api/v1/stream/ws`), `grid`/`hd` FFmpeg fan-out, modal `Live YOLO` & auto-pause |
| [09 — Recording Playback & Clipping *(Planned)*](./specs/09-recording-playback-and-clipping.md) | 24h day timeline, hybrid windowed H.264 MP4 playback (`206` Range), bounded disk cache, hybrid fullscreen HUD & single-segment clipping |

## Operations & Workspace Skills

- [Deployment & Troubleshooting Guide](./operations/deployment-and-troubleshooting.md) — Local builds, Windows stack config, Docker Compose (`network_mode: host`), and common camera/media fixes.
- **Workspace Skills (`.agents/skills/`)**:
  - [`add-feature-vertical`](../.agents/skills/add-feature-vertical/SKILL.md) — End-to-end feature workflow across core, services, Telegram, REST, and Web SPA.
  - [`camera-protocol-integration`](../.agents/skills/camera-protocol-integration/SKILL.md) — Adding or extending camera protocols and vendor workarounds.
  - [`diagnose-camera-and-media`](../.agents/skills/diagnose-camera-and-media/SKILL.md) — Structured diagnostics for ONVIF, vendor APIs, FFmpeg, YOLO, and auth.
  - [`verify-workspace`](../.agents/skills/verify-workspace/SKILL.md) — Standard test, clippy, secret-hygiene, and doc-sync verification checklist.
