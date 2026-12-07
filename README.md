# Onvif Events Telegram

A Rust service that receives ONVIF detection events (`Motion`, `Tamper`) from IP cameras, filters snapshots offline using **YOLO11n** (ONNX Runtime), sends throttled notifications with snapshots and recording download buttons to **Telegram**, and exposes an **Axum REST API** (with OpenAPI/Swagger UI and JWT auth) plus an embedded **Web Dashboard SPA**.

It supports ONVIF WS-Discovery & PullPoint events across standard ONVIF cameras alongside proprietary recording, zoom, and reboot APIs for **Dahua (RPC2)**, **Hikvision / Interlogix / TVT (ISAPI)**, and **XMeye / iCSee (DVRIP)**.

---

## Key Features

- **ONVIF Event Monitoring**: WS-Discovery (multicast with unicast fallback), `PullMessages` polling with adaptive backoff, error/recovery alerts, automatic subscription renewal, and multi-channel RTSP scanning.
- **Offline Object Detection**: Local YOLO11n inference (`ultralytics-detector` + ONNX Runtime 1.28.0) on event snapshots, on-demand checks (`/detect` / `POST /api/v1/cameras/{id}/detect`), and sequential background scanning (`manual_detection`).
- **Telegram Bot (30 commands)**: Camera management, live snapshots, YOLO configuration, paginated recording lists (`today`, `yesterday`, `last monday`, `30m ago`, ISO8601), inline MP4 downloads (auto-split above 49 MB), and daily summary reports.
- **REST API & Swagger UI**: 23 `/api/v1/*` endpoints protected by HS256 JWT authentication (Bearer header, `HttpOnly` cookie, or `?token=`), with interactive docs at `/swagger-ui`.
- **Embedded Web Dashboard**: Zero-build-step Vanilla JS SPA served directly from the binary (`rust-embed`), featuring camera cards, live snapshot & Canvas 2D YOLO bounding-box overlays, recording browser/downloader, and detector/polling configuration.

---

## Prerequisites

- **Rust toolchain** (supports Rust 2024 edition; `rust:1.89` used in `Dockerfile`)
- **ONNX Runtime 1.28.0**: Pre-bundled per platform under [`ultralytics-runtime/`](./ultralytics-runtime/README.md) and copied automatically at build time by `onvif-events-telegram/build.rs`
- **YOLO11n ONNX model**: Expected at `./models/yolo11n.onnx`
- **FFmpeg & FFprobe**: Required in `PATH` for RTSP snapshots, `.dav`/`.h265x` to `.mp4` transcoding, and splitting clips larger than 49 MB

---

## Quickstart

### 1. Local Run

1. Create your runtime configuration from the template:
   ```bash
   cp config.yaml.example config.yaml
   ```
   Configure `telegram.bot_token`, `telegram.user_ids`, and `http.auth` credentials/JWT secret.
2. Ensure a **GPL** build of `ffmpeg` (with `libx264` for HEVC/fallback transcoding) and `ffprobe` are installed (e.g. on Windows: `winget install BtbN.FFmpeg.GPL` or `winget install Gyan.FFmpeg`).
3. Run the service:
   ```bash
   cargo run -- config.yaml
   ```
4. Open the Web Dashboard at `http://localhost:8080/` or Swagger UI at `http://localhost:8080/swagger-ui`.

### 2. Docker Compose (Linux)

```bash
mkdir -p data/logs
touch data/repo_store.db
docker compose up -d --build
```

`docker-compose.yaml` uses `network_mode: host` so ONVIF WS-Discovery multicast (`239.255.255.250:3702/UDP`) works directly on your LAN. See [Deployment & Troubleshooting](./docs/operations/deployment-and-troubleshooting.md) for Windows/Docker Desktop notes.

### 3. Running Tests

```bash
cargo test --workspace
```

---

## Documentation

Browse the full documentation index in [`docs/README.md`](./docs/README.md):

- [Project Constitution](./docs/CONSTITUTION.md) — Core invariants and engineering rules
- [System Architecture](./docs/ARCHITECTURE.md) — 9-crate workspace, traits, concurrency, flows, and SQLite schema
- [Functional Specifications](./docs/specs/01-onvif-discovery-and-events.md) — ONVIF, YOLO, Camera APIs, Telegram Bot, REST API, Web SPA, and Config
- [Architectural Decision Records](./docs/adrs/README.md) — Why key design and protocol choices were made
- [Deployment & Troubleshooting](./docs/operations/deployment-and-troubleshooting.md) — Setup, Docker, logs, and camera quirks
- [Agent Instructions (`AGENTS.md`)](./AGENTS.md) · [Project Memory (`MEMORY.md`)](./MEMORY.md)

---

## Roadmap / Open TODOs

- [ ] Query and expose available ONVIF services
- [ ] Alternative ONVIF client implementation (`oxvif`)
- [ ] Direct `ort` detection implementation (without `ultralytics-inference`)
- [ ] `getvideo` command (camera + duration)
- [ ] Persist detection history in PostgreSQL + snapshot image archive with cleanup
- [ ] Web UI search for archived detections by date, camera, or object class
