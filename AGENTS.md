# Onvif Events Telegram — Agent Rules

## Project Overview

Servicio en Rust que recibe eventos de detección de cámaras ONVIF (movimiento, tamper) y envía notificaciones con snapshots a Telegram. Incluye detección de objetos con YOLO11n (ONNX Runtime), descarga de grabaciones por APIs propietarias, una API REST (Axum + OpenAPI/Swagger UI + JWT) y un frontend Web SPA embebido (`api-http/web/`).

## Architecture

### Workspace (Cargo workspace — 9 crates)

| Crate                   | Responsabilidad                                                                                  |
|-------------------------|--------------------------------------------------------------------------------------------------|
| `app-core`              | Dominio puro, traits (interfaces) y helpers. Sin dependencias de infraestructura (feature opcional `utoipa`). |
| `app-services`          | Capa de servicios de negocio compartida (`CameraService`, `MediaService`, `ConfigService`, `AuthService`). |
| `api-camera`            | Clientes de API propietarias de cámaras (Dahua RPC2, Hikvision/Interlogix/TVT ISAPI, XMeye DVRIP) y utilidades FFmpeg. |
| `api-http`              | API REST con Axum, documentación OpenAPI/Swagger UI (`utoipa`), middleware JWT y SPA embebida (`rust-embed`). |
| `onvif`                 | Implementación de clientes ONVIF WS y WS-Discovery usando `onvif-rs`.                            |
| `telegram`              | Bot de Telegram (`teloxide`) y notificador.                                                      |
| `repository`            | Persistencia: SQLite (`DbStore`) + caché en memoria (`MemoryRepository`).                        |
| `ultralytics-detector`  | Detección de objetos con YOLO11n vía ONNX Runtime (`ort` + `ultralytics-inference`). **Nombre del paquete Cargo: `ultralitics-detector`** (con `i`). |
| `onvif-events-telegram` | Binario principal. Orquestación, polling, detección manual, renovación de suscripciones, reporte diario y procesador de comandos. |

### Key Design Patterns

- **Trait-based dependency injection**: `app-core/src/traits/` define las 6 interfaces (`CommandProcessor`, `Notifier`, `ObjectDetector`, `OnvifCameraClient`, `ApiCameraClient`, `OnvifRsDiscoveryClient`). Las implementaciones concretas están en los crates de infraestructura (`OnvifDiscoveryClient` implementa `OnvifRsDiscoveryClient`).
- **Service layer**: `app-services` encapsula la lógica de negocio reutilizada por `api-http` y el bot de Telegram.
- **Dual interface + embedded SPA**: Bot de Telegram (`telegram`) + API REST y Swagger UI + SPA Vanilla JS ES Modules (`api-http` / `api-http/web/`).
- **Event bus**: `EventBus` con `tokio::sync::broadcast::channel` (capacidad `100`) para desacoplar detección ↔ notificación.
- **Async-first**: todo el runtime es `tokio`. El binario principal usa `tokio::select!` con 6 ramas concurrentes (`start_bot`, `start_http_server`, `start_polling`, `start_manual_detection_loop`, `renew_subscriptions`, `shutdown_signal`).
- **In-memory + SQLite**: `MemoryRepository` mantiene estado en RAM protegido con `tokio::sync::Mutex`, sincronizando cambios a `DbStore` (SQLite con `std::sync::Mutex`).

## Coding Guidelines

### Rust Style

- Usa **Rust edition 2024** en los crates nuevos (`app-core`, `app-services`, `api-camera`, `api-http`, `repository`, `ultralytics-detector`; los crates legacy `onvif`, `telegram` y `onvif-events-telegram` usan 2021).
- Prefiere `anyhow::Result` para errores en la capa de aplicación y `thiserror` para errores de dominio/servicio con variantes tipadas.
- Usa `async_trait` para traits con métodos async (`ObjectDetector::detect` es síncrono con `&mut self`).
- Logging con `tracing` (`info!`, `error!`, `warn!`, `debug!`). Nunca `println!` ni `eprintln!`.
- Usa `Arc<dyn Trait>` para compartir implementaciones entre tasks.
- Mantén el patrón: **dominio y traits en `app-core`, servicios compartidos en `app-services`, implementaciones en crates específicos**.

### Architecture Rules

- **No añadas dependencias de infraestructura a `app-core`**. Este crate debe permanecer puro dominio/traits (solo tiene la feature opcional `utoipa` para derivar schemas OpenAPI).
- **Toda lógica de negocio compartida va en `app-services`**, incluyendo la **única factoría de `ApiCameraClient`** por fabricante (no duplicar la creación de clientes en `AppCommandProcessor` ni en otros crates).
- Los nuevos clientes de API de cámara van en `api-camera`.
- Los nuevos clientes ONVIF van en `onvif`.
- La lógica de Telegram (bot, notificaciones) va en `telegram`.
- Los cambios de API HTTP y frontend web van en `api-http`:
  - Handlers/rutas en `api-http/src/routes/`, DTOs en `api-http/src/dto.rs`.
  - Registrar rutas en `create_router` y schemas/paths en `ApiDoc` dentro de `api-http/src/lib.rs`.
  - Frontend SPA en `api-http/web/` (HTML5 + CSS3 + ES Modules sin paso de build externo).
- Los nuevos comandos del bot:
  1. Añadir la variante al enum `BotCommand` en `telegram/src/telegram_bot.rs`.
  2. Añadir el método al trait `CommandProcessor` en `app-core/src/traits/command_processor.rs`.
  3. Implementar en `onvif-events-telegram/src/app_command_processor.rs` delegando la lógica de negocio a `app-services`.
  4. Conectar en el match de `process_command` en `telegram_bot.rs` (y exponer endpoint en `api-http` si aplica).

### Testing

- Existen actualmente **27 tests unitarios** distribuidos en 6 archivos (`app-core/src/domain/config.rs`, `app-services/src/auth_service.rs`, `api-http/src/auth_middleware.rs`, `api-http/src/routes/media_routes.rs`, `api-camera/src/hikvision_isapi_client.rs`, `telegram/src/telegram_bot.rs`). Al añadir funcionalidad nueva, incluir tests unitarios al menos para lógica de dominio/servicio pura.
- Para ejecutar toda la suite (unit tests y doc-tests) usa `cargo test --workspace`.
- Para tests que necesiten mocks, usa los traits de `app-core` para crear implementaciones de test.

### Configuration

- Configuración vía `config.yaml` (deserializado con `serde_yaml`).
- La estructura `AppConfig` está en `app-core/src/domain/config.rs` con tres bloques principales: `telegram`, `http` (incluyendo `http.auth` para JWT) y `default_config` (mapeado a `AppConfig.bot_config`).
- Nivel de logging configurable vía variable de entorno `RUST_LOG` (por defecto `info`).
- Nuevos parámetros de configuración: añadir al struct correspondiente (usando `#[serde(default)]` si debe ser retrocompatible) y al `config.yaml.example`.

### Build & Deploy

- **Build local**: `cargo build` / `cargo run -- config.yaml`. En Windows, `.cargo/config.toml` fija un stack de 8 MB (`/STACK:8000000` / `--stack,8000000`).
- **API HTTP / Web**: escuchando por defecto en `0.0.0.0:8080`, con Swagger UI en `/swagger-ui` y dashboard SPA en `/`.
- **Docker**: multi-stage build con `cargo-chef`. Ver `Dockerfile`.
- **Deploy**: `docker-compose.yaml` con `network_mode: host` para WS-Discovery multicast (`239.255.255.250:3702/UDP`).
- **ONNX Runtime**: libs nativas (v1.28.0) en `ultralytics-runtime/` (linux, mac, windows). `build.rs` las copia al target.
- **FFMPEG**: `ffmpeg` y `ffprobe` necesarios en `PATH` para snapshots RTSP, transcodificación de grabaciones y división de clips >49 MB.

### Safety & Secrets

- **NUNCA** incluyas tokens de Telegram, contraseñas de cámaras, secretos JWT o IDs de usuario en el código ni en commits.
- **No loguees** secretos ni credenciales en las trazas de `tracing` (`AuthConfig` y `TelegramConfig` tienen implementaciones custom de `Debug` que redactan `bot_token`, `password` y `jwt_secret` como `"[REDACTED]"`).
- **No hardcodees nuevas credenciales**: las credenciales legacy `oet1`/`oet12345` en `onvif/src/onvif_rs_service_clients.rs` existen únicamente como workaround histórico para cámaras iCSee/XMeye (`manufacturer == "H264"`) por un fallo que permitía crear usuarios ONVIF sin credenciales previas válidas.
- El fichero `config.yaml` está en `.gitignore`. Solo se versiona `config.yaml.example`.
- Los ficheros `repo_store.db`, `data/`, y `logs/` no se versionan.

## Idioma

- El código (nombres de variables, funciones, tipos, comentarios en código) debe estar en **inglés**.
- Los mensajes que se envían al usuario de Telegram pueden estar en inglés (actualmente lo están).
- La comunicación con el desarrollador (commits, PRs, issues) puede ser en español o inglés según prefiera.
