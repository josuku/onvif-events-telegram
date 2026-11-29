# ADR-003: Offline YOLO11n Object Detection via ONNX Runtime

- **Status**: Accepted
- **Date**: 2024–2026 (retroactively documented 2026-11-29)

## Context

Generic ONVIF `MotionAlarm` events trigger frequent false positives (shadows, rain, insects, trees). Offloading snapshots to a cloud vision API introduces recurring cost, privacy exposure for home/private CCTV feeds, and external network latency.

## Decision

Run YOLO11n (`models/yolo11n.onnx`) locally and offline inside the `ultralytics-detector` crate using `ultralytics-inference` (`0.0.33`) and dynamic `ort` (`2.0.0-rc.13`, `load-dynamic`), bundling ONNX Runtime 1.28.0 native libraries in `ultralytics-runtime/` (copied at build time by `onvif-events-telegram/build.rs`). Access to the detector is serialized through `Arc<tokio::sync::Mutex<dyn ObjectDetector>>`, and background multi-camera visual scanning (`manual_detection_checker.rs`) runs sequentially with a 250 ms cooldown between cameras.

## Alternatives Considered

- **External HTTP inference microservice (Python/FastAPI)**: Requires extra container orchestration, IPC serialization overhead, and GPU/RAM duplication.
- **Parallel YOLO inference per camera**: Risks CPU/memory spikes on low-power edge hosts (mini PCs, NAS, Raspberry Pi-class servers).

## Consequences

- **Positive**: Zero cloud dependency, full local privacy, single-binary deployment with predictable resource footprint.
- **Negative / Trade-offs**: Requires shipping platform-specific ONNX Runtime shared libraries and writing snapshots to a temporary `.jpg` file (`tempfile::Builder`) because `ultralytics_inference::YOLOModel::predict()` takes a filesystem path.

## Code References

- `ultralytics-detector/Cargo.toml`
- `ultralytics-detector/src/lib.rs`
- `onvif-events-telegram/build.rs`
- `onvif-events-telegram/src/manual_detection_checker.rs`
- `ultralytics-runtime/README.md`
