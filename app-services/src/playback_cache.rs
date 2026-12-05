use anyhow::{Context, Result};
use app_core::{
    CameraId,
    domain::{camera::RecordingSegment, config::RecordingPlaybackConfig},
    traits::api_camera_client::ApiCameraClient,
};
use async_trait::async_trait;
use chrono::{DateTime, Utc};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration as StdDuration, Instant, SystemTime},
};
use tokio::sync::{Mutex, watch};

/// Abstraction over FFmpeg transcode/remux for testable window generation.
#[async_trait]
pub trait MediaTranscoder: Send + Sync {
    async fn transcode_to_mp4(
        &self,
        input: &Path,
        output: &Path,
        input_format: Option<&str>,
        offset_secs: f64,
        duration_secs: f64,
    ) -> Result<()>;
}

/// Default production transcoder backed by `api_camera::transcode_playback_mp4`.
pub struct FfmpegMediaTranscoder;

#[async_trait]
impl MediaTranscoder for FfmpegMediaTranscoder {
    async fn transcode_to_mp4(
        &self,
        input: &Path,
        output: &Path,
        input_format: Option<&str>,
        offset_secs: f64,
        duration_secs: f64,
    ) -> Result<()> {
        api_camera::transcode_playback_mp4(input, output, input_format, offset_secs, duration_secs)
            .await
    }
}

#[derive(Clone, Debug)]
struct CacheEntry {
    path: PathBuf,
    size_bytes: u64,
    last_accessed: Instant,
    last_accessed_sys: SystemTime,
    seq: u64,
}

#[derive(Default)]
struct CacheIndex {
    entries: HashMap<PathBuf, CacheEntry>,
    in_use: HashMap<PathBuf, usize>,
    next_seq: u64,
}

impl CacheIndex {
    fn next_sequence(&mut self) -> u64 {
        self.next_seq += 1;
        self.next_seq
    }

    fn insert_or_touch(&mut self, path: PathBuf, size_bytes: u64) {
        let seq = self.next_sequence();
        let now = Instant::now();
        let now_sys = SystemTime::now();
        self.entries.insert(
            path.clone(),
            CacheEntry {
                path,
                size_bytes,
                last_accessed: now,
                last_accessed_sys: now_sys,
                seq,
            },
        );
    }

    fn touch(&mut self, path: &Path) -> Option<CacheEntry> {
        let seq = self.next_sequence();
        let entry = self.entries.get_mut(path)?;
        entry.last_accessed = Instant::now();
        entry.last_accessed_sys = SystemTime::now();
        entry.seq = seq;
        Some(entry.clone())
    }

    fn acquire_in_use(&mut self, path: &Path) {
        *self.in_use.entry(path.to_path_buf()).or_insert(0) += 1;
    }

    fn release_in_use(&mut self, path: &Path) {
        if let Some(count) = self.in_use.get_mut(path) {
            if *count <= 1 {
                self.in_use.remove(path);
            } else {
                *count -= 1;
            }
        }
    }

    fn total_bytes(&self) -> u64 {
        self.entries.values().map(|e| e.size_bytes).sum()
    }
}

type SingleFlightResult = std::result::Result<PathBuf, String>;
type SingleFlightMap = Mutex<HashMap<String, watch::Receiver<Option<SingleFlightResult>>>>;

struct SingleFlightLeader<'a> {
    map: &'a SingleFlightMap,
    key: String,
    tx: Option<watch::Sender<Option<SingleFlightResult>>>,
}

impl<'a> SingleFlightLeader<'a> {
    async fn finish(mut self, res: SingleFlightResult) {
        {
            let mut guard = self.map.lock().await;
            guard.remove(&self.key);
        }
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(res));
        }
    }
}

impl Drop for SingleFlightLeader<'_> {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(Err("single-flight task cancelled".to_string())));
            if let Ok(mut guard) = self.map.try_lock() {
                guard.remove(&self.key);
            } else {
                let key = std::mem::take(&mut self.key);
                // Best-effort cleanup if map lock is contended during drop
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    let _ = handle;
                }
                tracing::debug!("SingleFlightLeader dropped while map locked for key {key}");
            }
        }
    }
}

enum SingleFlightSlot<'a> {
    Leader(SingleFlightLeader<'a>),
    Follower(watch::Receiver<Option<SingleFlightResult>>),
}

async fn enter_single_flight<'a>(map: &'a SingleFlightMap, key: String) -> SingleFlightSlot<'a> {
    let mut guard = map.lock().await;
    if let Some(rx) = guard.get(&key) {
        return SingleFlightSlot::Follower(rx.clone());
    }
    let (tx, rx) = watch::channel(None);
    guard.insert(key.clone(), rx);
    SingleFlightSlot::Leader(SingleFlightLeader {
        map,
        key,
        tx: Some(tx),
    })
}

async fn await_follower(mut rx: watch::Receiver<Option<SingleFlightResult>>) -> Result<PathBuf> {
    let value = rx
        .wait_for(|v| v.is_some())
        .await
        .map_err(|_| anyhow::anyhow!("single-flight leader dropped without result"))?
        .clone()
        .ok_or_else(|| anyhow::anyhow!("single-flight empty result"))?;
    value.map_err(|msg| anyhow::anyhow!("{msg}"))
}

struct InUseGuard {
    index: Arc<Mutex<CacheIndex>>,
    path: PathBuf,
}

impl Drop for InUseGuard {
    fn drop(&mut self) {
        let index = self.index.clone();
        let path = self.path.clone();
        if let Ok(mut guard) = index.try_lock() {
            guard.release_in_use(&path);
        } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let mut guard = index.lock().await;
                guard.release_in_use(&path);
            });
        }
    }
}

struct TempFileGuard(Option<PathBuf>);

impl TempFileGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Bounded temporary disk cache (`raw/` + `windows/`) for H.264/AAC MP4 playback windows
/// and reusable raw segment downloads with LRU/TTL eviction and single-flight deduplication.
pub struct PlaybackCache {
    config: RecordingPlaybackConfig,
    raw_dir: PathBuf,
    windows_dir: PathBuf,
    tmp_dir: PathBuf,
    transcoder: Arc<dyn MediaTranscoder>,
    index: Arc<Mutex<CacheIndex>>,
    window_inflight: SingleFlightMap,
    raw_inflight: SingleFlightMap,
}

impl PlaybackCache {
    pub fn new(config: RecordingPlaybackConfig) -> Self {
        Self::with_transcoder(config, Arc::new(FfmpegMediaTranscoder))
    }

    pub fn with_transcoder(
        config: RecordingPlaybackConfig,
        transcoder: Arc<dyn MediaTranscoder>,
    ) -> Self {
        let root = PathBuf::from(&config.cache_dir);
        let raw_dir = root.join("raw");
        let windows_dir = root.join("windows");
        let tmp_dir = root.join("tmp");

        if let Err(err) = std::fs::create_dir_all(&raw_dir)
            .and_then(|_| std::fs::create_dir_all(&windows_dir))
            .and_then(|_| std::fs::create_dir_all(&tmp_dir))
        {
            tracing::warn!(
                "Failed to create playback cache directories under {:?}: {}",
                root,
                err
            );
        }

        let mut index = CacheIndex::default();
        cleanup_startup_dir(&root, &raw_dir, &windows_dir, &tmp_dir, &config, &mut index);

        Self {
            config,
            raw_dir,
            windows_dir,
            tmp_dir,
            transcoder,
            index: Arc::new(Mutex::new(index)),
            window_inflight: Mutex::new(HashMap::new()),
            raw_inflight: Mutex::new(HashMap::new()),
        }
    }

    pub fn config(&self) -> &RecordingPlaybackConfig {
        &self.config
    }

    fn ttl_duration(&self) -> Option<StdDuration> {
        (self.config.cache_ttl_minutes > 0)
            .then(|| StdDuration::from_secs(self.config.cache_ttl_minutes * 60))
    }

    fn max_bytes(&self) -> u64 {
        self.config.cache_max_mb.saturating_mul(1024 * 1024)
    }

    fn window_path_for_key(&self, window_key: &str) -> PathBuf {
        self.windows_dir.join(format!("{window_key}.mp4"))
    }

    fn find_existing_raw_path(&self, raw_key: &str) -> Option<PathBuf> {
        for ext in ["dav", "mp4"] {
            let candidate = self.raw_dir.join(format!("{raw_key}.{ext}"));
            if candidate.exists() {
                return Some(candidate);
            }
        }
        None
    }

    async fn check_cached_path(&self, path: &Path) -> Option<PathBuf> {
        let meta = match tokio::fs::metadata(path).await {
            Ok(m) if m.is_file() && m.len() > 0 => m,
            _ => {
                let mut idx = self.index.lock().await;
                idx.entries.remove(path);
                return None;
            }
        };

        let ttl = self.ttl_duration();
        let mut idx = self.index.lock().await;
        if let Some(entry) = idx.entries.get(path).cloned() {
            let expired = ttl
                .map(|limit| {
                    entry.last_accessed.elapsed() > limit
                        || entry
                            .last_accessed_sys
                            .elapsed()
                            .map(|e| e > limit)
                            .unwrap_or(false)
                })
                .unwrap_or(false);
            if expired {
                let is_in_use = idx.in_use.get(path).copied().unwrap_or(0) > 0;
                if !is_in_use {
                    idx.entries.remove(path);
                    drop(idx);
                    tokio::fs::remove_file(path).await.ok();
                    return None;
                }
            }
            idx.touch(path);
            return Some(path.to_path_buf());
        }

        // File exists on disk without index entry (e.g., created externally): verify mtime TTL
        let expired = ttl
            .and_then(|limit| meta.modified().ok()?.elapsed().ok().map(|e| e > limit))
            .unwrap_or(false);
        if expired {
            drop(idx);
            tokio::fs::remove_file(path).await.ok();
            return None;
        }

        idx.insert_or_touch(path.to_path_buf(), meta.len());
        Some(path.to_path_buf())
    }

    async fn register_and_evict(&self, path: PathBuf, size_bytes: u64) {
        let to_delete = {
            let mut idx = self.index.lock().await;
            idx.insert_or_touch(path.clone(), size_bytes);
            self.collect_evictions_locked(&mut idx, Some(&path))
        };
        for p in to_delete {
            tokio::fs::remove_file(&p).await.ok();
        }
    }

    /// Runs TTL expiration and LRU quota eviction across cached `raw/` and `windows/` files.
    pub async fn evict_expired_and_enforce_quota(&self) {
        let to_delete = {
            let mut idx = self.index.lock().await;
            self.collect_evictions_locked(&mut idx, None)
        };
        for p in to_delete {
            tokio::fs::remove_file(&p).await.ok();
        }
    }

    fn collect_evictions_locked(
        &self,
        idx: &mut CacheIndex,
        protected: Option<&Path>,
    ) -> Vec<PathBuf> {
        let mut removed = Vec::new();
        let ttl = self.ttl_duration();

        // 1. Evict expired TTL entries first
        if let Some(limit) = ttl {
            let expired_keys: Vec<PathBuf> = idx
                .entries
                .values()
                .filter(|entry| {
                    protected != Some(entry.path.as_path())
                        && idx.in_use.get(&entry.path).copied().unwrap_or(0) == 0
                        && (entry.last_accessed.elapsed() > limit
                            || entry
                                .last_accessed_sys
                                .elapsed()
                                .map(|e| e > limit)
                                .unwrap_or(false))
                })
                .map(|entry| entry.path.clone())
                .collect();

            for path in expired_keys {
                idx.entries.remove(&path);
                removed.push(path);
            }
        }

        // 2. Evict least-recently-used entries until total_bytes <= cache_max_mb
        let max_bytes = self.max_bytes();
        let mut total = idx.total_bytes();
        if total > max_bytes {
            let mut candidates: Vec<CacheEntry> = idx
                .entries
                .values()
                .filter(|entry| {
                    protected != Some(entry.path.as_path())
                        && idx.in_use.get(&entry.path).copied().unwrap_or(0) == 0
                })
                .cloned()
                .collect();

            candidates.sort_by_key(|e| (e.last_accessed, e.seq));

            for entry in candidates {
                if total <= max_bytes {
                    break;
                }
                total = total.saturating_sub(entry.size_bytes);
                idx.entries.remove(&entry.path);
                removed.push(entry.path);
            }
        }

        removed
    }

    async fn acquire_raw_for_window(
        &self,
        camera_id: CameraId,
        segment: &RecordingSegment,
        win_start: DateTime<Utc>,
        win_end: DateTime<Utc>,
        api_client: &Arc<dyn ApiCameraClient>,
    ) -> Result<(PathBuf, bool, Option<String>, Option<InUseGuard>)> {
        let raw_key = raw_segment_key(camera_id, segment);

        // Fast check for reusable cached raw segment
        if let Some(existing) = self.find_existing_raw_path(&raw_key)
            && let Some(valid) = self.check_cached_path(&existing).await
        {
            let mut idx = self.index.lock().await;
            idx.acquire_in_use(&valid);
            let guard = InUseGuard {
                index: self.index.clone(),
                path: valid.clone(),
            };
            return Ok((valid, true, None, Some(guard)));
        }

        // Single-flight raw download keyed by segment (Dahua/Hikvision reuse) or window (if bounded)
        let sf_key = format!("raw_{raw_key}");
        match enter_single_flight(&self.raw_inflight, sf_key).await {
            SingleFlightSlot::Follower(rx) => {
                // Another task is downloading the same segment; wait for it, then check if reusable
                let path = await_follower(rx).await?;
                if path.starts_with(&self.raw_dir)
                    && let Some(valid) = self.check_cached_path(&path).await
                {
                    let mut idx = self.index.lock().await;
                    idx.acquire_in_use(&valid);
                    let guard = InUseGuard {
                        index: self.index.clone(),
                        path: valid.clone(),
                    };
                    return Ok((valid, true, None, Some(guard)));
                }
                // Non-reusable (e.g. XMeye bounded) -> download our own bounded slice
                self.download_bounded_temp(segment, win_start, win_end, api_client)
                    .await
            }
            SingleFlightSlot::Leader(leader) => {
                if let Some(existing) = self.find_existing_raw_path(&raw_key)
                    && let Some(valid) = self.check_cached_path(&existing).await
                {
                    let mut idx = self.index.lock().await;
                    idx.acquire_in_use(&valid);
                    let guard = InUseGuard {
                        index: self.index.clone(),
                        path: valid.clone(),
                    };
                    drop(idx);
                    leader.finish(Ok(valid.clone())).await;
                    return Ok((valid, true, None, Some(guard)));
                }

                let tmp_stem = self
                    .tmp_dir
                    .join(format!("dl_{}_{}", raw_key, unique_suffix()));
                let tmp_stem_str = tmp_stem.to_string_lossy().into_owned();
                let res = api_client
                    .download_recording_segment_raw(segment, win_start, win_end, &tmp_stem_str)
                    .await;

                match res {
                    Ok(downloaded) => {
                        let downloaded_path = PathBuf::from(&downloaded.file_path);
                        if downloaded.covers_full_segment {
                            let ext = downloaded_path
                                .extension()
                                .and_then(|e| e.to_str())
                                .unwrap_or("dav");
                            let final_raw = self.raw_dir.join(format!("{raw_key}.{ext}"));
                            let tmp_raw_target = self.raw_dir.join(format!("{raw_key}.{ext}.tmp"));
                            if let Err(err) =
                                tokio::fs::rename(&downloaded_path, &tmp_raw_target).await
                            {
                                // Fallback copy+remove across filesystems if ever needed
                                tokio::fs::copy(&downloaded_path, &tmp_raw_target)
                                    .await
                                    .with_context(|| {
                                        format!("failed to stage raw file to cache: {err}")
                                    })?;
                                tokio::fs::remove_file(&downloaded_path).await.ok();
                            }
                            tokio::fs::rename(&tmp_raw_target, &final_raw).await?;
                            let size_bytes = tokio::fs::metadata(&final_raw)
                                .await
                                .map(|m| m.len())
                                .unwrap_or(0);
                            {
                                let mut idx = self.index.lock().await;
                                idx.acquire_in_use(&final_raw);
                            }
                            self.register_and_evict(final_raw.clone(), size_bytes).await;
                            let guard = InUseGuard {
                                index: self.index.clone(),
                                path: final_raw.clone(),
                            };
                            leader.finish(Ok(final_raw.clone())).await;
                            Ok((final_raw, true, downloaded.input_format, Some(guard)))
                        } else {
                            // Non-reusable bounded raw download (XMeye): do not cache in raw/
                            leader.finish(Ok(downloaded_path.clone())).await;
                            Ok((downloaded_path, false, downloaded.input_format, None))
                        }
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        leader.finish(Err(msg)).await;
                        Err(err)
                    }
                }
            }
        }
    }

    async fn download_bounded_temp(
        &self,
        segment: &RecordingSegment,
        win_start: DateTime<Utc>,
        win_end: DateTime<Utc>,
        api_client: &Arc<dyn ApiCameraClient>,
    ) -> Result<(PathBuf, bool, Option<String>, Option<InUseGuard>)> {
        let tmp_stem = self.tmp_dir.join(format!("bounded_{}", unique_suffix()));
        let downloaded = api_client
            .download_recording_segment_raw(
                segment,
                win_start,
                win_end,
                &tmp_stem.to_string_lossy(),
            )
            .await?;
        Ok((
            PathBuf::from(downloaded.file_path),
            downloaded.covers_full_segment,
            downloaded.input_format,
            None,
        ))
    }

    /// Returns a cached browser-compatible H.264/AAC MP4 window path, downloading and
    /// transcoding/remuxing on cache miss with per-key single-flight deduplication.
    pub async fn get_or_prepare_window(
        &self,
        camera_id: CameraId,
        segment: &RecordingSegment,
        win_start: DateTime<Utc>,
        win_end: DateTime<Utc>,
        api_client: &Arc<dyn ApiCameraClient>,
    ) -> Result<PathBuf> {
        let win_key = window_cache_key(camera_id, segment, win_start, win_end);
        let final_win_path = self.window_path_for_key(&win_key);

        if let Some(hit) = self.check_cached_path(&final_win_path).await {
            return Ok(hit);
        }

        match enter_single_flight(&self.window_inflight, win_key.clone()).await {
            SingleFlightSlot::Follower(rx) => await_follower(rx).await,
            SingleFlightSlot::Leader(leader) => {
                if let Some(hit) = self.check_cached_path(&final_win_path).await {
                    leader.finish(Ok(hit.clone())).await;
                    return Ok(hit);
                }

                let work_result = self
                    .prepare_window_uncached(
                        camera_id,
                        segment,
                        win_start,
                        win_end,
                        &final_win_path,
                        api_client,
                    )
                    .await;

                match work_result {
                    Ok(path) => {
                        leader.finish(Ok(path.clone())).await;
                        Ok(path)
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        leader.finish(Err(msg)).await;
                        Err(err)
                    }
                }
            }
        }
    }

    async fn transcode_raw_slice(
        &self,
        camera_id: CameraId,
        segment: &RecordingSegment,
        slice_start: DateTime<Utc>,
        slice_end: DateTime<Utc>,
        output_path: &Path,
        api_client: &Arc<dyn ApiCameraClient>,
    ) -> Result<()> {
        let (raw_path, covers_full_segment, input_format, _raw_in_use_guard) = self
            .acquire_raw_for_window(camera_id, segment, slice_start, slice_end, api_client)
            .await?;

        let mut bounded_cleanup = TempFileGuard((!covers_full_segment).then(|| raw_path.clone()));

        let offset_secs = if covers_full_segment {
            ((slice_start - segment.begin).num_milliseconds().max(0)) as f64 / 1000.0
        } else {
            0.0
        };
        let duration_secs = ((slice_end - slice_start).num_milliseconds().max(500)) as f64 / 1000.0;

        self.transcoder
            .transcode_to_mp4(
                &raw_path,
                output_path,
                input_format.as_deref(),
                offset_secs,
                duration_secs,
            )
            .await?;

        if !covers_full_segment {
            bounded_cleanup.disarm();
            tokio::fs::remove_file(&raw_path).await.ok();
        }

        Ok(())
    }

    async fn prepare_window_uncached(
        &self,
        camera_id: CameraId,
        segment: &RecordingSegment,
        win_start: DateTime<Utc>,
        win_end: DateTime<Utc>,
        final_win_path: &Path,
        api_client: &Arc<dyn ApiCameraClient>,
    ) -> Result<PathBuf> {
        let tmp_win_path = self.windows_dir.join(format!(
            "{}.{}.tmp",
            final_win_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("window"),
            unique_suffix()
        ));
        let mut tmp_win_guard = TempFileGuard(Some(tmp_win_path.clone()));

        self.transcode_raw_slice(
            camera_id,
            segment,
            win_start,
            win_end,
            &tmp_win_path,
            api_client,
        )
        .await?;

        tokio::fs::rename(&tmp_win_path, final_win_path).await?;
        tmp_win_guard.disarm();

        let size_bytes = tokio::fs::metadata(final_win_path)
            .await
            .map(|m| m.len())
            .unwrap_or(0);
        self.register_and_evict(final_win_path.to_path_buf(), size_bytes)
            .await;

        Ok(final_win_path.to_path_buf())
    }

    /// Exports a single-segment faststart H.264/AAC MP4 clip into `tmp/` while reusing any
    /// cached raw segment already stored in `raw/`. Caller is responsible for removing the
    /// returned temporary file once streamed or read.
    pub async fn export_clip_mp4(
        &self,
        camera_id: CameraId,
        segment: &RecordingSegment,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
        api_client: &Arc<dyn ApiCameraClient>,
    ) -> Result<PathBuf> {
        let clip_path = self
            .tmp_dir
            .join(format!("clip_cam{camera_id}_{}.mp4", unique_suffix()));
        let mut clip_guard = TempFileGuard(Some(clip_path.clone()));

        self.transcode_raw_slice(camera_id, segment, start, end, &clip_path, api_client)
            .await?;

        clip_guard.disarm();
        Ok(clip_path)
    }
}

fn fnv1a_64_hex(parts: &[&str]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for part in parts {
        for byte in part.as_bytes() {
            hash ^= u64::from(*byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn raw_segment_key(camera_id: CameraId, segment: &RecordingSegment) -> String {
    let begin_s = segment.begin.timestamp_millis().to_string();
    let end_s = segment.end.timestamp_millis().to_string();
    let hash = fnv1a_64_hex(&[&segment.name, &begin_s, &end_s]);
    format!("cam{camera_id}_{hash}")
}

fn window_cache_key(
    camera_id: CameraId,
    segment: &RecordingSegment,
    win_start: DateTime<Utc>,
    win_end: DateTime<Utc>,
) -> String {
    let seg_b = segment.begin.timestamp_millis().to_string();
    let seg_e = segment.end.timestamp_millis().to_string();
    let win_b = win_start.timestamp_millis().to_string();
    let win_e = win_end.timestamp_millis().to_string();
    let hash = fnv1a_64_hex(&[&segment.name, &seg_b, &seg_e, &win_b, &win_e]);
    format!("cam{camera_id}_{hash}")
}

fn unique_suffix() -> u128 {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed) as u128;
    nanos ^ (seq << 64)
}

fn is_stale_temp_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    name.ends_with(".tmp") || name.ends_with(".h265part")
}

fn cleanup_startup_dir(
    root: &Path,
    raw_dir: &Path,
    windows_dir: &Path,
    tmp_dir: &Path,
    config: &RecordingPlaybackConfig,
    index: &mut CacheIndex,
) {
    let ttl = (config.cache_ttl_minutes > 0)
        .then(|| StdDuration::from_secs(config.cache_ttl_minutes * 60));

    // Clean tmp_dir completely and any stale .tmp/.h265part files in root
    for dir in [root, tmp_dir] {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.is_file() && (dir == tmp_dir || is_stale_temp_file(&p)) {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
    }

    // Scan raw_dir and windows_dir for stale temp files, expired TTL entries, and existing valid items
    for dir in [raw_dir, windows_dir] {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            if is_stale_temp_file(&path) {
                let _ = std::fs::remove_file(&path);
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let modified = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let expired = ttl
                .and_then(|limit| modified.elapsed().ok().map(|e| e > limit))
                .unwrap_or(false);
            if expired {
                let _ = std::fs::remove_file(&path);
                continue;
            }

            let seq = index.next_sequence();
            let elapsed_since_mod = modified.elapsed().unwrap_or(StdDuration::ZERO);
            let approx_instant = Instant::now()
                .checked_sub(elapsed_since_mod)
                .unwrap_or_else(Instant::now);
            index.entries.insert(
                path.clone(),
                CacheEntry {
                    path,
                    size_bytes: meta.len(),
                    last_accessed: approx_instant,
                    last_accessed_sys: modified,
                    seq,
                },
            );
        }
    }

    // Enforce max_mb ceiling on startup too
    let max_bytes = config.cache_max_mb.saturating_mul(1024 * 1024);
    let mut total = index.total_bytes();
    if total > max_bytes {
        let mut items: Vec<CacheEntry> = index.entries.values().cloned().collect();
        items.sort_by_key(|e| (e.last_accessed, e.seq));
        for item in items {
            if total <= max_bytes {
                break;
            }
            total = total.saturating_sub(item.size_bytes);
            index.entries.remove(&item.path);
            let _ = std::fs::remove_file(&item.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::domain::camera::{RawRecordingDownload, Recording, RecordingSummary};
    use chrono::{Duration, TimeZone};
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct CountingMockApiClient {
        downloads: AtomicUsize,
        covers_full_segment: bool,
        delay_ms: u64,
    }

    #[async_trait]
    impl ApiCameraClient for CountingMockApiClient {
        async fn init(&mut self, _: Option<String>, _: Option<String>, _: Option<String>) {}
        async fn get_recordings(&self, _: DateTime<Utc>, _: Duration) -> Result<Vec<Recording>> {
            Ok(vec![])
        }
        async fn get_recordings_range(
            &self,
            _: DateTime<Utc>,
            _: DateTime<Utc>,
        ) -> Result<Vec<RecordingSegment>> {
            Ok(vec![])
        }
        async fn get_recording_summary(
            &self,
            _: Option<DateTime<Utc>>,
            _: Option<DateTime<Utc>>,
        ) -> Result<RecordingSummary> {
            Ok(RecordingSummary::default())
        }
        async fn get_recording_list(&self, _: DateTime<Utc>, _: Duration) -> Result<Vec<Recording>> {
            Ok(vec![])
        }
        async fn download_recording(
            &self,
            _: &[Recording],
            _: DateTime<Utc>,
            _: Duration,
            _: String,
        ) -> Result<String> {
            anyhow::bail!("unused")
        }
        async fn download_recording_segment_raw(
            &self,
            _segment: &RecordingSegment,
            _window_start: DateTime<Utc>,
            _window_end: DateTime<Utc>,
            target_stem: &str,
        ) -> Result<RawRecordingDownload> {
            self.downloads.fetch_add(1, Ordering::SeqCst);
            if self.delay_ms > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(self.delay_ms)).await;
            }
            let ext = if self.covers_full_segment { "dav" } else { "h265x" };
            let path = format!("{target_stem}.{ext}");
            if let Some(parent) = Path::new(&path).parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(&path, vec![0xAAu8; 512]).await?;
            Ok(RawRecordingDownload {
                file_path: path,
                covers_full_segment: self.covers_full_segment,
                input_format: if self.covers_full_segment {
                    None
                } else {
                    Some("hevc".to_string())
                },
            })
        }
        async fn set_optical_zoom(&self, _: u8) -> Result<()> {
            Ok(())
        }
        async fn reboot(&self) -> Result<()> {
            Ok(())
        }
    }

    struct CountingTranscoder {
        calls: AtomicUsize,
        payload_bytes: usize,
        last_offset_secs: std::sync::Mutex<Option<f64>>,
    }

    #[async_trait]
    impl MediaTranscoder for CountingTranscoder {
        async fn transcode_to_mp4(
            &self,
            _input: &Path,
            output: &Path,
            _input_format: Option<&str>,
            offset_secs: f64,
            _duration_secs: f64,
        ) -> Result<()> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            *self.last_offset_secs.lock().unwrap() = Some(offset_secs);
            tokio::fs::write(output, vec![0x55u8; self.payload_bytes]).await?;
            Ok(())
        }
    }

    fn temp_cache_dir(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "oet_playback_cache_{tag}_{}",
            unique_suffix()
        ))
    }

    #[tokio::test]
    async fn startup_cleans_stale_tmp_and_expired_ttl_entries() {
        let dir = temp_cache_dir("startup");
        std::fs::create_dir_all(dir.join("raw")).unwrap();
        std::fs::create_dir_all(dir.join("windows")).unwrap();
        std::fs::create_dir_all(dir.join("tmp")).unwrap();

        let stale_tmp = dir.join("windows/abc.mp4.tmp");
        let stale_part = dir.join("tmp/xyz.h265part");
        std::fs::write(&stale_tmp, b"partial").unwrap();
        std::fs::write(&stale_part, b"part").unwrap();

        let cfg = RecordingPlaybackConfig {
            cache_dir: dir.to_string_lossy().into_owned(),
            cache_ttl_minutes: 30,
            ..Default::default()
        };
        let _cache = PlaybackCache::new(cfg);

        assert!(!stale_tmp.exists());
        assert!(!stale_part.exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn single_flight_deduplicates_concurrent_window_requests_and_reuses_raw_segment() {
        let dir = temp_cache_dir("singleflight");
        let cfg = RecordingPlaybackConfig {
            cache_dir: dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let transcoder = Arc::new(CountingTranscoder {
            calls: AtomicUsize::new(0),
            payload_bytes: 1024,
            last_offset_secs: std::sync::Mutex::new(None),
        });
        let cache = Arc::new(PlaybackCache::with_transcoder(cfg, transcoder.clone()));
        let api_concrete = Arc::new(CountingMockApiClient {
            downloads: AtomicUsize::new(0),
            covers_full_segment: true,
            delay_ms: 40,
        });
        let api: Arc<dyn ApiCameraClient> = api_concrete.clone();

        let seg = RecordingSegment::new(
            "/mnt/sd/long.dav",
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 30, 0).unwrap(),
            50.0,
        );
        let w1_start = seg.begin;
        let w1_end = seg.begin + Duration::seconds(120);

        let (r1, r2, r3) = tokio::join!(
            cache.get_or_prepare_window(1, &seg, w1_start, w1_end, &api),
            cache.get_or_prepare_window(1, &seg, w1_start, w1_end, &api),
            cache.get_or_prepare_window(1, &seg, w1_start, w1_end, &api),
        );
        let p1 = r1.unwrap();
        assert_eq!(p1, r2.unwrap());
        assert_eq!(p1, r3.unwrap());
        assert_eq!(api_concrete.downloads.load(Ordering::SeqCst), 1);
        assert_eq!(transcoder.calls.load(Ordering::SeqCst), 1);

        // Second window inside the same Dahua/Hikvision segment reuses cached raw without downloading again
        let w2_start = seg.begin + Duration::seconds(120);
        let w2_end = seg.begin + Duration::seconds(240);
        let p2 = cache
            .get_or_prepare_window(1, &seg, w2_start, w2_end, &api)
            .await
            .unwrap();
        assert_ne!(p1, p2);
        assert_eq!(api_concrete.downloads.load(Ordering::SeqCst), 1);
        assert_eq!(transcoder.calls.load(Ordering::SeqCst), 2);
        assert_eq!(*transcoder.last_offset_secs.lock().unwrap(), Some(120.0));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn xmeye_bounded_raw_is_not_reused_across_windows_and_uses_zero_offset() {
        let dir = temp_cache_dir("xmeye");
        let cfg = RecordingPlaybackConfig {
            cache_dir: dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let transcoder = Arc::new(CountingTranscoder {
            calls: AtomicUsize::new(0),
            payload_bytes: 1024,
            last_offset_secs: std::sync::Mutex::new(None),
        });
        let cache = Arc::new(PlaybackCache::with_transcoder(cfg, transcoder.clone()));
        let api_concrete = Arc::new(CountingMockApiClient {
            downloads: AtomicUsize::new(0),
            covers_full_segment: false,
            delay_ms: 0,
        });
        let api: Arc<dyn ApiCameraClient> = api_concrete.clone();

        let seg = RecordingSegment::new(
            "/idea0/001.h264",
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 30, 0).unwrap(),
            50.0,
        );
        let w2_start = seg.begin + Duration::seconds(120);
        let w2_end = seg.begin + Duration::seconds(240);

        cache
            .get_or_prepare_window(1, &seg, w2_start, w2_end, &api)
            .await
            .unwrap();
        assert_eq!(api_concrete.downloads.load(Ordering::SeqCst), 1);
        assert_eq!(*transcoder.last_offset_secs.lock().unwrap(), Some(0.0));
        // Bounded raw files are deleted rather than kept in raw/
        assert_eq!(std::fs::read_dir(dir.join("raw")).unwrap().count(), 0);

        let w3_start = seg.begin + Duration::seconds(240);
        let w3_end = seg.begin + Duration::seconds(360);
        cache
            .get_or_prepare_window(1, &seg, w3_start, w3_end, &api)
            .await
            .unwrap();
        assert_eq!(api_concrete.downloads.load(Ordering::SeqCst), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn lru_eviction_enforces_cache_max_mb_ceiling() {
        let dir = temp_cache_dir("lru");
        // 1 MB ceiling; each transcoded window is 600 KB
        let cfg = RecordingPlaybackConfig {
            cache_dir: dir.to_string_lossy().into_owned(),
            cache_max_mb: 1,
            cache_ttl_minutes: 30,
            ..Default::default()
        };
        let transcoder = Arc::new(CountingTranscoder {
            calls: AtomicUsize::new(0),
            payload_bytes: 600 * 1024,
            last_offset_secs: std::sync::Mutex::new(None),
        });
        let cache = Arc::new(PlaybackCache::with_transcoder(cfg, transcoder));
        let api: Arc<dyn ApiCameraClient> = Arc::new(CountingMockApiClient {
            downloads: AtomicUsize::new(0),
            covers_full_segment: false,
            delay_ms: 0,
        });

        let seg = RecordingSegment::new(
            "/idea0/lru.h264",
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 30, 0).unwrap(),
            50.0,
        );
        let p1 = cache
            .get_or_prepare_window(1, &seg, seg.begin, seg.begin + Duration::seconds(120), &api)
            .await
            .unwrap();
        let p2 = cache
            .get_or_prepare_window(
                1,
                &seg,
                seg.begin + Duration::seconds(120),
                seg.begin + Duration::seconds(240),
                &api,
            )
            .await
            .unwrap();

        // Total would be 1200 KB > 1 MB, so p1 must be evicted and p2 retained
        assert!(!p1.exists(), "oldest window p1 should be evicted");
        assert!(p2.exists(), "newest window p2 should remain");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn ttl_eviction_removes_expired_entries() {
        let dir = temp_cache_dir("ttl");
        let cfg = RecordingPlaybackConfig {
            cache_dir: dir.to_string_lossy().into_owned(),
            cache_max_mb: 500,
            cache_ttl_minutes: 1,
            ..Default::default()
        };
        let transcoder = Arc::new(CountingTranscoder {
            calls: AtomicUsize::new(0),
            payload_bytes: 512,
            last_offset_secs: std::sync::Mutex::new(None),
        });
        let cache = PlaybackCache::with_transcoder(cfg, transcoder);
        let api: Arc<dyn ApiCameraClient> = Arc::new(CountingMockApiClient {
            downloads: AtomicUsize::new(0),
            covers_full_segment: false,
            delay_ms: 0,
        });

        let seg = RecordingSegment::new(
            "/idea0/ttl.h264",
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 30, 0).unwrap(),
            10.0,
        );
        let p1 = cache
            .get_or_prepare_window(1, &seg, seg.begin, seg.begin + Duration::seconds(60), &api)
            .await
            .unwrap();
        assert!(p1.exists());

        // Age the entry past 1 minute in the index to verify TTL eviction deterministically
        {
            let mut idx = cache.index.lock().await;
            let entry = idx.entries.get_mut(&p1).unwrap();
            entry.last_accessed_sys = SystemTime::now() - StdDuration::from_secs(120);
        }

        cache.evict_expired_and_enforce_quota().await;
        assert!(!p1.exists(), "expired window should be evicted by TTL");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
