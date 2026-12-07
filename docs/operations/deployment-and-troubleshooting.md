# Deployment & Troubleshooting Guide

Practical setup, build, container deployment, and diagnostic steps for `onvif-events-telegram`.

---

## 1. Prerequisites

| Dependency | Purpose | Notes |
|------------|---------|-------|
| **Rust toolchain** | Build & test workspace | Supports Rust 2024 edition (`rust:1.89` in `Dockerfile`) |
| **ONNX Runtime 1.28.0** | YOLO11n inference (`ort` dynamic load) | Included per-OS in `ultralytics-runtime/{windows,linux,macos}/`; copied automatically at build time by `onvif-events-telegram/build.rs` |
| **YOLO model (`models/yolo11n.onnx`)** | Object detection weights | Exportable via `ultralytics` CLI if missing (see below) |
| **`ffmpeg` & `ffprobe`** | RTSP snapshots, recording transcoding, >49 MB MP4 splitting | Must be available in `PATH` (or alongside the executable on Windows). Use a **GPL** build with `libx264` for HEVC/fallback transcoding |

### Exporting `yolo11n.onnx` (if not already in `models/`)

```bash
pip install -U ultralytics
yolo predict model=yolo11n.pt source=https://ultralytics.com/images/bus.jpg
yolo export model=yolo11n.pt format=onnx
```

Place the exported `yolo11n.onnx` file under `./models/yolo11n.onnx`.

---

## 2. Running Locally

1. Copy the template config and fill in your Telegram bot token, permitted chat IDs, and strong HTTP auth credentials:
   ```bash
   cp config.yaml.example config.yaml
   ```
2. Install a **GPL** build of `ffmpeg` (with `libx264` support; on Windows: `winget install BtbN.FFmpeg.GPL` or `winget install Gyan.FFmpeg`). If running as a Windows service (e.g. via NSSM), ensure `ffmpeg.exe` and `ffprobe.exe` are on the **System** `PATH` (or placed next to `onvif-events-telegram.exe`), because `winget` defaults to the user `PATH`.
3. Start the service:
   ```bash
   cargo run -- config.yaml
   ```
4. With HTTP enabled (`http.enabled: true`, default port `8080`):
   - **Web Dashboard**: `http://localhost:8080/`
   - **Swagger UI**: `http://localhost:8080/swagger-ui`
   - **OpenAPI JSON**: `http://localhost:8080/api-docs/openapi.json`

### Windows Stack Size Note

`.cargo/config.toml` sets an 8 MB thread stack (`/STACK:8000000` for MSVC and `--stack,8000000` for GNU) to prevent stack overflows during deep ONVIF/TLS/YOLO initialization on Windows.

---

## 3. Docker & Docker Compose

`Dockerfile` uses a multi-stage `cargo-chef` build (`rust:1.89-slim-bookworm` → `debian:bookworm-slim`) and configures:
- `ORT_DYLIB_PATH=/app/libonnxruntime.so` and `LD_LIBRARY_PATH=/app`
- `ffmpeg` installed via `apt`
- `TZ=Europe/Madrid` (override at runtime via environment variable in Compose if needed)
- `EXPOSE 3702/udp`

`docker-compose.yaml` runs with `network_mode: host` (Linux) so multicast WS-Discovery (`239.255.255.250:3702/UDP`) reaches cameras on the LAN, and mounts:
- `./config.yaml:/app/config.yaml:ro`
- `./data/repo_store.db:/app/repo_store.db`
- `./data/logs:/app/logs`

```bash
mkdir -p data/logs
touch data/repo_store.db
docker compose up -d --build
```

> [!NOTE]
> `stop_signal: SIGTERM` and `stop_grace_period: 5s` allow `shutdown_signal()` to call `close_subscriptions()` before exiting.

---

## 4. Logging & Diagnostics

Set `RUST_LOG` to adjust verbosity (defaults to `info`):

```bash
RUST_LOG=debug cargo run -- config.yaml
```

Logs are written both to stdout and to `./logs/onvif-events.log.YYYY-MM-DD` (daily rotation, up to 30 retained files).

---

## 5. Common Troubleshooting

| Symptom | Cause | Resolution |
|---------|-------|------------|
| **WS-Discovery finds 0 cameras in Docker Desktop (Windows/macOS)** | Docker Desktop VM NATs UDP multicast and exposes a `/32` interface (`255.255.255.255`), where unicast fallback is intentionally skipped | Add cameras manually with `/addcamera <uri> [user] [pass]` or via Web Dashboard `"Add Camera"`, or deploy on a Linux host with `network_mode: host`. |
| **ONVIF snapshot fails auth on iCSee/XMeye (`H264`) camera** | Firmware returns an HTTP snapshot URI with invalid default credentials | Run `/fixsnapshot <id>` (or `POST /api/v1/cameras/{id}/fix-snapshot-uri`), or switch to RTSP snapshots (`/configsnapshot <id> rtsp`). |
| **Event timestamps are off by whole hours** | Camera ONVIF clock reports local time as UTC | `correct_fixed_offset_bug()` adjusts whole-hour offsets (±5 min tolerance); verify camera NTP/timezone settings if drift is non-integer. |
| **Hikvision/TVT (`TVF-1103`) recordings appear shifted by timezone** | Model labels local timestamps with `Z` | Handled automatically when `device_info.model` contains `"TVF-1103"` (`fake_utc = true`). |
| **Dahua `find_recordings` fails with `interface not found!`** | Camera has no `/mnt/sd` mounted | Automatic fallback retries without `Dirs`. |
| **XMeye DVRIP download hangs or streams live video** | Segment end coincides with live stream edge | Handled via `clamp_end - 1s` and `30s` per-segment timeout; partial downloads are preserved when possible. |
| **`cannot execute ffmpeg` / `ffprobe` error** | `ffmpeg` or `ffprobe` missing from `PATH` | Install FFmpeg and verify `ffmpeg -version` and `ffprobe -version` work in the service environment. |
| **`Unknown encoder 'libx264'` / `Encoder not found` during playback or download** | An LGPL FFmpeg build (e.g. `BtbN.FFmpeg.LGPL`) was installed with `--disable-libx264` | `api-camera` automatically falls back to `h264_mf` / `libopenh264` if compiled in, but installing a GPL build (`winget install BtbN.FFmpeg.GPL` or `Gyan.FFmpeg`) is recommended. When running under NSSM, place `ffmpeg.exe`/`ffprobe.exe` in the System `PATH` (or alongside the binary) and restart the service. |
| **YOLO returns 0 detections on every image** | `detector.types` is empty (`[]`) or `min_confidence` is too high | Configure at least one COCO class in `config.yaml` (`default_config.detector.types`) or via Web/Telegram (`/configdetectortypes person,car`). |
| **ONNX Runtime library failed to load** | Missing `onnxruntime.dll` / `libonnxruntime.so` next to binary or wrong `ORT_DYLIB_PATH` | Rebuild via `cargo build` (triggers `build.rs` copy) or verify `ORT_DYLIB_PATH` in Docker. |
