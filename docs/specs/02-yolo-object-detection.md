# Spec 02 — YOLO11n Object Detection

## Purpose

Filter camera snapshots offline using YOLO11n via ONNX Runtime to suppress false motion alarms, support on-demand detection via Telegram and REST/Web, and optionally scan cameras sequentially in the background without relying on camera-side ONVIF motion events.

## Actors & Interfaces

- **Trait**: `ObjectDetector` (`app-core/src/traits/object_detector.rs`)
- **Domain Types**: `Object`, `BoundingBox`, `ObjectClass` (`app-core/src/domain/object.rs`), `DetectorConfig`, `ManualDetectionConfig` (`app-core/src/domain/config.rs`)
- **Implementation**: `UltralyticsDetector` (`ultralytics-detector/src/lib.rs`)
- **Callers**: `detection_checker.rs`, `manual_detection_checker.rs`, `MediaService::detect_objects()`

## Behavior & Business Rules

### 1. Model Loading & Inference Engine

- At startup (`main.rs`), `UltralyticsDetector::new("./models/yolo11n.onnx")` loads the ONNX model via `ultralytics_inference::YOLOModel::load()`.
- ONNX Runtime 1.28.0 is loaded dynamically (`ort = { version = "2.0.0-rc.13", features = ["load-dynamic"] }`). `onvif-events-telegram/build.rs` copies the native runtime library from `ultralytics-runtime/` to the build output directory.
- `ObjectDetector::detect(&mut self, image: &[u8], min_confidence: f32, types: &[ObjectClass])` is synchronous and protected across async tasks by `Arc<tokio::sync::Mutex<dyn ObjectDetector>>`.

### 2. Detection Pipeline & Filtering

1. Decodes `image` bytes in memory via `image::load_from_memory(bytes)?` (rejecting corrupt/non-image payloads before inference).
2. Writes the decoded image to a temporary `.jpg` file (`tempfile::Builder::new().suffix(".jpg").tempfile()`) and runs `self.model.predict(tmp.path())`.
3. Keeps detections where `confidence >= min_confidence` **and** `types.contains(&ObjectClass::from(class_name))`.
4. Returns `Vec<Object>` containing `class`, `confidence`, and pixel-space `BoundingBox { x1, y1, x2, y2 }`.

> [!NOTE]
> Because filtering checks `types.contains(...)`, an empty `types: []` list produces **zero** matched detections even when `detector.enable` is `true`.

### 3. Supported Classes (`ObjectClass`)

80 standard COCO classes serialized in `kebab-case` (e.g., `person`, `bicycle`, `car`, `motorcycle`, `cat`, `dog`, `cell-phone`, `potted-plant`), plus `ObjectClass::Unknown` as fallback.

### 4. Execution Modes

| Mode | Trigger | Target Classes Used | EventBus / Output |
|------|---------|---------------------|-------------------|
| **Reactive (ONVIF)** | `PullMessages` Motion/Tamper when `detector.enable == true` | `config.detector.types` | Publishes `CameraEvent` with `objects` (and scans extra RTSP channels if `multi_channel_detection` is enabled) |
| **On-demand (Telegram)** | `/detect [camera_id]` | `config.detector.types` | Sends snapshot + caption (`"No objects detected"` if empty) directly to chat |
| **On-demand (REST / Web)** | `POST /api/v1/cameras/{id}/detect` | `config.detector.types` | Returns JSON `DetectionResponse` with `objects` + `snapshot_base64` |
| **Background Sequential Scan** | `manual_detection_checker.rs` loop when `manual_detection.enable == true` | `manual_detection.types` if non-empty, otherwise inherits `detector.types` | Scans subscribed cameras sequentially; if `!objects.is_empty()` and outside `between_seconds` throttle, publishes `CameraEventType::ManualDetection` |

### 5. Background Sequential Scan Rules

- Loop sleep interval is clamped to a minimum of `5` seconds (`interval.max(5)`).
- Processes subscribed cameras one by one (strictly sequential) with a `250ms` cooldown between cameras to avoid saturating CPU/GPU on edge hardware.
- Notification deduplication/throttling is handled by `TelegramNotifier::send_text_with_picture_message()` (checking and updating `last_notification_time` after photo delivery).

## Verification

- Verify `models/yolo11n.onnx` and platform ONNX Runtime library exist in the runtime directory.
- Run `POST /api/v1/cameras/{id}/detect` or `/detect <id>` and confirm `objects` and `snapshot_base64` match the configured `min_confidence` and `types`.
