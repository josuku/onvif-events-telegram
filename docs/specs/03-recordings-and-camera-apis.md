# Spec 03 — Recordings, Vendor Camera APIs & FFmpeg Pipeline

## Purpose

Provide recording summaries, searchable recording lists, MP4 clip downloads, optical zoom, and camera reboot across heterogeneous vendor APIs through a unified `ApiCameraClient` trait and single factory in `MediaService`.

## Actors & Interfaces

- **Trait**: `ApiCameraClient` (`app-core/src/traits/api_camera_client.rs`) — 7 async methods: `init`, `get_recordings`, `get_recording_summary`, `get_recording_list`, `download_recording`, `set_optical_zoom`, `reboot`.
- **Factory & Cache**: `MediaService::get_api_camera_client()` (`app-services/src/media_service.rs`) + `MemoryRepository::set_api_camera_client()` (`repository/src/memory_repository.rs`).
- **Implementations**: `DahuaRpcApiCameraClient`, `HikvisionIsapiApiCameraClient`, `DvrIpXmeyeApiCameraClient` (`api-camera/src/`).
- **Media Utilities**: `api-camera/src/lib.rs` (`ffmpeg` + `ffprobe`).

## Behavior & Business Rules

### 1. Manufacturer Dispatch & Caching

`MediaService::get_api_camera_client(camera_id)` returns the cached `Arc<dyn ApiCameraClient>` if present on `CameraData`. Otherwise it reads `DeviceInfo.manufacturer` and constructs:

| `device_info.manufacturer` | Client Struct | Protocol |
|----------------------------|---------------|----------|
| `"Dahua"` | `DahuaRpcApiCameraClient` | Dahua RPC2 (JSON-RPC over HTTP + Digest file download) |
| `"H264"` | `DvrIpXmeyeApiCameraClient` | XMeye / iCSee DVRIP binary protocol over TCP (`dvrip-rs`) |
| `"Interlogix"`, `"TVT"`, `"Hikvision"` | `HikvisionIsapiApiCameraClient` | Hikvision ISAPI XML over HTTP Basic (`fake_utc = model.contains("TVF-1103")`) |

The created client and `DeviceInfo` are stored via `MemoryRepository::set_api_camera_client()`. Cache entries are cleared automatically by `update_camera_credentials()` and `replace_camera_client()`.

### 2. Vendor Capability Matrix

| Capability | Dahua RPC2 | Hikvision / ISAPI | XMeye DVRIP (`H264`) |
|------------|------------|-------------------|----------------------|
| `get_recording_summary` | ✅ (`mediaFileFind`) | ✅ (`/ISAPI/ContentMgmt/search`) | ✅ (`list_local_files`) |
| `get_recording_list` | ✅ (100/page) | ✅ (40/page, max 100 pages) | ✅ (all files returned) |
| `get_recordings` | ✅ | ✅ | ✅ (capped at `MAX_FILES = 5`) |
| `download_recording` | ✅ `.dav` → `.mp4` | ✅ stream → `.mp4` | ✅ `.h265x` → `.mp4` |
| `set_optical_zoom` (`1..=100`) | ✅ `devVideoInput.adjustFocus` | ❌ returns error (`not implemented`) | ❌ returns error (`not implemented`) |
| `reboot` | ✅ `magicBox.reboot` | ✅ `PUT /ISAPI/System/reboot` | ✅ `cam.reboot()` + 5 s wait |

### 3. Clip Interval & Boundary Selection

- `get_clip_interval(time, clip)` builds `[time - clip, min(time + clip, now)]`.
- `get_clip_interval_clamped(time, clip)` caps total span at `MAX_DOWNLOAD_SECONDS = 600` (10 minutes).
- Consecutive recording files are matched using the half-open interval **`[begin, end)`** (`begin <= target < end`), preventing a timestamp equal to the previous file's end from downloading the wrong clip (with fallback to `[begin, end]` and closest segment).

### 4. FFmpeg Transcoding & Telegram Split Pipeline

- `ffmpeg_trim_and_convert()` seeks (`-ss`), trims (`-t`), maps AAC audio (`64k`) when present, sets `-movflags +faststart`, and tries fast remux (`-c:v copy`, optional `-tag:v` such as `hvc1` for XMeye) first.
- If fast remux fails or produces an empty file, it automatically falls back to `libx264` (`-preset veryfast -crf 23`).
- `split_video_if_needed()` checks file size against `MAX_FILE_SIZE_BYTES = 49 MB` (`49 * 1024 * 1024`). Oversized files are probed with `ffprobe` and split into MP4 segments (`-f segment -reset_timestamps 1 -c copy`) for Telegram delivery; temporary files and parts are deleted after upload.

### 5. Vendor-Specific Details

- **Dahua**: MD5 two-step challenge-response (`/RPC2_Login` + `/RPC2`); `Dirs: ["/mnt/sd"]` fallback without `Dirs` when no SD card is mounted; Digest download from `/cgi-bin/RPC_Loadfile{path}`; local camera time `%Y-%m-%d %H:%M:%S`; zoom uses normalized `0.0..=1.0` with focus `0.1724137931034483`; timeouts `15s` request / `300s` download.
- **Hikvision / ISAPI**: XML search on Track ID `101` filtering `//metadata.psia.org/VideoMotion`; size parsed from `playbackURI` `size=` query param; `fake_utc_with_offset()` / `correct_fake_utc()` compensate `TVF-1103` local-time-labeled-as-UTC timestamps; timeouts `15s` request / `300s` download.
- **XMeye / DVRIP**: Connects to stripped IP (`10s` connect, `30s` per segment, `3s` close); parses `FileLength` as hexadecimal KB; subtracts `1s` from `clamp_end` when equal to `seg_end` to avoid continuous streaming; preserves partial bytes on segment error/timeout.

### 6. Reboot & Optical Zoom

- `MediaService::set_optical_zoom()` enforces `1..=100`.
- `MediaService::reboot_camera()` issues the vendor reboot; Telegram `/reboot <id>` then polls TCP reachability (`is_reachable()`) every `2s` for up to `30s` to confirm the camera went offline.

## Verification

- Run `cargo test -p api-camera` (verifies `hikvision_isapi_client` XML parsing tests).
- Ensure `ffmpeg` and `ffprobe` are installed in `PATH` before downloading clips.
