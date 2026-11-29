# Project Constitution — `onvif-events-telegram`

> Fundamental architectural principles and non-negotiable invariants for human contributors and AI agents.

This Constitution defines the structural rules that keep `onvif-events-telegram` modular, resilient, and safe to evolve. Any change that intentionally relaxes or replaces an invariant below MUST be accompanied by a new Architectural Decision Record in [`docs/adrs/`](./adrs/README.md).

---

## Invariants

### 1. Pure Domain Core (`app-core`)

- **Rule**: `app-core` MUST NOT depend on infrastructure, transport, database, HTTP, Telegram, ONVIF, or ML runtime crates (`rusqlite`, `reqwest`, `teloxide`, `axum`, `onvif-rs`, `ort`, `dvrip-rs`). It contains only pure domain types, trait contracts (`app-core/src/traits/`), formatting functions, and lightweight network helpers.
- **Rationale**: Keeping the core dependency-free preserves fast compilation, clean trait-based dependency injection, and mock-friendly unit testing across all adapters.
- **Allowed Exceptions**: Optional compile-time schema derivation via `--features utoipa` (enabled by `api-http`).
- **Verification**: Inspect [`app-core/Cargo.toml`](../app-core/Cargo.toml) and ensure no infrastructure crates are added.

### 2. Shared Business Logic & Single `ApiCameraClient` Factory (`app-services`)

- **Rule**: Business workflows shared between Telegram (`onvif-events-telegram` / `telegram`) and the REST API (`api-http`) MUST live in `app-services` (`CameraService`, `MediaService`, `ConfigService`, `AuthService`). Manufacturer dispatch and caching for `ApiCameraClient` MUST exist in **one** place only: `MediaService::get_api_camera_client()`, backed by `MemoryRepository::set_api_camera_client()`.
- **Rationale**: Prevents silent drift between Telegram and HTTP behaviors (e.g., vendor flags such as `fake_utc` for `TVF-1103`) and avoids repeated ONVIF `GetDeviceInformation` round-trips.
- **Verification**: Search the workspace for `DahuaRpcApiCameraClient::new`, `HikvisionIsapiApiCameraClient::new`, and `DvrIpXmeyeApiCameraClient::new` — they MUST only be constructed in `app-services/src/media_service.rs` (see [ADR-005](./adrs/ADR-005-single-api-camera-client-factory.md)).

### 3. Secret Hygiene & No New Hardcoded Credentials

- **Rule**: Real Telegram bot tokens, user IDs, camera passwords, and JWT signing secrets MUST NEVER be committed to version control or logged in plain text. `AppConfig` and secret-bearing sub-configs (`TelegramConfig`, `AuthConfig`) MUST redact sensitive fields (`"[REDACTED]"`) in their `Debug` implementations. New hardcoded credentials are strictly forbidden.
- **Rationale**: Startup logs (`main.rs`) and diagnostics are frequently shared or persisted to `logs/`; leaked secrets compromise both cameras and Telegram/HTTP access.
- **Allowed Exceptions**: The legacy `DEFAULT_USERNAME` (`"oet1"`) / `DEFAULT_PASSWORD` (`"oet12345"`) constants in `onvif/src/onvif_rs_service_clients.rs` exist strictly as an isolated historical workaround for iCSee/XMeye cameras (`manufacturer == "H264"`) and are guarded by `is_xmeye_manufacturer()` (see [ADR-006](./adrs/ADR-006-icsee-xmeye-default-credentials-workaround.md)).
- **Verification**: Ensure `config.yaml`, `repo_store.db`, `data/`, and `logs/` remain ignored in `.gitignore`, and run `app-core` secret-redaction unit tests (`cargo test -p app-core`).

### 4. Async Runtime Resilience & Timeout Discipline

- **Rule**: No branch of the root `tokio::select!` in `onvif-events-telegram/src/main.rs` may return early on non-fatal configuration or bind conditions (e.g., `start_http_server()` uses `std::future::pending::<()>().await` when HTTP is disabled or fails to bind). Network, ONVIF, DVRIP, and FFmpeg operations MUST have explicit timeouts or bounded waits, and per-camera errors MUST stay isolated so one offline camera cannot stall polling for healthy cameras or terminate the bot.
- **Rationale**: In `tokio::select!`, any branch completing cancels every other branch and exits the process without graceful subscription cleanup.
- **Verification**: Inspect `onvif-events-telegram/src/main.rs` and verify per-camera `tokio::spawn` isolation in `detection_checker.rs` and sequential cooldowns in `manual_detection_checker.rs`.

### 5. Graceful Degradation Across Heterogeneous Camera Hardware

- **Rule**: Camera integrations MUST prefer recoverable fallbacks over hard failures when dealing with non-compliant firmware:
  - Snapshot capture in `CameraData::get_snapshot()`: `SnapshotMethod::Api` falls back automatically to `SnapshotMethod::Rtsp`.
  - Recording transcoding in `api-camera`: fast stream remux (`-c:v copy +faststart`) falls back to `libx264` re-encoding.
  - Recording search/download: Dahua retries without `Dirs: ["/mnt/sd"]`; XMeye preserves already-downloaded bytes if a segment times out.
  - ONVIF polling: `PullMessages` backs off after 3 consecutive failures (retrying every 30 polling cycles) instead of flooding cameras or logs.
- **Rationale**: Consumer IP cameras frequently violate ONVIF specs, lack mounted SD cards, or drop connections mid-stream.
- **Verification**: Review [ADR-007](./adrs/ADR-007-vendor-protocol-workarounds.md) and [`03-recordings-and-camera-apis.md`](./specs/03-recordings-and-camera-apis.md) before modifying camera adapters.

### 6. Zero-Build-Step Embedded Web SPA

- **Rule**: The Web Dashboard in `api-http/web/` MUST remain dependency-free standard HTML5, CSS3, and Vanilla JavaScript ES Modules embedded directly into the Rust binary via `rust-embed`. Do not introduce Node.js, npm, bundlers, or external build pipelines into the Cargo build or Docker image.
- **Rationale**: Keeps single-binary deployment and multi-stage `cargo-chef` Docker builds simple, fast, and deterministic (see [ADR-004](./adrs/ADR-004-shared-services-axum-jwt-and-embedded-spa.md)).
- **Verification**: Check `api-http/web/` contains only static `.html`, `.css`, and `.js` assets without `package.json`.

### 7. Structured Observability via `tracing`

- **Rule**: All runtime diagnostics MUST go through `tracing` (`info!`, `warn!`, `error!`, `debug!`). Never use `println!` or `eprintln!` in library or binary runtime code.
- **Rationale**: `main.rs` configures dual output (pretty console + daily rolling `logs/onvif-events.log.*`, capped at 30 files) filtered via `RUST_LOG`; stdout/stderr prints bypass log rotation and structured filtering.
- **Verification**: Grep workspace source directories for `println!` and `eprintln!` (allowed only in `build.rs` `cargo:` directives if needed, never in `src/`).

### 8. Continuous Verification & Config Backwards Compatibility

- **Rule**: New pure domain, service, middleware, or parser logic MUST include unit tests. The entire suite (`cargo test --workspace`, including doc-tests) MUST pass before completing changes. New configuration fields on `AppConfig` or `BotConfig` MUST use `#[serde(default)]` when backwards compatibility with existing `config.yaml` files is required, and MUST be documented in [`config.yaml.example`](../config.yaml.example).
- **Rationale**: Preserves zero-friction upgrades for existing deployments and prevents regressions across the 9-crate workspace.
- **Verification**: Run `cargo test --workspace` and `cargo clippy --workspace --all-targets`.
