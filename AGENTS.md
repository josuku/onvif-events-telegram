# Onvif Events Telegram — Agent Rules

## Project Overview

Rust service receiving ONVIF camera detection events (`Motion`, `Tamper`) and sending throttled snapshot alerts to Telegram. Includes offline YOLO11n object detection (ONNX Runtime), proprietary camera recording/control APIs, an Axum REST API (OpenAPI/Swagger UI + JWT), and an embedded Web SPA (`api-http/web/`).

## Documentation Map

Read these references before making structural changes:

- **Invariants**: [`docs/CONSTITUTION.md`](./docs/CONSTITUTION.md) — non-negotiable architectural and safety rules.
- **Architecture**: [`docs/ARCHITECTURE.md`](./docs/ARCHITECTURE.md) — 9-crate layout, 6 traits, 6-branch `tokio::select!`, and data flows.
- **Specs & ADRs**: [`docs/README.md`](./docs/README.md), [`docs/specs/`](./docs/specs/01-onvif-discovery-and-events.md), and [`docs/adrs/README.md`](./docs/adrs/README.md).
- **Living State**: [`MEMORY.md`](./MEMORY.md) — quick facts, protocol matrix, open debt, and lessons learned.
- **Workspace Skills**: `.agents/skills/` (`add-feature-vertical`, `camera-protocol-integration`, `diagnose-camera-and-media`, `verify-workspace`).

## Workspace Layout (9 Crates)

| Crate | Edition | Responsibility |
|-------|---------|----------------|
| `app-core` | 2024 | Pure domain models, 6 traits, `EventBus`, and helpers (no infra deps; optional `utoipa` feature). |
| `app-services` | 2024 | Shared business services (`CameraService`, `MediaService`, `ConfigService`, `AuthService`) and single `ApiCameraClient` factory. |
| `api-camera` | 2024 | Proprietary camera clients (Dahua RPC2, Hikvision/Interlogix/TVT ISAPI, XMeye DVRIP) and FFmpeg utilities. |
| `api-http` | 2024 | Axum REST API, `utoipa` OpenAPI/Swagger UI, JWT middleware, and embedded SPA (`rust-embed`). |
| `onvif` | 2021 | ONVIF SOAP WS clients (`onvif-rs`) and WS-Discovery (`OnvifDiscoveryClient`). |
| `telegram` | 2021 | Telegram bot (`teloxide`) and throttled `TelegramNotifier`. |
| `repository` | 2024 | `MemoryRepository` (`tokio::sync::Mutex`) backed by SQLite `DbStore` (`std::sync::Mutex`). |
| `ultralytics-detector` | 2024 | Offline YOLO11n detection via ONNX Runtime (`ort` + `ultralytics-inference`). |
| `onvif-events-telegram` | 2021 | Main binary: logging, config, DI wiring, polling/manual loops, subscription manager, `AppCommandProcessor`. |

## Coding & Architecture Guidelines

### Rust Style

- Use **Rust edition 2024** for new crates (`app-core`, `app-services`, `api-camera`, `api-http`, `repository`, `ultralytics-detector`); legacy crates (`onvif`, `telegram`, `onvif-events-telegram`) use 2021.
- Prefer `anyhow::Result` in application/service layers and `thiserror` for typed domain/service errors.
- Use `async_trait` for async traits (`ObjectDetector::detect` is synchronous with `&mut self`) and `Arc<dyn Trait>` to share across tasks.
- Log exclusively via `tracing` (`info!`, `warn!`, `error!`, `debug!`). Never use `println!` or `eprintln!` in runtime code.

### Architecture Rules

- **Keep `app-core` pure**: never add infrastructure dependencies to `app-core` (only optional `utoipa`).
- **Centralize shared logic in `app-services`**: never duplicate business logic or `ApiCameraClient` instantiation in `AppCommandProcessor` or route handlers — use `MediaService::get_api_camera_client()`.
- **HTTP & Web (`api-http`)**: place handlers in `api-http/src/routes/`, DTOs in `api-http/src/dto.rs`, register routes in `create_router` and paths/schemas in `ApiDoc` (`api-http/src/lib.rs`). Keep `api-http/web/` as dependency-free HTML5 + CSS3 + ES Modules without an external build step.
- **Adding Bot Commands**:
  1. Add variant to `BotCommand` in `telegram/src/telegram_bot.rs`.
  2. Add method to `CommandProcessor` in `app-core/src/traits/command_processor.rs`.
  3. Implement in `onvif-events-telegram/src/app_command_processor.rs` delegating business logic to `app-services`.
  4. Wire in `process_command` in `telegram_bot.rs` (and expose via `api-http` if applicable).

## Testing

- Run the full suite (unit tests + doc-tests): `cargo test --workspace`.
- Currently **27 unit tests** across 6 files (`app-core/src/domain/config.rs`, `app-services/src/auth_service.rs`, `api-http/src/auth_middleware.rs`, `api-http/src/routes/media_routes.rs`, `api-camera/src/hikvision_isapi_client.rs`, `telegram/src/telegram_bot.rs`).
- Add unit tests for any new pure domain, service, middleware, or parsing logic using `app-core` traits for mocks.

## Configuration, Build & Safety

- **Config**: `config.yaml` (`serde_yaml`) maps `telegram`, `http` (`http.auth`), and `default_config` (`AppConfig.bot_config`). Use `#[serde(default)]` for backwards-compatible additions and update `config.yaml.example`. Configure log verbosity via `RUST_LOG` (default `info`).
- **Build & Runtime**: On Windows, `.cargo/config.toml` sets an 8 MB stack (`/STACK:8000000` / `--stack,8000000`). `build.rs` copies ONNX Runtime 1.28.0 libs from `ultralytics-runtime/`. `ffmpeg` and `ffprobe` must be in `PATH`. HTTP listens on `0.0.0.0:8080` by default (`/` SPA, `/swagger-ui`).
- **Secrets**: Never commit tokens, passwords, JWT secrets, or chat IDs; never log unredacted `AppConfig` or credentials; do not hardcode new credentials (legacy `oet1`/`oet12345` in `onvif/src/onvif_rs_service_clients.rs` is strictly restricted to iCSee/XMeye `"H264"` cameras per [ADR-006](./docs/adrs/ADR-006-icsee-xmeye-default-credentials-workaround.md)). Never commit `config.yaml`, `repo_store.db`, `data/`, or `logs/`.

## Language

- Code, comments, Telegram messages, and repository documentation (`README.md`, `AGENTS.md`, `MEMORY.md`, `docs/`, `.agents/skills/`) MUST be written in **English**.
- Conversation with the developer (chat, commits, PRs) may be in Spanish or English as preferred.

## Agent skills

### Issue tracker

Issues and specs are tracked as local markdown files under `.scratch/<feature-slug>/`. See `docs/agents/issue-tracker.md`.

### Domain docs

Single-context layout (`docs/GLOSSARY.md` and `docs/adrs/`). See `docs/agents/domain.md`.
