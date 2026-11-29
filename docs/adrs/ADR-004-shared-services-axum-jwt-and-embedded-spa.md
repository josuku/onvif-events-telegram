# ADR-004: Shared `app-services`, Axum REST API with JWT, and Embedded Web SPA

- **Status**: Accepted
- **Date**: 2026-11-23 (updated 2026-11-29)

## Context

Managing cameras, tuning YOLO confidence/classes, inspecting live snapshots with bounding boxes, and browsing/downloading recordings solely through Telegram slash commands becomes cumbersome on desktop and mobile. Exposing a Web UI and REST API required reusing existing business logic without introducing a separate Node.js frontend build or duplicating logic out of `AppCommandProcessor`.

## Decision

1. Extract shared camera, media, config, and auth workflows into a dedicated `app-services` crate (`CameraService`, `MediaService`, `ConfigService`, `AuthService`).
2. Add `api-http` built on Axum `0.8`, `utoipa` OpenAPI + `utoipa-swagger-ui`, and HS256 JWT authentication (`auth_middleware` accepting `Authorization: Bearer`, `token`/`auth_token` cookies, and `?token=` query parameters).
3. Embed a dependency-free Vanilla JS ES Modules + CSS3 + HTML5 SPA (`api-http/web/`) directly into the Rust binary using `rust-embed`.

## Alternatives Considered

- **Separate React/Vite/Node.js frontend**: Adds a Node toolchain, bundler maintenance, CORS/reverse-proxy complexity, and slower Docker builds.
- **Server-side HTML templates (Askama/Tera)**: Less ergonomic for interactive Canvas 2D YOLO bounding-box overlays, live threshold sliders, and client-side state.

## Consequences

- **Positive**: Single binary and single container port serve Telegram automation, REST API, interactive Swagger UI, and responsive Web Dashboard without any frontend build step.
- **Negative / Trade-offs**: Storing JWTs in `localStorage` and passing `?token=` on `<img>` / `<a download>` links carries XSS/URL-logging trade-offs (tracked as open security debt), and some Telegram-only commands (`/setzoom`, `/reboot`, `/subscribe`) are not yet exposed via REST/SPA.

## Code References

- `app-services/src/`
- `api-http/src/lib.rs`
- `api-http/src/auth_middleware.rs`
- `api-http/web/index.html`
- `api-http/web/js/`
