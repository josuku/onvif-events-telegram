# ADR-008: Docker `cargo-chef` Multi-Stage Build and `network_mode: host`

- **Status**: Accepted
- **Date**: 2024–2026 (retroactively documented 2026-11-29)

## Context

Compiling the 9-crate workspace (including `teloxide`, `axum`, `rusqlite`, `ort`, and `onvif-rs`) from scratch on every source edit takes several minutes in Docker. Additionally, ONVIF WS-Discovery uses UDP multicast (`239.255.255.250:3702`), which does not traverse Docker's default bridge NAT network reliably to reach LAN cameras.

## Decision

1. Use a multi-stage `Dockerfile` powered by `cargo-chef` (`rust:1.89-slim-bookworm`) to cache external crate builds separately from workspace source edits, outputting a minimal `debian:bookworm-slim` runtime image containing only the release binary, `libonnxruntime.so`, `models/`, `config.yaml.example`, and `ffmpeg`.
2. Configure `docker-compose.yaml` with `network_mode: host`, `stop_signal: SIGTERM` (`stop_grace_period: 5s`), and persistent mounts for `config.yaml`, `data/repo_store.db`, and `data/logs`.

## Alternatives Considered

- **Standard single-stage `cargo build --release` Dockerfile**: Recompiles all dependencies on every code change and ships Rust toolchains in the runtime image.
- **Bridge networking with port mappings**: Exposes HTTP port `8080`, but breaks multicast UDP WS-Discovery responses from cameras on the LAN.

## Consequences

- **Positive**: Fast incremental Docker rebuilds; small Debian runtime image; reliable LAN WS-Discovery on Linux hosts.
- **Negative / Trade-offs**: `network_mode: host` multicast discovery is Linux-specific (Docker Desktop on Windows/macOS runs in a VM and hits the `/32` netmask limitation handled in `onvif_rs_discovery_client.rs`); `Dockerfile` also sets `TZ=Europe/Madrid` by default.

## Code References

- `Dockerfile`
- `docker-compose.yaml`
- `onvif/src/onvif_rs_discovery_client.rs`
