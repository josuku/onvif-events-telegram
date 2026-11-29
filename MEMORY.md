# Project Memory — Onvif Events Telegram

> Este fichero sirve como memoria persistente del proyecto. Actualízalo cuando se tomen decisiones de diseño, se resuelvan bugs complicados, o se descubra información relevante.

---

## Project Facts

- **Nombre**: onvif-events-telegram
- **Lenguaje**: Rust (edition 2024 en los crates nuevos; 2021 legacy en `onvif`, `telegram`, `onvif-events-telegram`; stack Windows de 8 MB configurado en `.cargo/config.toml`)
- **Async runtime**: `tokio` (features = `full`)
- **Bot framework**: `teloxide 0.13`
- **REST API & OpenAPI**: `axum 0.8`, `utoipa 5`, `utoipa-swagger-ui 9`, `jsonwebtoken 9.3` (HS256)
- **Web SPA**: embebida con `rust-embed 8` + `mime_guess 2` (`api-http/web/`, Vanilla JS ES Modules sin build step)
- **ONVIF**: `onvif-rs` (rev `1b1e6fd`, cliente SOAP WS + WS-Discovery)
- **Object detection**: YOLO11n vía `ultralytics-inference 0.0.33` + `ort 2.0.0-rc.13` (`load-dynamic`) + ONNX Runtime 1.28.0 (paquete Cargo: `ultralitics-detector`)
- **DB**: SQLite vía `rusqlite 0.32.1` (`bundled`) en crate `repository` (`./repo_store.db`)
- **Serialización**: `serde` + `serde_yaml` (config), `serde_json` (domain/RPC)
- **Error handling**: `anyhow` (app) + `thiserror` (dominio/servicios)
- **Logging**: `tracing` + `tracing-subscriber` (`RUST_LOG`, default `info`) + `tracing-appender` (stdout pretty + rolling file diario, máx. 30 archivos)
- **Media / Video**: `ffmpeg` y `ffprobe` requeridos en `PATH` (snapshots RTSP, transcodificación `.dav`/`.h265x` → `.mp4`, split >49 MB)
- **Tests**: 27 tests unitarios + doc-tests (`cargo test --workspace` pasa completo; el alias `onvif-rs` en `onvif/Cargo.toml` evita la colisión `E0464`)
- **Deploy**: Docker multi-stage con `cargo-chef` (`rust:1.89-slim-bookworm` → `debian:bookworm-slim`), `docker-compose.yaml` con `network_mode: host`

---

## Crate Dependency Graph

```
onvif-events-telegram (binary)
├── app-core              (domain + traits)
├── app-services          (CameraService, ConfigService, MediaService, AuthService)
│   ├── app-core
│   ├── api-camera
│   ├── onvif
│   └── repository
├── api-http              (Axum REST API + Swagger UI + JWT Auth + Web SPA)
│   ├── app-core          (feature: utoipa)
│   └── app-services
├── api-camera            (Dahua RPC2, Hikvision ISAPI, XMeye DVRIP + FFmpeg utils)
│   └── app-core
├── onvif                 (onvif-rs camera + service + discovery clients)
│   └── app-core
├── telegram              (teloxide bot + notifier)
│   ├── app-core
│   └── repository
├── repository            (SQLite DbStore + MemoryRepository)
│   ├── app-core
│   └── onvif
└── ultralytics-detector  (Cargo pkg: ultralitics-detector — YOLO ONNX)
    └── app-core
```

---

## Key Types & Traits

### Traits (`app-core/src/traits/`)

| Trait                    | Fichero                  | Propósito                                                        |
|--------------------------|--------------------------|------------------------------------------------------------------|
| `CommandProcessor`       | `command_processor.rs`   | Procesamiento de los comandos del bot (32 métodos async)         |
| `Notifier`               | `notifier.rs`            | Enviar mensajes/fotos/vídeos/botones a Telegram                  |
| `OnvifCameraClient`      | `onvif_camera_client.rs` | Interacción ONVIF: snapshots, RTSP, eventos, suscripción, info   |
| `ApiCameraClient`        | `api_camera_client.rs`   | API propietaria: grabaciones, zoom óptico, reboot                |
| `ObjectDetector`         | `object_detector.rs`     | Detección síncrona (`&mut self`) de objetos en imagen            |
| `OnvifRsDiscoveryClient` | `discovery_client.rs`    | Descubrimiento ONVIF (`camera_discovery`); impl: `OnvifDiscoveryClient` |

### Domain (`app-core/src/domain/`)

| Tipo                   | Fichero               | Descripción                                                      |
|------------------------|-----------------------|------------------------------------------------------------------|
| `AppConfig`            | `config.rs`           | Configuración raíz (`telegram`, `http`, `default_config` → `bot_config`) |
| `HttpConfig` / `AuthConfig` | `config.rs`      | Host/puerto HTTP y configuración JWT (`enabled`, `username`, `password`, `jwt_secret`, `token_expiration_hours`) |
| `BotConfig` / `DetectorConfig` / `ManualDetectionConfig` | `config.rs` | Config de polling, throttle, errores, clips, detector YOLO y escaneo manual |
| `CameraData`           | `camera.rs`           | Estado completo, credenciales, URIs y clientes de una cámara     |
| `CameraConnectionData` / `CameraStatus` / `DeviceInfo` | `camera.rs` | Datos de conexión, estado de polling/errores y metadata fabricante |
| `SnapshotMethod` / `CameraEventType` | `camera.rs` | `Api \| Rtsp` y `Motion \| Tamper \| ManualDetection`            |
| `CameraEvent`          | `camera.rs`           | Evento de detección con snapshot, objetos y `bypass_notification_throttle` |
| `Recording` / `RecordingSummary` | `camera.rs` | Metadatos de grabaciones y resumen agregado (archivos, MB, rango)|
| `EventBus`             | `event_bus.rs`        | Pub/sub con `tokio::sync::broadcast::channel` (capacidad `100`)  |
| `Object` / `ObjectClass` / `BoundingBox` | `object.rs` | Objeto detectado (80 clases COCO en `kebab-case` + `Unknown`, bbox px) |
| `ErrorMessage`         | `error_message.rs`    | Error o recuperación de sincronización con cámara                |
| `DiscoveryDevice`      | `discovery_device.rs` | Resultado de WS-Discovery ONVIF                                  |

### Services & REST / Web (`app-services` + `api-http`)

- **Servicios (`app-services`)**: `CameraService` (CRUD cámaras, credenciales, snapshot/multichannel, fix URI), `MediaService` (snapshots, detección YOLO, grabaciones), `ConfigService` (lectura/reset/actualización de `BotConfig`), `AuthService` (login y validación JWT HS256).
- **REST API (`api-http`)**: 23 endpoints bajo `/api/v1/*` (`Auth`: 3, `Cameras`: 9, `Media`: 5, `Config`: 6) + OpenAPI/Swagger UI (`/swagger-ui`, `/api-docs/openapi.json`) + SPA fallback. Auth middleware extrae JWT desde `Authorization: Bearer`, cookie `token`/`auth_token` o query `?token=`.
- **Web SPA (`api-http/web/`)**: 4 pestañas (`Cameras`, `YOLO Detector`, `Recordings`, `Settings`), diálogos HTML5 nativos, Canvas 2D para bounding boxes, modo light/dark.

### Type Aliases (`app-core/src/lib.rs`)

- `CameraId = i64`
- `SubscriptionId = i64`
- `ChatId = i64`
- `MessageId = i32`

---

## Bot Commands (Telegram — 30 variantes en `BotCommand`)

### General
- `/help` — mostrar ayuda de comandos

### Cámaras
- `/getcameras [extended]` — descubrir y listar cámaras
- `/addcamera uri [user] [pass]` — añadir cámara manual
- `/deletecamera camera_id` — eliminar cámara
- `/setcameraname camera_id name` — renombrar
- `/setcredentials camera_id user pass` — actualizar credenciales
- `/fixsnapshot camera_id` — crear usuario por defecto iCSee/XMeye y reparar URI de snapshot
- `/setzoom camera_id 1-100` — zoom óptico (Dahua)
- `/reboot camera_id` — reiniciar cámara vía API propietaria y verificar caída de red

### Eventos
- `/subscribe camera_id` — suscribirse a detecciones
- `/unsubscribe camera_id` — desuscribirse
- `/getsnapshot [camera_id]` — snapshot manual
- `/detect [camera_id]` — detección manual puntual de objetos en una o todas las cámaras
- `/manualdetection enable [interval] [types...]` — escaneo visual en background con detección YOLO secuencial
- `/manualdetection disable` — desactiva el escaneo en background
- `/manualdetection [status]` — consulta estado del escaneo en background
- `/dailyreport true|false` — informe diario

### Grabaciones
- `/getrecordingsummary camera_id [days]` — resumen rápido de grabaciones (rango fechas, archivos, tamaño)
- `/getrecordinglist camera_id date [clip_seconds]` — lista de archivos paginada (10/pág.) con botones de descarga (ISO8601 o keywords: `today`, `yesterday`, `last monday`, `30m ago`, etc.)
- `/downloadrecording camera_id date [clip_seconds]` — descarga clip en fecha (ISO8601 o keywords)

### Configuración
- `/getconfig` — ver config actual
- `/resetconfig` — restaurar defaults
- `/configpollingtime seconds` — intervalo de polling
- `/configbetweentime seconds` — tiempo mínimo entre notificaciones
- `/configsenderrors true|false` — recibir errores de sync
- `/configautorenewal true|false` — renovación automática ONVIF
- `/configrecordingclip seconds` — duración clip de grabación
- `/configdetectorenable true|false` — activar detector YOLO
- `/configdetectorminconfidence 0-1` — confianza mínima
- `/configdetectortypes person,cat,...` — tipos a detectar
- `/configsnapshot camera_id api|rtsp` — método de snapshot
- `/configmultichannel camera_id true|false` — detección multi-canal

---

## Main Loop Flow

```
main()
├── init_logging()                         → stdout pretty + logs/onvif-events.log.* (max 30)
├── read_config(config.yaml)
├── EventBus(100), DbStore, MemoryRepository::load_from_store()
├── TelegramNotifier, UltralyticsDetector("./models/yolo11n.onnx")
├── AuthService, CameraService, MediaService, ConfigService
├── AppCommandProcessor, TelegramBot, api_http::state::AppState
└── tokio::select! (6 ramas)
    ├── start_bot()                        → teloxide dispatcher + event_listener
    ├── start_http_server()                → Axum REST API + Swagger UI + Web SPA
    ├── start_polling()                    → loop: check_for_detections_in_cameras + manage_daily_report
    ├── start_manual_detection_loop()      → loop: escaneo secuencial en background con YOLO
    ├── renew_subscriptions()              → loop: renew ONVIF subs cada 25 min (si auto_renewal)
    └── shutdown_signal()                  → Ctrl+C / SIGTERM → close_subscriptions()
```

---

## Known TODOs (from README)

- [x] Comandos: `getrecordingsummary`, `getrecordinglist` y `downloadrecording` (ISO8601 + clip)
- [x] Detección manual (por cámara o batch)
- [x] Comando `reboot` cámara (implementado en Dahua, Hikvision ISAPI y XMeye DVRIP)
- [ ] Obtener servicios ONVIF disponibles
- [ ] Implementación alternativa de ONVIF (`oxvif`)
- [ ] Implementación alternativa de detección (`ort` directamente sin `ultralytics-inference`)
- [ ] Comando `getvideo` (cámara + duración)
- [ ] Guardar detecciones en PostgreSQL + fotos en carpeta (con cleanup)
- [ ] Frontend web para buscar detecciones guardadas por fecha, cámara u objeto (el dashboard web actual cubre cámaras, YOLO en vivo, grabaciones y configuración)

---

## Decisions Log

> Añade aquí las decisiones de diseño importantes y su justificación.

| Fecha | Decisión | Contexto |
|-------|----------|----------|
| — | trait-based DI con `async_trait` | Permite testear con mocks y desacoplar capas |
| — | `MemoryRepository` + `DbStore` | Rendimiento (`tokio::sync::Mutex` en RAM) + persistencia SQLite (`std::sync::Mutex` sin ORM) |
| — | `broadcast::channel` para `EventBus` | Múltiples consumidores, capacidad `100` |
| — | YOLO11n ONNX en vez de llamada a servicio | Funciona offline, latencia mínima |
| — | `cargo-chef` en Docker | Cacheo de dependencias, rebuild rápido |
| — | Fallback sin `Dirs` en Dahua RPC | Error `Component error: interface not found!` al forzar `/mnt/sd` en cámaras sin SD montada |
| — | Botones inline para descarga (`getrecordinglist`) | Permite descargar clips directamente clicando en Telegram usando callbacks |
| — | Escaneo secuencial para `manualdetection` | Evita saturar la CPU/GPU al procesar varias cámaras a la vez con YOLO |
| — | `network_mode: host` en Docker | Necesario para WS-Discovery multicast UDP (`3702/UDP`) |
| 2026-11-05 | Inyección de `ObjectDetector` en `MediaService` / `AppCommandProcessor` | Permite detección YOLO puntual bajo demanda desde Telegram (`/detect`) y REST (`POST /detect`) |
| 2026-11-05 | Parser flexible de ISO8601 para comandos de grabaciones | Soporta RFC3339, naive y keywords relativas en Telegram |
| 2026-11-05 | Integración en `ApiCameraClient` de `get_recording_summary` y `get_recording_list` | Implementados en los 3 clientes (`DahuaRpcApiCameraClient`, `HikvisionIsapiApiCameraClient`, `DvrIpXmeyeApiCameraClient`) |
| 2026-11-16 | Paginación de grabaciones en Telegram (`/getrecordinglist`) | Bloques de 10 elementos con botones `⏮️`, `◀️`, `▶️`, `⏭️` para respetar límite de 4096 caracteres |
| 2026-11-16 | Manejo de zonas horarias en listas de grabaciones | Parseo de horas locales de cámara a UTC al generar callbacks de descarga en Telegram |
| 2026-11-16 | Actualización granular de botones inline | Modifica solo el botón clicado (`⏳ Downloading...` / `✅ Downloaded` / `❌ Error`) |
| 2026-11-16 | Frontera entre archivos consecutivos `[begin, end)` | Evita descargar el archivo anterior cuando la hora coincide exactamente con el fin del clip previo |
| 2026-11-16 | Descarga completa de archivo seleccionado en lista | Se pasa la duración real (`end - begin`) en el callback de Telegram |
| 2026-11-21 | Fase 1 & 2: Capa de servicios (`app-services`) y REST API (`api-http`) | Extracción de lógica de negocio a servicios y API HTTP con Axum y OpenAPI/Swagger UI |
| 2026-11-21 | Fase 3: Autenticación JWT y Seguridad API | JWT HS256 con credenciales en `config.yaml` (`http.auth`), middleware con Bearer header / cookie (`token`, `auth_token`) / `?token=` |
| 2026-11-23 | Fase 4: Frontend Web SPA embebido (`rust-embed`) | Dashboard SPA sin build step en `api-http/web/` (HTML5 `<dialog>`, CSS Grid, Container Queries, Canvas 2D overlay) |
| 2026-11-29 | Origen de credenciales ONVIF `oet1`/`oet12345` (iCSee/XMeye) | Creadas originalmente al detectar un fallo en cámaras iCSee/XMeye (`manufacturer == "H264"`) que permitía crear un usuario administrador ONVIF sin credenciales previas válidas para reparar snapshot URIs. Quedaron hardcodeadas en `onvif_rs_service_clients.rs` y solo se aplican si `is_xmeye_manufacturer` es verdadero |
| 2026-11-29 | Unificación de factoría `ApiCameraClient` | Decisión del proyecto: eliminar la duplicación en `AppCommandProcessor::make_api_camera_client` y quedarse con una única implementación centralizada en `app-services`, persistiendo además el cliente cacheado en `MemoryRepository` |
| 2026-11-29 | Refactorización y corrección de bugs pre-Fase 2 | Unificada factoría `ApiCameraClient` en `MediaService::get_api_camera_client` con caché en `MemoryRepository`; redactados secretos en `Debug` de `AppConfig`; `#[serde(default)]` en `manual_detection`; fixes en `start_http_server`, throttle de `manual_detection`, `CameraService::fix_snapshot_uri`, `/api/v1/auth/me` sin auth, `snapshot_base64` en `/detect`, zona horaria local y duración en descargas web, timeout 300s en `TelegramNotifier`, alias `onvif-rs` para doc-tests y eliminada dependencia huérfana `telegram->onvif` |

---

## Lessons Learned

> Apunta aquí problemas encontrados y cómo se resolvieron.

| Problema | Solución |
|----------|----------|
| Snapshot URI con credenciales inválidas en cámaras chinas iCSee/XMeye (`H264`) | Aprovechar fallo de `CreateUsers` sin auth en ONVIF para crear usuario `oet1`/`oet12345` y reemplazar credenciales en la snapshot URI |
| Desfase horario fijo en eventos ONVIF de cámaras iCSee/XMeye | `correct_fixed_offset_bug()` en `onvif_rs_camera_client.rs` ajusta saltos enteros de horas (±5 min tolerancia) |
| Cámaras Hikvision/TVT (`TVF-1103`) etiquetan hora local con sufijo `Z` | Flag `fake_utc = true` en `HikvisionIsapiApiCameraClient` |
| XMeye DVRIP entra en streaming continuo si `clamp_end == seg_end` | Restar 1 segundo a `clamp_end`; `FileLength` viene en hex (KB) |
| WS-Discovery unicast falla en Docker Desktop con netmask `/32` | Omitir unicast cuando `netmask == 255.255.255.255` (evita división por cero en `onvif-rs`) |
| ONVIF `PullMessages` falla intermitentemente | Reintentos directos (3 intentos) → luego cada 30 ciclos de polling; alerta tras 5 min y aviso al recuperar |
| Snapshot API falla en algunas cámaras | Fallback automático a RTSP snapshot (`ffmpeg`) |
| `cargo test --workspace` fallaba en doc-tests de `onvif` (`E0464`) | Renombrar dependencia externa a `onvif-rs = { package = "onvif", ... }` en `onvif/Cargo.toml` |

---

## Camera Protocol Support

| Protocolo       | Crate        | Fabricantes (`device_info.manufacturer`) | Funciones soportadas |
|-----------------|--------------|------------------------------------------|----------------------|
| ONVIF WS        | `onvif`      | Genérico ONVIF                           | Discovery, eventos (`PullMessages`), snapshots, RTSP multi-canal, suscripciones, info dispositivo |
| Dahua RPC2      | `api-camera` | `Dahua`                                  | Grabaciones (summary/list/download `.dav`→`.mp4`), zoom óptico (`adjustFocus`), reboot |
| Hikvision ISAPI | `api-camera` | `Hikvision`, `Interlogix`, `TVT`         | Grabaciones (summary/list/download XML), reboot (zoom óptico **no implementado**) |
| XMeye DVRIP     | `api-camera` | `H264`                                   | Grabaciones (`MAX_FILES=5` en `get_recordings`, sin límite en `get_recording_list`, `.h265x`→`.mp4`), reboot (zoom óptico **no implementado**) |

---

## Open Technical & Security Debt (Post-Fix 2026-11-29)

- **Contraseñas de cámaras en SQLite**: se almacenan en texto plano en `repo_store.db`.
- **JWT en Web SPA (`api-http/web/js/api.js`)**: guardado en `localStorage` y enviado por `?token=` en URLs de `<img>` y `<a download>`.
- **CORS permisivo**: `CorsLayer` permite `Any` origin/methods/headers en `api-http/src/lib.rs` (y defaults débiles en `config.yaml.example`).
- **`AppCommandProcessor` monolítico (`~1.320` líneas)**: comandos como `/getcameras`, `/subscribe`, `/unsubscribe`, `/dailyreport` y `/manualdetection` aún acceden directo a `MemoryRepository`.
- **Streaming de vídeo REST**: `download_recording` en `api-http` lee el `.mp4` entero en memoria (`tokio::fs::read`) antes de responder.
- **Manejo de errores en `DbStore`**: uso frecuente de `.unwrap()` bajo `std::sync::Mutex<Connection>`.
- **Paridad Telegram ↔ REST/Web**: `zoom` óptico, `reboot` y suscripciones aún no están expuestos en la REST API / SPA.

---

## File Locations Quick Reference

```
config.yaml              → configuración runtime (no versionado)
config.yaml.example      → plantilla de configuración
repo_store.db            → SQLite database (no versionado)
models/yolo11n.onnx      → modelo YOLO11n
logs/                    → rolling logs diarios (máx. 30 archivos)
ultralytics-runtime/     → ONNX runtime libs 1.28.0 (linux/mac/windows)
api-http/web/            → frontend Web SPA embebido con rust-embed
.cargo/config.toml       → configuración stack Windows (8 MB)
```
