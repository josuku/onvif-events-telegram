# Spec 05 — REST API, OpenAPI & JWT Authentication

## Purpose

Expose camera management, live snapshots, on-demand YOLO detection, recording queries/downloads, and runtime configuration over HTTP/JSON with interactive OpenAPI documentation and JWT protection.

## Actors & Interfaces

- **Crate**: `api-http` (`src/lib.rs`, `src/auth_middleware.rs`, `src/dto.rs`, `src/state.rs`, `src/routes/*.rs`)
- **Backing Services**: `app-services` (`AuthService`, `CameraService`, `MediaService`, `ConfigService`)
- **OpenAPI / Swagger UI**: `/swagger-ui`, `/api-docs/openapi.json` (`utoipa` + `utoipa-swagger-ui`)

## Behavior & Business Rules

### 1. Authentication & Middleware (`auth_middleware.rs`)

- Controlled by `http.auth.enabled` in `config.yaml`:
  - **Enabled (`true`)**: Every route in `protected_routes` (including `/api/v1/*`, `/swagger-ui`, and `/api-docs/openapi.json`) requires a valid HS256 JWT. Only `POST /api/v1/auth/login` and static SPA assets (`fallback`) are public.
  - **Disabled (`false`)**: `auth_middleware` passes requests through without a token. `GET /api/v1/auth/me` accepts `Option<Extension<AuthClaims>>` and returns `200 OK` with `{ "username": "anonymous", "expires_at": 0 }`.
- **Token Extraction Precedence**:
  1. `Authorization: Bearer <token>` (case-insensitive prefix `"Bearer "` or `"bearer "`)
  2. `Cookie` header matching `token=<jwt>` or `auth_token=<jwt>`
  3. Query string parameter `?token=<jwt>`
- **Login Cookie**: `POST /api/v1/auth/login` returns `LoginResponse` JSON (`token`, `token_type: "Bearer"`, `expires_in` seconds) and sets `Set-Cookie: token=<jwt>; HttpOnly; Path=/; SameSite=Lax; Max-Age=<expires_in>`. `POST /api/v1/auth/logout` clears `token` with `Max-Age=0`.

### 2. Endpoint Catalog (23 Endpoints under `/api/v1/*`)

#### Auth (`tag = "Auth"`)

| Method | Path | Auth | Description / Response |
|--------|------|------|------------------------|
| `POST` | `/api/v1/auth/login` | Public | Validates `LoginRequest`; `200` `LoginResponse` or `401` `AuthErrorResponse` |
| `POST` | `/api/v1/auth/logout` | Protected | Clears `token` cookie; `200` `GenericMessageResponse` |
| `GET` | `/api/v1/auth/me` | Protected | Returns `CurrentUserResponse` (`username`, `expires_at`), or `anonymous`/`0` when auth disabled |

#### Cameras (`tag = "Cameras"`)

| Method | Path | Request / Params | Response |
|--------|------|------------------|----------|
| `GET` | `/api/v1/cameras` | — | `200` `Vec<CameraResponse>` |
| `POST` | `/api/v1/cameras` | `AddCameraRequest` (`uri`, `username`, `password`) | `201` / `400` `GenericMessageResponse` |
| `GET` | `/api/v1/cameras/{id}` | Path `id: i64` | `200` `CameraResponse` (direct lookup via `get_camera_dto`) or `404` |
| `DELETE` | `/api/v1/cameras/{id}` | Path `id: i64` | `200` / `400` `GenericMessageResponse` |
| `PUT` | `/api/v1/cameras/{id}/name` | `SetCameraNameRequest` (`name`) | `200` / `400` `GenericMessageResponse` |
| `PUT` | `/api/v1/cameras/{id}/credentials` | `SetCredentialsRequest` (`username`, `password`) | `200` / `400` `GenericMessageResponse` |
| `PUT` | `/api/v1/cameras/{id}/snapshot-method` | `SetSnapshotMethodRequest` (`"api"` \| `"rtsp"`) | `200` / `400` `GenericMessageResponse` |
| `PUT` | `/api/v1/cameras/{id}/multi-channel-detection` | `SetMultiChannelDetectionRequest` (`enable`) | `200` / `400` `GenericMessageResponse` |
| `POST` | `/api/v1/cameras/{id}/fix-snapshot-uri` | Path `id: i64` | `200` / `400` `GenericMessageResponse` |

#### Media & Recordings (`tag = "Media"`)

| Method | Path | Params / Query | Response |
|--------|------|----------------|----------|
| `GET` | `/api/v1/cameras/{id}/snapshot` | Path `id: i64` | `200` `image/jpeg` bytes or `404` |
| `POST` | `/api/v1/cameras/{id}/detect` | Path `id: i64` | `200` `DetectionResponse` (`camera_id`, `camera_name`, `objects`, `snapshot_base64`) or `400` |
| `GET` | `/api/v1/cameras/{id}/recordings/summary` | Query `days: Option<i64>` (default `7`) | `200` `RecordingSummary` or `404` |
| `GET` | `/api/v1/cameras/{id}/recordings` | Query `date: Option<String>`, `clip_seconds: Option<u64>` | `200` `Vec<Recording>` or `404` |
| `GET` | `/api/v1/cameras/{id}/recordings/download` | Query `date: Option<String>`, `clip_seconds: Option<u64>` | `200` `video/mp4` (`Content-Disposition: attachment`) or `404` / `500` |

#### Configuration (`tag = "Config"`)

| Method | Path | Request Body | Response |
|--------|------|--------------|----------|
| `GET` | `/api/v1/config` | — | `200` `BotConfig` |
| `POST` | `/api/v1/config/reset` | — | `200` `BotConfig` |
| `GET` | `/api/v1/config/detector-types` | — | `200` `Vec<ObjectClass>` |
| `PATCH` | `/api/v1/config/detector` | `UpdateDetectorConfigRequest` (`enable?`, `min_confidence?`, `types?`) | `200` / `400` `GenericMessageResponse` |
| `PATCH` | `/api/v1/config/manual-detection` | `UpdateManualDetectionConfigRequest` (`enable`, `interval_seconds?`, `types?`) | `200` / `400` `GenericMessageResponse` |
| `PATCH` | `/api/v1/config/polling` | `UpdatePollingConfigRequest` (`polling_seconds?`, `between_seconds?`, `send_errors?`, `auto_renewal?`, `recording_clip?`) | `200` / `400` `GenericMessageResponse` |

> [!NOTE]
> **Planned Streaming Endpoints**: [Spec 08 — Live RTSP Web Streaming](./08-live-streaming.md) defines `GET /api/v1/stream/ws` (multiplexed binary WebSocket) and `GET /api/v1/cameras/{id}/stream?quality=grid|hd` (single-camera MJPEG), both protected by `auth_middleware` (pending implementation).

### 3. Date Parsing in Media Queries (`parse_query_date`)

- Accepts RFC3339 (preserving explicit offset converted to UTC), naive ISO/space datetimes (`%Y-%m-%dT%H:%M:%S`, `%Y-%m-%d %H:%M:%S`), and bare dates (`%Y-%m-%d` at `00:00:00`).
- Naive strings are interpreted in **host local timezone (`chrono::Local`)** and converted to `Utc` so camera-returned local timestamps (Dahua/XMeye) download the expected time window. Defaults to `Utc::now()` when `date` is omitted or unparseable.

### 4. Known Trade-offs / Open Debt

- `CorsLayer` currently allows `Any` origin, method, and header.
- `download_recording` reads the resulting `.mp4` into memory via `tokio::fs::read` before returning it and then deletes the temp file.

## Verification

- Run `cargo test -p app-services` (4 `auth_service` JWT tests) and `cargo test -p api-http` (4 `auth_middleware` token-extraction tests + 3 `parse_query_date` timezone tests).
- Access `http://<host>:<port>/swagger-ui` (pass `?token=<jwt>` in URL or log in through the Web SPA first so the `HttpOnly` cookie is attached).
