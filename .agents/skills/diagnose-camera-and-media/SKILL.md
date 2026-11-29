---
name: diagnose-camera-and-media
description: >-
  Diagnostic playbook for troubleshooting camera discovery, ONVIF PullMessages
  errors, snapshot failures, YOLO zero-detection issues, recording downloads,
  FFmpeg errors, notification throttling, and Web/JWT auth problems. Use when
  investigating runtime logs, SQLite state, or camera-specific failures.
---

# Diagnose Camera and Media Issues

Use this domain-specific triage flow before modifying code when troubleshooting runtime failures in `onvif-events-telegram`.

## Quick Reference

See [Deployment & Troubleshooting](../../../docs/operations/deployment-and-troubleshooting.md) for user-facing remedies.

## Steps

1. **Inspect runtime logs (`logs/onvif-events.log.*`)**:
   - Check the latest rolling log in `logs/` for `ERROR` or `WARN` lines around the failing `camera_id` or URI.
   - To reproduce locally with verbose SOAP/HTTP/RTSP timings, run with `RUST_LOG=debug cargo run -- config.yaml`.
2. **Verify persisted camera state (`repo_store.db`)**:
   - Check `cameras` (`uri`, `address`, `snapshot_uri`, `snapshot_method`, `rtsp_uri`, `multi_channel_detection`), `camera_subscriptions`, and `settings` (`id = 1`) if SQLite overrides `config.yaml` defaults.
   - Remember `settings` row `id = 1` overrides `default_config` from `config.yaml` until `/resetconfig` or `POST /api/v1/config/reset`.
3. **Triage by symptom**:
   - **WS-Discovery returns 0 devices**: Check `get_primary_ipv4_address()` virtual-interface filtering, `netmask /32` skip warning (Docker Desktop), or missing `network_mode: host` on Linux.
   - **ONVIF PullMessages drops / backoff**: Look for `MAX_EVENT_SUBSCRIPTION_RECOVERY_ATTEMPTS` (3 retries → 30-cycle backoff) and `set_fix_time_gap` clock-skew warnings (>60 s drift).
   - **Snapshot fails or returns wrong credentials**: Check `SnapshotMethod::Api` → `Rtsp` fallback logs, `MAX_SNAPSHOT_URI_RECOVERY_ATTEMPTS` (`oet1`/`oet12345` only on `"H264"`), and `ffmpeg` availability in `PATH`.
   - **YOLO detects nothing**: Verify `detector.enable` (for ONVIF) or `manual_detection.enable`, `min_confidence`, and confirm `detector.types` is **non-empty** (empty `types` returns 0 detections in `UltralyticsDetector::detect`).
   - **Missing notifications despite detections**: Check `between_seconds` throttle logs (`skipping notification of camera ...`) and chat subscription in `camera_subscriptions`.
   - **Recording download/conversion fails or wrong clip**: Verify `DeviceInfo.manufacturer` mapping in `MediaService::get_api_camera_client()`, Hikvision `TVF-1103` `fake_utc`, Dahua `Dirs` fallback, XMeye `clamp_end - 1s`, `Local → Utc` query parsing, and `ffmpeg`/`ffprobe` in `PATH`.
   - **Web SPA / Swagger 401 or blank state**: Inspect `http.auth.enabled`, JWT expiration, `Bearer` / cookie / `?token=` extraction in `api-http/src/auth_middleware.rs`, and `/api/v1/auth/me` response.

## Validation

Confirm the root cause against logs or a targeted unit test before applying a fix, then run `cargo test --workspace`.
