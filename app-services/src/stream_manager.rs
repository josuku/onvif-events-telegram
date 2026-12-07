use anyhow::{Context, Result, anyhow};
use app_core::{
    CameraId,
    domain::config::{StreamProfileConfig, StreamingConfig},
};
use async_trait::async_trait;
use bytes::Bytes;
use repository::memory_repository::MemoryRepository;
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::AsyncReadExt,
    process::Command,
    sync::{Mutex, Notify, broadcast, mpsc, watch},
    task::JoinHandle,
    time::timeout,
};
use tracing::{debug, warn};
use url::Url;

const FRAME_BROADCAST_CAPACITY: usize = 8;
const DEFAULT_GRACE_PERIOD: Duration = Duration::from_secs(2);
const FFMPEG_READ_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_FFMPEG_STDERR_BYTES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamQuality {
    Grid,
    Hd,
}

impl StreamQuality {
    pub fn as_u8(self) -> u8 {
        match self {
            StreamQuality::Grid => 0,
            StreamQuality::Hd => 1,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            StreamQuality::Grid => "grid",
            StreamQuality::Hd => "hd",
        }
    }
}

impl std::str::FromStr for StreamQuality {
    type Err = String;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "grid" => Ok(StreamQuality::Grid),
            "hd" => Ok(StreamQuality::Hd),
            other => Err(format!(
                "invalid stream quality '{other}', expected 'grid' or 'hd'"
            )),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StreamKey {
    pub camera_id: CameraId,
    pub quality: StreamQuality,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StreamStatusState {
    Connecting,
    Streaming,
    Stopped,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamStatusEvent {
    pub camera_id: CameraId,
    pub quality: StreamQuality,
    pub state: StreamStatusState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

pub struct FrameSource {
    pub frames: mpsc::Receiver<Result<Bytes>>,
    pub _guard: Option<Box<dyn Send + Sync>>,
}

impl FrameSource {
    /// Receives the next frame while borrowing the entire `FrameSource` so `_guard`
    /// cannot be dropped early by Rust 2021/2024 disjoint closure field capture.
    pub async fn recv(&mut self) -> Option<Result<Bytes>> {
        self.frames.recv().await
    }
}

#[async_trait]
pub trait FrameSourceFactory: Send + Sync {
    async fn open(
        &self,
        rtsp_uri_with_creds: &str,
        profile: &StreamProfileConfig,
    ) -> Result<FrameSource>;
}

struct FfmpegTaskGuard {
    task: JoinHandle<()>,
    child: Arc<std::sync::Mutex<Option<tokio::process::Child>>>,
}

impl Drop for FfmpegTaskGuard {
    fn drop(&mut self) {
        self.task.abort();
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.start_kill();
        }
    }
}

pub struct FfmpegFrameSourceFactory;

/// Builds FFmpeg CLI arguments for low-latency RTSP-to-MJPEG transcoding.
pub fn build_ffmpeg_args(rtsp_uri_with_creds: &str, profile: &StreamProfileConfig) -> Vec<String> {
    let vf = format!("scale={}:-2,fps={}", profile.width, profile.fps);
    let qv = profile.jpeg_quality.to_string();

    [
        "-nostdin",
        "-loglevel",
        "error",
        "-rtsp_transport",
        "tcp",
        "-timeout",
        "10000000",
        "-fflags",
        "nobuffer",
        "-flags",
        "low_delay",
        "-i",
        rtsp_uri_with_creds,
        "-an",
        "-vf",
        &vf,
        "-f",
        "image2pipe",
        "-vcodec",
        "mjpeg",
        "-q:v",
        &qv,
        "pipe:1",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

async fn drain_bounded_stderr(mut stderr: tokio::process::ChildStderr) -> String {
    let mut captured = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match stderr.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if captured.len() < MAX_FFMPEG_STDERR_BYTES {
                    let remaining = MAX_FFMPEG_STDERR_BYTES - captured.len();
                    captured.extend_from_slice(&chunk[..n.min(remaining)]);
                }
            }
        }
    }
    String::from_utf8_lossy(&captured).trim().to_string()
}

#[async_trait]
impl FrameSourceFactory for FfmpegFrameSourceFactory {
    async fn open(
        &self,
        rtsp_uri_with_creds: &str,
        profile: &StreamProfileConfig,
    ) -> Result<FrameSource> {
        let args = build_ffmpeg_args(rtsp_uri_with_creds, profile);

        let mut child = Command::new("ffmpeg")
            .args(&args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .context("Failed to spawn ffmpeg process")?;

        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| anyhow!("ffmpeg stdout handle unavailable"))?;
        let stderr_task = child
            .stderr
            .take()
            .map(|stderr| tokio::spawn(drain_bounded_stderr(stderr)));

        let parsed_url = Url::parse(rtsp_uri_with_creds).ok();
        let uri_user = parsed_url
            .as_ref()
            .map(|u| u.username().to_string())
            .unwrap_or_default();
        let uri_pass = parsed_url
            .as_ref()
            .and_then(|u| u.password().map(ToString::to_string))
            .unwrap_or_default();
        let redacted_source_uri = rtsp_uri_with_creds.to_string();

        let child_ref = Arc::new(std::sync::Mutex::new(Some(child)));
        let task_child = child_ref.clone();

        let (tx, rx) = mpsc::channel(FRAME_BROADCAST_CAPACITY);
        let task = tokio::spawn(async move {
            let mut read_buf = [0u8; 32 * 1024];
            let mut frame_buf = Vec::with_capacity(128 * 1024);

            loop {
                match timeout(FFMPEG_READ_TIMEOUT, stdout.read(&mut read_buf)).await {
                    Ok(Ok(0)) => {
                        let taken_child = task_child.lock().ok().and_then(|mut g| g.take());
                        let status = match taken_child {
                            Some(mut c) => Some(c.wait().await),
                            None => None,
                        };
                        let raw_stderr = match stderr_task {
                            Some(handle) => timeout(Duration::from_millis(500), handle)
                                .await
                                .ok()
                                .and_then(std::result::Result::ok)
                                .unwrap_or_default(),
                            None => String::new(),
                        };
                        let clean_stderr = redact_credentials(
                            &raw_stderr.replace(&redacted_source_uri, "[REDACTED_URI]"),
                            &uri_user,
                            &uri_pass,
                        );
                        let msg = match status {
                            Some(Ok(s)) if s.success() => "RTSP stream ended".to_string(),
                            Some(Ok(s)) if clean_stderr.is_empty() => {
                                format!("ffmpeg exited with status {s}")
                            }
                            Some(Ok(s)) => format!("ffmpeg exited with status {s}: {clean_stderr}"),
                            Some(Err(e)) => format!("ffmpeg wait failed: {e}"),
                            None => "RTSP stream ended".to_string(),
                        };
                        let _ = tx.send(Err(anyhow!(msg))).await;
                        break;
                    }
                    Ok(Ok(n)) => {
                        frame_buf.extend_from_slice(&read_buf[..n]);
                        for frame in extract_jpeg_frames(&mut frame_buf) {
                            if tx.send(Ok(frame)).await.is_err() {
                                return;
                            }
                        }
                    }
                    Ok(Err(e)) => {
                        let _ = tx.send(Err(anyhow!("ffmpeg stdout read error: {e}"))).await;
                        break;
                    }
                    Err(_) => {
                        let _ = tx
                            .send(Err(anyhow!("ffmpeg stream read timed out")))
                            .await;
                        break;
                    }
                }
            }
        });

        Ok(FrameSource {
            frames: rx,
            _guard: Some(Box::new(FfmpegTaskGuard {
                task,
                child: child_ref,
            })),
        })
    }
}

/// Scans `buf` for complete JPEG frames delimited by SOI (`FF D8`) and EOI (`FF D9`),
/// draining consumed bytes while retaining any trailing partial frame.
pub fn extract_jpeg_frames(buf: &mut Vec<u8>) -> Vec<Bytes> {
    let mut frames = Vec::new();
    let mut search_from = 0;

    while let Some(soi_rel) = buf[search_from..].windows(2).position(|w| w == [0xFF, 0xD8]) {
        let soi = search_from + soi_rel;
        if let Some(eoi_rel) = buf[soi + 2..].windows(2).position(|w| w == [0xFF, 0xD9]) {
            let eoi_end = soi + 2 + eoi_rel + 2;
            frames.push(Bytes::copy_from_slice(&buf[soi..eoi_end]));
            search_from = eoi_end;
        } else {
            if soi > 0 {
                buf.drain(..soi);
            }
            return frames;
        }
    }

    if search_from > 0 {
        buf.drain(..search_from);
    } else if buf.len() > 2 * 1024 * 1024 {
        // Guard against unbounded growth if malformed stream lacks SOI/EOI markers.
        buf.clear();
    }

    frames
}

pub struct StreamSubscription {
    pub key: StreamKey,
    pub frames: broadcast::Receiver<Bytes>,
    pub status: watch::Receiver<StreamStatusEvent>,
    active_viewers: Arc<AtomicUsize>,
    viewer_changed: Arc<Notify>,
}

impl Drop for StreamSubscription {
    fn drop(&mut self) {
        self.active_viewers.fetch_sub(1, Ordering::SeqCst);
        self.viewer_changed.notify_waiters();
    }
}

struct WorkerShared {
    key: StreamKey,
    tx: broadcast::Sender<Bytes>,
    status_tx: watch::Sender<StreamStatusEvent>,
    latest_frame: std::sync::Mutex<Option<Bytes>>,
    active_viewers: Arc<AtomicUsize>,
    viewer_changed: Arc<Notify>,
}

impl WorkerShared {
    fn subscribe(&self) -> StreamSubscription {
        self.active_viewers.fetch_add(1, Ordering::SeqCst);
        self.viewer_changed.notify_waiters();
        StreamSubscription {
            key: self.key,
            frames: self.tx.subscribe(),
            status: self.status_tx.subscribe(),
            active_viewers: self.active_viewers.clone(),
            viewer_changed: self.viewer_changed.clone(),
        }
    }

    fn send_status(&self, state: StreamStatusState, message: Option<String>) {
        let _ = self.status_tx.send(StreamStatusEvent {
            camera_id: self.key.camera_id,
            quality: self.key.quality,
            state,
            message,
        });
    }
}

struct StreamWorker {
    shared: Arc<WorkerShared>,
    task: JoinHandle<()>,
}

pub struct StreamManager {
    repository: Arc<MemoryRepository>,
    config: StreamingConfig,
    factory: Arc<dyn FrameSourceFactory>,
    grace_period: Duration,
    workers: Arc<Mutex<HashMap<StreamKey, StreamWorker>>>,
}

impl StreamManager {
    pub fn new(repository: Arc<MemoryRepository>, config: StreamingConfig) -> Self {
        Self::with_factory(
            repository,
            config,
            Arc::new(FfmpegFrameSourceFactory),
            DEFAULT_GRACE_PERIOD,
        )
    }

    pub fn with_factory(
        repository: Arc<MemoryRepository>,
        config: StreamingConfig,
        factory: Arc<dyn FrameSourceFactory>,
        grace_period: Duration,
    ) -> Self {
        Self {
            repository,
            config,
            factory,
            grace_period,
            workers: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    fn profile_for(&self, quality: StreamQuality) -> StreamProfileConfig {
        match quality {
            StreamQuality::Grid => self.config.grid.clone(),
            StreamQuality::Hd => self.config.hd.clone(),
        }
    }

    pub async fn subscribe(
        &self,
        camera_id: CameraId,
        quality: StreamQuality,
    ) -> Result<StreamSubscription> {
        let key = StreamKey { camera_id, quality };

        // Fast path: reuse existing active worker; otherwise release any idle sibling
        // quality for this camera before opening a new RTSP session.
        let idle_siblings: Vec<StreamWorker> = {
            let mut workers = self.workers.lock().await;
            if let Some(worker) = workers.get(&key) {
                return Ok(worker.shared.subscribe());
            }
            let sibling_keys: Vec<StreamKey> = workers
                .iter()
                .filter(|(k, w)| {
                    k.camera_id == camera_id
                        && k.quality != quality
                        && w.shared.active_viewers.load(Ordering::SeqCst) == 0
                })
                .map(|(k, _)| *k)
                .collect();
            sibling_keys
                .into_iter()
                .filter_map(|k| workers.remove(&k))
                .collect()
        };

        for worker in idle_siblings {
            worker.task.abort();
            let _ = worker.task.await;
            worker.shared.send_status(StreamStatusState::Stopped, None);
        }

        // Resolve camera and RTSP URI without holding the workers lock.
        let camera = self
            .repository
            .get_camera(camera_id)
            .await
            .ok_or_else(|| anyhow!("Camera {camera_id} not found"))?;

        let conn_data = camera.onvif_client.get_connection_data();
        let rtsp_uri = match camera
            .rtsp_uri
            .as_deref()
            .map(str::trim)
            .filter(|uri| !uri.is_empty())
        {
            Some(uri) => uri.to_string(),
            None => {
                let resolved = camera.onvif_client.get_rtsp_uri().await.map_err(|err| {
                    let safe_err =
                        redact_credentials(&err.to_string(), &conn_data.username, &conn_data.password);
                    warn!(
                        "Failed to resolve RTSP URI on demand for camera {}: {}",
                        camera_id, safe_err
                    );
                    anyhow!(
                        "No RTSP stream available for camera {camera_id}: failed to resolve RTSP URI via ONVIF"
                    )
                })?;
                let trimmed = resolved.trim();
                if trimmed.is_empty() {
                    warn!(
                        "Camera {} returned an empty RTSP URI during on-demand lookup",
                        camera_id
                    );
                    return Err(anyhow!(
                        "No RTSP stream available for camera {camera_id}: camera returned an empty RTSP URI"
                    ));
                }
                Url::parse(trimmed).map_err(|_| {
                    anyhow!("No RTSP stream available for camera {camera_id}: invalid RTSP URI")
                })?;
                self.repository
                    .update_rtsp_uri_from_camera(camera_id, trimmed)
                    .await?;
                trimmed.to_string()
            }
        };

        let authenticated_uri =
            inject_rtsp_credentials(&rtsp_uri, &conn_data.username, &conn_data.password)?;
        let profile = self.profile_for(quality);
        let source = self
            .factory
            .open(&authenticated_uri, &profile)
            .await
            .map_err(|err| {
                let safe_err =
                    redact_credentials(&err.to_string(), &conn_data.username, &conn_data.password);
                anyhow!(safe_err)
            })?;

        let mut workers = self.workers.lock().await;
        if let Some(existing) = workers.get(&key) {
            return Ok(existing.shared.subscribe());
        }

        let (tx, _) = broadcast::channel(FRAME_BROADCAST_CAPACITY);
        let initial_status = StreamStatusEvent {
            camera_id,
            quality,
            state: StreamStatusState::Connecting,
            message: None,
        };
        let (status_tx, _) = watch::channel(initial_status);
        let shared = Arc::new(WorkerShared {
            key,
            tx,
            status_tx,
            latest_frame: std::sync::Mutex::new(None),
            active_viewers: Arc::new(AtomicUsize::new(0)),
            viewer_changed: Arc::new(Notify::new()),
        });

        let sub = shared.subscribe();
        let task = spawn_worker_task(
            shared.clone(),
            source,
            self.grace_period,
            self.workers.clone(),
        );

        workers.insert(key, StreamWorker { shared, task });

        Ok(sub)
    }

    pub async fn stop_camera(&self, camera_id: CameraId) {
        let removed: Vec<StreamWorker> = {
            let mut workers = self.workers.lock().await;
            let keys: Vec<StreamKey> = workers
                .keys()
                .filter(|k| k.camera_id == camera_id)
                .copied()
                .collect();
            keys.into_iter()
                .filter_map(|k| workers.remove(&k))
                .collect()
        };

        for worker in removed {
            worker.task.abort();
            let _ = worker.task.await;
            worker.shared.send_status(
                StreamStatusState::Stopped,
                Some("Stream stopped due to camera configuration update".to_string()),
            );
        }
    }

    pub async fn active_worker_count(&self) -> usize {
        self.workers.lock().await.len()
    }

    /// Returns the most recent JPEG frame received by the active worker for `key`, if any.
    pub async fn latest_frame(&self, key: StreamKey) -> Option<Bytes> {
        let shared = self.workers.lock().await.get(&key)?.shared.clone();
        shared
            .latest_frame
            .lock()
            .ok()
            .and_then(|guard| guard.clone())
    }

    /// Returns the configured Live YOLO evaluation interval, clamped to at least 500 ms.
    pub fn live_yolo_interval(&self) -> Duration {
        Duration::from_millis(self.config.live_yolo_interval_ms.max(500))
    }
}

fn spawn_worker_task(
    shared: Arc<WorkerShared>,
    source: FrameSource,
    grace_period: Duration,
    workers: Arc<Mutex<HashMap<StreamKey, StreamWorker>>>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        // Bind the full `FrameSource` inside the async block so `_guard` stays alive
        // until this worker task exits (Rust 2024 disjoint field capture guard).
        let mut source = source;
        let mut is_streaming = false;
        let grace_sleep = tokio::time::sleep(grace_period);
        tokio::pin!(grace_sleep);
        let mut grace_armed = false;

        loop {
            if shared.active_viewers.load(Ordering::SeqCst) == 0 {
                if !grace_armed {
                    grace_sleep
                        .as_mut()
                        .reset(tokio::time::Instant::now() + grace_period);
                    grace_armed = true;
                }
            } else {
                grace_armed = false;
            }

            tokio::select! {
                maybe_frame = source.recv() => {
                    match maybe_frame {
                        Some(Ok(frame)) => {
                            if !is_streaming {
                                is_streaming = true;
                                shared.send_status(StreamStatusState::Streaming, None);
                            }
                            if let Ok(mut guard) = shared.latest_frame.lock() {
                                *guard = Some(frame.clone());
                            }
                            let _ = shared.tx.send(frame);
                        }
                        Some(Err(err)) => {
                            warn!(
                                "Stream error for camera {} ({}): {}",
                                shared.key.camera_id,
                                shared.key.quality.as_str(),
                                err
                            );
                            workers.lock().await.remove(&shared.key);
                            shared.send_status(StreamStatusState::Error, Some(err.to_string()));
                            break;
                        }
                        None => {
                            debug!(
                                "Frame source closed for camera {} ({})",
                                shared.key.camera_id,
                                shared.key.quality.as_str()
                            );
                            workers.lock().await.remove(&shared.key);
                            shared.send_status(
                                StreamStatusState::Error,
                                Some("Stream ended unexpectedly".to_string()),
                            );
                            break;
                        }
                    }
                }
                _ = shared.viewer_changed.notified() => {}
                _ = &mut grace_sleep, if grace_armed => {
                    // Lock workers map before checking viewer count so a concurrent subscribe()
                    // cannot attach to a worker that is about to exit.
                    let mut guard = workers.lock().await;
                    if shared.active_viewers.load(Ordering::SeqCst) == 0 {
                        debug!(
                            "Grace period elapsed for camera {} ({}), stopping stream",
                            shared.key.camera_id,
                            shared.key.quality.as_str()
                        );
                        guard.remove(&shared.key);
                        shared.send_status(StreamStatusState::Stopped, None);
                        break;
                    } else {
                        grace_armed = false;
                    }
                }
            }
        }
    })
}

fn inject_rtsp_credentials(rtsp_uri: &str, username: &str, password: &str) -> Result<String> {
    if username.is_empty() {
        return Ok(rtsp_uri.to_string());
    }
    let mut parsed = Url::parse(rtsp_uri).context("Invalid RTSP URI")?;
    if parsed.username().is_empty() {
        parsed
            .set_username(username)
            .map_err(|_| anyhow!("Failed to set RTSP username"))?;
        parsed
            .set_password(Some(password))
            .map_err(|_| anyhow!("Failed to set RTSP password"))?;
    }
    Ok(parsed.to_string())
}

fn redact_credentials(input: &str, username: &str, password: &str) -> String {
    let mut out = input.to_string();
    if !password.is_empty() {
        out = out.replace(password, "***");
    }
    if !username.is_empty() {
        out = out.replace(username, "***");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::{
        domain::camera::{
            CameraConnectionData, CameraData, CameraStatus, DeviceInfo, OnvifCameraEvent,
            SnapshotMethod,
        },
        traits::onvif_camera_client::OnvifCameraClient,
    };
    use repository::db_store::DbStore;

    struct DummyOnvifClient {
        conn: CameraConnectionData,
        rtsp_uri_result: std::result::Result<String, String>,
    }

    #[async_trait]
    impl OnvifCameraClient for DummyOnvifClient {
        async fn get_snapshot_uri(&self) -> Result<String> {
            Ok(String::new())
        }
        async fn get_rtsp_uri(&self) -> Result<String> {
            self.rtsp_uri_result
                .clone()
                .map_err(|msg| anyhow!(msg))
        }
        async fn get_rtsp_channels(&self) -> Result<Vec<(String, String)>> {
            Ok(vec![])
        }
        async fn snapshot(&self) -> Result<Vec<u8>> {
            Ok(vec![])
        }
        async fn snapshot_via_rtsp(&self) -> Result<Vec<u8>> {
            Ok(vec![])
        }
        async fn snapshot_via_rtsp_uri(&self, _: &str) -> Result<Vec<u8>> {
            Ok(vec![])
        }
        async fn get_event_message(&self) -> Result<Option<OnvifCameraEvent>> {
            Ok(None)
        }
        fn connected(&self) -> bool {
            true
        }
        fn get_connection_data(&self) -> CameraConnectionData {
            self.conn.clone()
        }
        async fn create_user_and_fix_snapshot_uri(&self, _: &str, _: &str) -> Result<String> {
            Ok(String::new())
        }
        async fn unsubscribe(&self) {}
        async fn renew_subscription(&self, _: &str) {}
        async fn get_device_info(&self) -> Result<DeviceInfo> {
            Ok(DeviceInfo {
                manufacturer: "Test".to_string(),
                model: "Cam".to_string(),
                firmware_version: "1.0".to_string(),
                serial_number: "123".to_string(),
            })
        }
    }

    struct MockFrameSourceFactory {
        open_calls: AtomicUsize,
        last_uri: Mutex<Option<String>>,
    }

    impl MockFrameSourceFactory {
        fn new() -> Self {
            Self {
                open_calls: AtomicUsize::new(0),
                last_uri: Mutex::new(None),
            }
        }
    }

    #[async_trait]
    impl FrameSourceFactory for MockFrameSourceFactory {
        async fn open(
            &self,
            rtsp_uri_with_creds: &str,
            _profile: &StreamProfileConfig,
        ) -> Result<FrameSource> {
            self.open_calls.fetch_add(1, Ordering::SeqCst);
            *self.last_uri.lock().await = Some(rtsp_uri_with_creds.to_string());
            let (tx, rx) = mpsc::channel(8);
            tokio::spawn(async move {
                let frame = Bytes::from_static(&[0xFF, 0xD8, 0x01, 0x02, 0xFF, 0xD9]);
                loop {
                    if tx.send(Ok(frame.clone())).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            });
            Ok(FrameSource {
                frames: rx,
                _guard: None,
            })
        }
    }

    async fn make_test_repo_with_camera(
        rtsp_uri: Option<String>,
        username: &str,
        password: &str,
        rtsp_uri_result: std::result::Result<String, String>,
    ) -> (Arc<MemoryRepository>, Arc<DbStore>) {
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let repo = Arc::new(MemoryRepository::new(
            app_core::domain::config::BotConfig {
                polling_seconds: 1,
                between_seconds: 600,
                send_errors: false,
                auto_renewal: false,
                recording_clip: 10,
                detector: app_core::domain::config::DetectorConfig {
                    enable: false,
                    min_confidence: 0.5,
                    types: vec![],
                },
                manual_detection: Default::default(),
                events: Default::default(),
                timelapse: Default::default(),
            },
            store.clone(),
        ));
        let client = Arc::new(DummyOnvifClient {
            conn: CameraConnectionData {
                uri: "http://192.168.1.50/onvif/device_service".to_string(),
                username: username.to_string(),
                password: password.to_string(),
            },
            rtsp_uri_result,
        });
        repo.add_camera(CameraData {
            id: 0,
            name: "Front Door".to_string(),
            address: "192.168.1.50".to_string(),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Rtsp,
            rtsp_uri,
            multi_channel_detection: false,
            timelapse_enabled: true,
            device_info: None,
            onvif_client: client,
            api_camera_client: None,
            subscriptors: vec![],
            status: CameraStatus {
                last_polling: None,
                last_error: None,
                last_error_notified: false,
                last_notification_by_chat_id: HashMap::new(),
                today_notifications: vec![],
                event_subscription_failures: 0,
                api_snapshot_failures: 0,
            },
        })
        .await
        .unwrap();
        (repo, store)
    }

    async fn make_test_repo() -> Arc<MemoryRepository> {
        let (repo, _) = make_test_repo_with_camera(
            Some("rtsp://192.168.1.50:554/stream1".to_string()),
            "camuser",
            "campass",
            Ok("rtsp://127.0.0.1:554/stream1".to_string()),
        )
        .await;
        repo
    }

    #[tokio::test]
    async fn test_stream_manager_shares_single_worker_and_tears_down_after_grace_period() {
        let repo = make_test_repo().await;
        let factory = Arc::new(MockFrameSourceFactory::new());
        let manager = StreamManager::with_factory(
            repo,
            StreamingConfig::default(),
            factory.clone(),
            Duration::from_millis(80),
        );

        let mut sub1 = manager.subscribe(1, StreamQuality::Grid).await.unwrap();
        let mut sub2 = manager.subscribe(1, StreamQuality::Grid).await.unwrap();

        assert_eq!(factory.open_calls.load(Ordering::SeqCst), 1);
        assert_eq!(manager.active_worker_count().await, 1);

        let frame1 = sub1.frames.recv().await.unwrap();
        let frame2 = sub2.frames.recv().await.unwrap();
        assert_eq!(&frame1[..], &[0xFF, 0xD8, 0x01, 0x02, 0xFF, 0xD9]);
        assert_eq!(&frame2[..], &[0xFF, 0xD8, 0x01, 0x02, 0xFF, 0xD9]);
        assert_eq!(
            factory.last_uri.lock().await.as_deref(),
            Some("rtsp://camuser:campass@192.168.1.50:554/stream1")
        );

        drop(sub1);
        tokio::time::sleep(Duration::from_millis(40)).await;
        assert_eq!(manager.active_worker_count().await, 1);

        drop(sub2);
        tokio::time::sleep(Duration::from_millis(160)).await;
        assert_eq!(manager.active_worker_count().await, 0);
    }

    #[test]
    fn test_extract_jpeg_frames_handles_partial_and_multiple_frames() {
        let mut buf = vec![0x00, 0xFF, 0xD8, 0xAA, 0xFF, 0xD9, 0xFF, 0xD8, 0xBB];
        let frames = extract_jpeg_frames(&mut buf);
        assert_eq!(frames.len(), 1);
        assert_eq!(&frames[0][..], &[0xFF, 0xD8, 0xAA, 0xFF, 0xD9]);
        assert_eq!(buf, vec![0xFF, 0xD8, 0xBB]);

        buf.extend_from_slice(&[0xCC, 0xFF, 0xD9]);
        let frames2 = extract_jpeg_frames(&mut buf);
        assert_eq!(frames2.len(), 1);
        assert_eq!(&frames2[0][..], &[0xFF, 0xD8, 0xBB, 0xCC, 0xFF, 0xD9]);
        assert!(buf.is_empty());
    }

    #[tokio::test]
    async fn test_stream_manager_resolves_missing_rtsp_uri_on_demand_and_persists_to_db() {
        let (repo, store) = make_test_repo_with_camera(
            None,
            "camuser",
            "campass",
            Ok("rtsp://192.168.1.50:554/live0".to_string()),
        )
        .await;
        let factory = Arc::new(MockFrameSourceFactory::new());
        let manager = StreamManager::with_factory(
            repo.clone(),
            StreamingConfig::default(),
            factory.clone(),
            Duration::from_millis(80),
        );

        let mut sub = manager.subscribe(1, StreamQuality::Grid).await.unwrap();
        let frame = sub.frames.recv().await.unwrap();
        assert_eq!(&frame[..], &[0xFF, 0xD8, 0x01, 0x02, 0xFF, 0xD9]);

        assert_eq!(
            factory.last_uri.lock().await.as_deref(),
            Some("rtsp://camuser:campass@192.168.1.50:554/live0")
        );
        assert_eq!(
            repo.get_camera(1).await.unwrap().rtsp_uri.as_deref(),
            Some("rtsp://192.168.1.50:554/live0")
        );
        let db_cameras = store.get_cameras().unwrap();
        assert_eq!(
            db_cameras[0].rtsp_uri.as_deref(),
            Some("rtsp://192.168.1.50:554/live0")
        );
    }

    #[tokio::test]
    async fn test_stream_manager_missing_rtsp_uri_lookup_failure_does_not_leak_credentials() {
        let (repo, _store) = make_test_repo_with_camera(
            None,
            "secret_user",
            "secret_pass",
            Err("ONVIF failed for secret_user:secret_pass".to_string()),
        )
        .await;
        let factory = Arc::new(MockFrameSourceFactory::new());
        let manager = StreamManager::with_factory(
            repo.clone(),
            StreamingConfig::default(),
            factory.clone(),
            Duration::from_millis(80),
        );

        let err = match manager.subscribe(1, StreamQuality::Grid).await {
            Ok(_) => panic!("expected subscribe to fail when RTSP URI lookup fails"),
            Err(err) => err,
        };
        let msg = err.to_string();
        assert!(msg.contains("No RTSP stream available"), "unexpected error: {msg}");
        assert!(!msg.contains("secret_user"), "username leaked in error: {msg}");
        assert!(!msg.contains("secret_pass"), "password leaked in error: {msg}");
        assert_eq!(factory.open_calls.load(Ordering::SeqCst), 0);

        // Also verify empty RTSP URI returned by ONVIF is rejected cleanly.
        let (repo_empty, _) = make_test_repo_with_camera(
            None,
            "secret_user",
            "secret_pass",
            Ok("   ".to_string()),
        )
        .await;
        let manager_empty = StreamManager::with_factory(
            repo_empty.clone(),
            StreamingConfig::default(),
            factory.clone(),
            Duration::from_millis(80),
        );
        let err_empty = match manager_empty.subscribe(1, StreamQuality::Grid).await {
            Ok(_) => panic!("expected subscribe to fail for empty RTSP URI"),
            Err(err) => err,
        };
        assert!(err_empty.to_string().contains("No RTSP stream available"));
        assert!(repo_empty.get_camera(1).await.unwrap().rtsp_uri.is_none());
    }

    #[tokio::test]
    async fn test_stream_manager_stop_camera_tears_down_grid_and_hd_workers() {
        let (repo, _) = make_test_repo_with_camera(
            Some("rtsp://192.168.1.50:554/stream1".to_string()),
            "camuser",
            "campass",
            Ok("rtsp://192.168.1.50:554/stream1".to_string()),
        )
        .await;
        let client2 = Arc::new(DummyOnvifClient {
            conn: CameraConnectionData {
                uri: "http://192.168.1.51/onvif/device_service".to_string(),
                username: "camuser".to_string(),
                password: "campass".to_string(),
            },
            rtsp_uri_result: Ok("rtsp://192.168.1.51:554/stream1".to_string()),
        });
        repo.add_camera(CameraData {
            id: 2,
            name: "Backyard".to_string(),
            address: "192.168.1.51".to_string(),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Rtsp,
            rtsp_uri: Some("rtsp://192.168.1.51:554/stream1".to_string()),
            multi_channel_detection: false,
            timelapse_enabled: true,
            device_info: None,
            onvif_client: client2,
            api_camera_client: None,
            subscriptors: vec![],
            status: CameraStatus {
                last_polling: None,
                last_error: None,
                last_error_notified: false,
                last_notification_by_chat_id: HashMap::new(),
                today_notifications: vec![],
                event_subscription_failures: 0,
                api_snapshot_failures: 0,
            },
        })
        .await
        .unwrap();

        let factory = Arc::new(MockFrameSourceFactory::new());
        let manager = StreamManager::with_factory(
            repo,
            StreamingConfig::default(),
            factory,
            Duration::from_secs(5),
        );

        let mut sub1_grid = manager.subscribe(1, StreamQuality::Grid).await.unwrap();
        let mut sub1_hd = manager.subscribe(1, StreamQuality::Hd).await.unwrap();
        let _sub2_grid = manager.subscribe(2, StreamQuality::Grid).await.unwrap();
        assert_eq!(manager.active_worker_count().await, 3);

        manager.stop_camera(1).await;

        assert_eq!(manager.active_worker_count().await, 1);
        sub1_grid.status.changed().await.unwrap();
        assert_eq!(sub1_grid.status.borrow().state, StreamStatusState::Stopped);
        sub1_hd.status.changed().await.unwrap();
        assert_eq!(sub1_hd.status.borrow().state, StreamStatusState::Stopped);
    }

    #[tokio::test]
    async fn test_stream_manager_retains_latest_frame_and_clamps_yolo_interval() {
        struct ManualFrameSourceFactory {
            rx: Mutex<Option<mpsc::Receiver<Result<Bytes>>>>,
        }

        #[async_trait]
        impl FrameSourceFactory for ManualFrameSourceFactory {
            async fn open(&self, _: &str, _: &StreamProfileConfig) -> Result<FrameSource> {
                let rx = self.rx.lock().await.take().expect("receiver already taken");
                Ok(FrameSource {
                    frames: rx,
                    _guard: None,
                })
            }
        }

        let (repo, _) = make_test_repo_with_camera(
            Some("rtsp://192.168.1.50:554/stream1".to_string()),
            "camuser",
            "campass",
            Ok("rtsp://192.168.1.50:554/stream1".to_string()),
        )
        .await;

        let (tx, rx) = mpsc::channel(8);
        let factory = Arc::new(ManualFrameSourceFactory {
            rx: Mutex::new(Some(rx)),
        });
        let config = StreamingConfig {
            live_yolo_interval_ms: 100,
            ..StreamingConfig::default()
        };
        let manager = StreamManager::with_factory(
            repo,
            config,
            factory,
            Duration::from_secs(5),
        );

        assert_eq!(manager.live_yolo_interval(), Duration::from_millis(500));

        let key = StreamKey {
            camera_id: 1,
            quality: StreamQuality::Hd,
        };
        assert!(manager.latest_frame(key).await.is_none());

        let mut sub = manager.subscribe(1, StreamQuality::Hd).await.unwrap();
        let frame1 = Bytes::from_static(&[0xFF, 0xD8, 0x01, 0xFF, 0xD9]);
        let frame2 = Bytes::from_static(&[0xFF, 0xD8, 0x02, 0xFF, 0xD9]);
        tx.send(Ok(frame1)).await.unwrap();
        let _ = sub.frames.recv().await.unwrap();
        tx.send(Ok(frame2.clone())).await.unwrap();
        let _ = sub.frames.recv().await.unwrap();

        assert_eq!(manager.latest_frame(key).await, Some(frame2));
    }

    #[tokio::test]
    async fn test_stream_manager_keeps_frame_source_guard_alive_while_streaming() {
        use std::sync::atomic::AtomicBool;

        struct DropFlagGuard(Arc<AtomicBool>);
        impl Drop for DropFlagGuard {
            fn drop(&mut self) {
                self.0.store(true, Ordering::SeqCst);
            }
        }

        struct GuardedFactory {
            guard_dropped: Arc<AtomicBool>,
        }

        #[async_trait]
        impl FrameSourceFactory for GuardedFactory {
            async fn open(&self, _: &str, _: &StreamProfileConfig) -> Result<FrameSource> {
                let (tx, rx) = mpsc::channel(4);
                tokio::spawn(async move {
                    let frame = Bytes::from_static(&[0xFF, 0xD8, 0x01, 0xFF, 0xD9]);
                    loop {
                        if tx.send(Ok(frame.clone())).await.is_err() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                });
                Ok(FrameSource {
                    frames: rx,
                    _guard: Some(Box::new(DropFlagGuard(self.guard_dropped.clone()))),
                })
            }
        }

        let guard_dropped = Arc::new(AtomicBool::new(false));
        let repo = make_test_repo().await;
        let manager = StreamManager::with_factory(
            repo,
            StreamingConfig::default(),
            Arc::new(GuardedFactory {
                guard_dropped: guard_dropped.clone(),
            }),
            Duration::from_millis(50),
        );

        let mut sub = manager.subscribe(1, StreamQuality::Grid).await.unwrap();
        let frame = tokio::time::timeout(Duration::from_secs(1), sub.frames.recv())
            .await
            .expect("should receive frame cleanly")
            .unwrap();
        assert_eq!(&frame[..], &[0xFF, 0xD8, 0x01, 0xFF, 0xD9]);
        assert!(
            !guard_dropped.load(Ordering::SeqCst),
            "FrameSource._guard must stay alive while worker is streaming"
        );

        drop(sub);
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert!(
            guard_dropped.load(Ordering::SeqCst),
            "FrameSource._guard must drop once worker stops after grace period"
        );
    }

    #[test]
    fn test_build_ffmpeg_args_uses_rtsp_timeout_not_rw_timeout() {
        let profile = StreamingConfig::default().grid;
        let args = build_ffmpeg_args("rtsp://127.0.0.1:554/stream1", &profile);
        assert!(
            args.iter().any(|a| a == "-timeout"),
            "expected RTSP demuxer -timeout flag, got: {args:?}"
        );
        assert!(
            !args.iter().any(|a| a == "-rw_timeout"),
            "must not pass unsupported -rw_timeout flag, got: {args:?}"
        );
    }

    #[tokio::test]
    async fn test_ffmpeg_factory_surfaces_ffmpeg_exit_error_through_stream_manager() {
        let (repo, _) = make_test_repo_with_camera(
            Some("rtsp://invalid-host-does-not-exist:554/stream".to_string()),
            "camuser",
            "campass",
            Ok("rtsp://invalid-host-does-not-exist:554/stream".to_string()),
        )
        .await;
        let manager = StreamManager::with_factory(
            repo,
            StreamingConfig::default(),
            Arc::new(FfmpegFrameSourceFactory),
            Duration::from_millis(200),
        );
        let mut sub = manager.subscribe(1, StreamQuality::Grid).await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), sub.status.changed())
            .await
            .expect("status should change")
            .unwrap();
        let next = sub.status.borrow().clone();
        assert_eq!(next.state, StreamStatusState::Error);
        let msg = next.message.unwrap_or_default();
        assert!(
            msg.contains("ffmpeg exited"),
            "expected ffmpeg exit error (not guard-drop EOF), got: {msg}"
        );
        assert!(
            msg.contains("Failed to resolve hostname") || msg.contains("Error opening input"),
            "expected redacted ffmpeg stderr detail in error message, got: {msg}"
        );
        assert!(!msg.contains("camuser"), "username must be redacted: {msg}");
        assert!(!msg.contains("campass"), "password must be redacted: {msg}");
    }

    #[tokio::test]
    async fn test_stream_manager_releases_idle_sibling_quality_before_opening_new_quality() {
        struct SessionDropGuard(Arc<AtomicUsize>);
        impl Drop for SessionDropGuard {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }

        struct SingleSessionFrameSourceFactory {
            active_sessions: Arc<AtomicUsize>,
            max_seen_sessions: Arc<AtomicUsize>,
        }

        #[async_trait]
        impl FrameSourceFactory for SingleSessionFrameSourceFactory {
            async fn open(&self, _: &str, _: &StreamProfileConfig) -> Result<FrameSource> {
                let current = self.active_sessions.fetch_add(1, Ordering::SeqCst) + 1;
                self.max_seen_sessions.fetch_max(current, Ordering::SeqCst);
                if current > 1 {
                    self.active_sessions.fetch_sub(1, Ordering::SeqCst);
                    anyhow::bail!(
                        "ffmpeg exited with status exit code: 0xffffffff: Error opening input: Operation not permitted"
                    );
                }

                let (tx, rx) = mpsc::channel(4);
                tokio::spawn(async move {
                    let frame = Bytes::from_static(&[0xFF, 0xD8, 0x01, 0xFF, 0xD9]);
                    loop {
                        if tx.send(Ok(frame.clone())).await.is_err() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                });

                Ok(FrameSource {
                    frames: rx,
                    _guard: Some(Box::new(SessionDropGuard(self.active_sessions.clone()))),
                })
            }
        }

        let active_sessions = Arc::new(AtomicUsize::new(0));
        let max_seen_sessions = Arc::new(AtomicUsize::new(0));
        let repo = make_test_repo().await;
        let manager = StreamManager::with_factory(
            repo,
            StreamingConfig::default(),
            Arc::new(SingleSessionFrameSourceFactory {
                active_sessions: active_sessions.clone(),
                max_seen_sessions: max_seen_sessions.clone(),
            }),
            Duration::from_secs(5),
        );

        let mut sub_grid = manager.subscribe(1, StreamQuality::Grid).await.unwrap();
        let _ = sub_grid.frames.recv().await.unwrap();
        drop(sub_grid);

        let mut sub_hd = manager
            .subscribe(1, StreamQuality::Hd)
            .await
            .expect("idle grid sibling must be torn down before opening hd");
        let _ = sub_hd.frames.recv().await.unwrap();
        drop(sub_hd);

        let mut sub_grid2 = manager
            .subscribe(1, StreamQuality::Grid)
            .await
            .expect("idle hd sibling must be torn down before opening grid");
        let _ = sub_grid2.frames.recv().await.unwrap();
        assert_eq!(max_seen_sessions.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn test_stream_manager_keeps_active_sibling_quality_with_viewers() {
        let repo = make_test_repo().await;
        let factory = Arc::new(MockFrameSourceFactory::new());
        let manager = StreamManager::with_factory(
            repo,
            StreamingConfig::default(),
            factory,
            Duration::from_secs(5),
        );

        let mut sub_grid = manager.subscribe(1, StreamQuality::Grid).await.unwrap();
        let mut sub_hd = manager.subscribe(1, StreamQuality::Hd).await.unwrap();

        assert_eq!(manager.active_worker_count().await, 2);
        let _ = sub_grid.frames.recv().await.unwrap();
        let _ = sub_hd.frames.recv().await.unwrap();
    }
}
