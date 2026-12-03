# Spec 06 — Embedded Web Dashboard (SPA)

## Purpose

Provide a responsive, zero-build-step browser dashboard embedded inside the `onvif-events-telegram` binary for inspecting cameras, running live YOLO detections with bounding-box overlays, browsing/downloading recordings, and tuning runtime settings.

## Actors & Interfaces

- **Assets**: `api-http/web/` (11 files: `index.html`, `css/style.css`, `js/app.js`, `js/api.js`, `js/event-helpers.js`, `js/live-stream.js`, `js/components/{cameras,events,detector,recordings,settings}.js`)
- **Delivery**: `WebAssets` (`rust-embed` in `api-http/src/lib.rs`) + `static_handler` fallback serving `index.html` for extensionless non-`/api/` and non-`/swagger-ui` routes

## Behavior & Business Rules

### 1. Client Architecture & Navigation

- Uses native ES Modules (`<script type="module" src="/js/app.js">`), native HTML5 `<dialog>` modals (`media-dialog`, `event-detail-dialog`, `add-camera-dialog`, `login-dialog`, `confirm-dialog`), CSS Grid, `@container` queries, and light/dark theming persisted in `localStorage` (`oet_theme`).
- Hash-based routing switches lazily between 5 tabs: `#cameras` (default), `#events`, `#detector`, `#recordings`, and `#settings`.

### 2. Authentication Flow in `ApiClient` & `App`

- Stores JWT and display username in `localStorage` (`oet_auth_token`, `oet_auth_user`) and sends `Authorization: Bearer <token>` on `fetch` requests.
- On startup (`App::start()`), calls `GET /api/v1/auth/me`:
  - Any HTTP `401` triggers `localStorage` token cleanup and dispatches `auth:required`, opening `#login-dialog`.
  - Updates `#user-badge` with `me.username`; when `me.expires_at === 0` (`http.auth.enabled: false`), hides `#logout-btn`.
- `<img>` thumbnails (`getSnapshotUrl`) and `<a download>` links (`getRecordingDownloadUrl`) append `?token=<jwt>` when a token is stored because browser element requests do not attach custom `Authorization` headers.

### 3. Tabs & Interactive Workflows

1. **Cameras (`cameras.js`)**:
   - Renders camera cards with lazy-loaded snapshot thumbnails, subscription badge (`Subscribed` / `Ready`), metadata (`manufacturer`, `model`, `snapshot_method`), and Add/Delete camera dialogs.
   - **Media Preview Modal**:
     - `"Snapshot"` fetches `GET /api/v1/cameras/{id}/snapshot` as a Blob (`URL.createObjectURL`).
     - `"Detect"` / `"Run YOLO Detect"` calls `POST /api/v1/cameras/{id}/detect` and renders `res.snapshot_base64` directly (`data:image/jpeg;base64,...`), resizing `#dialog-detection-canvas` to `img.naturalWidth x img.naturalHeight` so green bounding boxes and confidence labels align pixel-for-pixel with the exact analyzed frame.
2. **Events (`events.js`)**:
   - Paginated event history grid (manual refresh, no auto-polling) with storage monitor (`GET /api/v1/events/stats`) and manual FIFO retention cleanup (`POST /api/v1/events/purge`).
   - Filter bar converting local date/time inputs to UTC RFC3339 (`from`/`to` with `.999999Z` end-of-unit boundary), `camera_id`, `event_type`, and `object_class` (loaded from `GET /api/v1/config/detector-types` with fallback defaults).
   - **Event Detail Modal (`#event-detail-dialog`)**: displays snapshot (or purged/unavailable placeholder), detected objects with confidence and bounding boxes, `Delete Event` (`DELETE /api/v1/events/{id}`), and contextual `View Recording` link to `#recordings` when `GET /api/v1/cameras/{id}/recordings/summary` covers the event date.
3. **YOLO Detector (`detector.js`)**:
   - Loads `GET /api/v1/config` and `GET /api/v1/config/detector-types`.
   - Controls real-time detector (`enable`, `min_confidence` slider `0.05..0.95`, COCO class chips with `Select Common` / `Select All` / `Clear` shortcuts) and background sequential scanning (`manual_detection.enable`, `interval_seconds` slider `5..300`, manual target class chips), saving both in parallel via `PATCH /api/v1/config/detector` and `PATCH /api/v1/config/manual-detection`.
4. **Recordings (`recordings.js`)**:
   - Camera selector, date picker (default today), search window (`clip_seconds`), quick presets (`Today`, `Yesterday`, `Last 3 Days`, `Last 7 Days`), summary stats banner (`GET .../recordings/summary?days=7`), and recordings table (`GET .../recordings`).
   - Calculates each recording's actual duration via `calculateDurationSeconds(rec.begin, rec.end)` (normalizing `" "` to `"T"` for cross-browser `Date` parsing) and passes it to `getRecordingDownloadUrl(cameraId, rec.begin, durationSecs || clipSeconds)`.
5. **Settings (`settings.js`)**:
   - Configures `polling_seconds`, `between_seconds`, `recording_clip`, `send_errors`, and `auto_renewal` (`PATCH /api/v1/config/polling`), event retention settings (`max_storage_mb`, `max_age_days`, `cleanup_mode` via `PATCH /api/v1/config/events`), plus `Reset Defaults` (`POST /api/v1/config/reset` with confirmation dialog).

### 4. Feature Parity Matrix (Telegram vs REST API vs Web SPA)

| Feature | Telegram Bot | REST API | Web SPA |
|---------|-------------|----------|---------|
| Camera discovery / list | ✅ (`/getcameras` + discovery) | ✅ (`GET /cameras`) | ✅ (list only; no discovery trigger) |
| Add / delete camera | ✅ | ✅ | ✅ |
| Rename / credentials / snapshot method / multi-channel / fix URI | ✅ | ✅ | ❌ |
| Optical zoom / reboot | ✅ | ❌ | ❌ |
| Event & daily report subscriptions | ✅ | ❌ | ❌ (badge only) |
| Event history & retention cleanup | ❌ | ✅ (`/api/v1/events*`, `PATCH /config/events`) | ✅ (`Events` tab + `Settings`) |
| Snapshot & YOLO detection | ✅ | ✅ | ✅ (with Canvas 2D overlay) |
| Recordings summary / list / download | ✅ | ✅ | ✅ |
| Config view / update / reset | ✅ | ✅ | ✅ |

> [!NOTE]
> **Planned Live Video & Live YOLO**: [Spec 08 — Live RTSP Web Streaming](./08-live-streaming.md) adds opt-in `Live/Stop` per card, `"Live All / Stop All"` (`grid` profile), `hd` Live mode + `"Live YOLO"` toggle in `#media-dialog`, and automatic tab/visibility pausing (pending implementation).

## Verification

- Verify `api-http` compiles cleanly (embeds `api-http/web/` at compile time via `rust-embed`).
- Open `http://<host>:<port>/` in a browser and confirm login/anonymous startup, Snapshot + YOLO Detect bounding-box alignment, Recording download URLs, and Settings persistence.
