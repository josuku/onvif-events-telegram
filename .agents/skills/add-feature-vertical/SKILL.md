---
name: add-feature-vertical
description: >-
  Guides end-to-end implementation of a new feature, Telegram bot command, REST
  API endpoint, or BotConfig setting across the 9-crate workspace. Use when
  adding user-facing functionality that spans domain models, persistence,
  app-services, Telegram, REST/OpenAPI, or the embedded Web SPA.
---

# Add Feature Vertical

Follow this vertical slice checklist to keep Telegram, REST API, OpenAPI, persistence, and the embedded Web SPA synchronized without violating [CONSTITUTION.md](../../../docs/CONSTITUTION.md).

## Steps

1. **Read relevant specs first**:
   - Config/persistence changes: [07-configuration-and-persistence.md](../../../docs/specs/07-configuration-and-persistence.md)
   - Telegram commands: [04-telegram-bot.md](../../../docs/specs/04-telegram-bot.md)
   - REST / SPA changes: [05-rest-api-and-auth.md](../../../docs/specs/05-rest-api-and-auth.md) and [06-web-dashboard.md](../../../docs/specs/06-web-dashboard.md)
2. **Domain & traits (`app-core`)**:
   - Add domain structs/enums or trait methods (`CommandProcessor`, `OnvifCameraClient`, `ApiCameraClient`) in `app-core/src/`.
   - Keep `app-core` free of infrastructure crates; use `#[cfg_attr(feature = "utoipa", derive(utoipa::ToSchema))]` if exposed in OpenAPI.
   - Add `#[serde(default)]` to new `AppConfig`/`BotConfig` fields and update `config.yaml.example`.
3. **Persistence (`repository`)** (if durable state is needed):
   - Add columns to `DbStore::create_tables()` plus idempotent `ALTER TABLE` migrations in `repository/src/db_store.rs`.
   - Expose async methods on `MemoryRepository` in `repository/src/memory_repository.rs`.
4. **Business logic (`app-services`)**:
   - Implement shared logic in `CameraService`, `MediaService`, `ConfigService`, or `AuthService`.
   - Never duplicate vendor client instantiation outside `MediaService::get_api_camera_client()`.
5. **Telegram (`telegram` + `onvif-events-telegram`)** (if applicable):
   - Add variant to `BotCommand` and update `help_text()` + `process_command()` in `telegram/src/telegram_bot.rs`.
   - Implement the `CommandProcessor` method in `onvif-events-telegram/src/app_command_processor.rs`, delegating to `app-services`.
6. **REST API & Web SPA (`api-http`)** (if applicable):
   - Add request/response DTOs (`ToSchema`) in `api-http/src/dto.rs`.
   - Implement handler with `#[utoipa::path(...)]` in `api-http/src/routes/`.
   - Register the route in `create_router()` AND register the path + schemas in `ApiDoc` inside `api-http/src/lib.rs`.
   - Update `api-http/web/js/api.js` and the corresponding component/HTML without adding external npm/bundler steps.
7. **Tests & docs**:
   - Add unit tests for pure domain, parsing, service, or middleware logic.
   - Update affected specs in `docs/specs/` and `MEMORY.md` if architecture/debt changed.

## Validation

Run `cargo test --workspace` and `cargo clippy --workspace --all-targets`.
