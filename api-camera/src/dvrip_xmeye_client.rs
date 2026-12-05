use std::path::Path;

use app_core::{
    domain::camera::{RawRecordingDownload, Recording, RecordingSegment, RecordingSummary},
    traits::api_camera_client::ApiCameraClient,
};
use async_trait::async_trait;
use chrono::{DateTime, Duration, FixedOffset, Local, NaiveDateTime, TimeZone, Utc};
use dvrip_rs::{Authentication, Connection, DVRIPCam, FileManagement, SystemInfo};
use serde_json::Value;

use crate::{MAX_FILES, ffmpeg_trim_and_convert, get_clip_interval, get_clip_interval_clamped};

// Implementation for XMEye-icSEE compatible chinese cameras. DvrIp is the protocol they use

const CAMERA_TIME_FORMAT: &str = "%Y-%m-%d %H:%M:%S";
const CHANNEL: u8 = 0;
const SEGMENT_TIMEOUT: tokio::time::Duration = tokio::time::Duration::from_secs(30);
const CONNECT_TIMEOUT: tokio::time::Duration = tokio::time::Duration::from_secs(10);

pub struct DvrIpXmeyeApiCameraClient {
    host: String,
    user: String,
    password: String,
}

fn normalize_host_for_xmeye(host: &str) -> String {
    let without_scheme = host
        .trim_start_matches("http://")
        .trim_start_matches("https://");
    without_scheme
        .split(':')
        .next()
        .unwrap_or(without_scheme)
        .to_string()
}

impl DvrIpXmeyeApiCameraClient {
    pub fn new(host: String, user: String, password: String) -> Self {
        let normalized_host = normalize_host_for_xmeye(&host);
        tracing::info!(
            "created new DvrIpXmeyeApiCameraClient in host: {} and username: {}",
            normalized_host,
            user
        );

        Self {
            host: normalized_host,
            user,
            password,
        }
    }

    async fn connect_and_login(&self) -> anyhow::Result<DVRIPCam> {
        let mut cam = DVRIPCam::new(self.host.clone());
        cam.connect(CONNECT_TIMEOUT).await?;
        cam.login(&self.user, &self.password).await?;
        Ok(cam)
    }
}

#[async_trait]
impl ApiCameraClient for DvrIpXmeyeApiCameraClient {
    async fn init(&mut self, host: Option<String>, user: Option<String>, password: Option<String>) {
        self.host = host.unwrap_or(self.host.clone());
        self.user = user.unwrap_or(self.user.clone());
        self.password = password.unwrap_or(self.password.clone());
    }

    async fn get_recordings(
        &self,
        time: chrono::DateTime<chrono::Utc>,
        clip_time: chrono::Duration,
    ) -> anyhow::Result<Vec<Recording>> {
        let mut recordings = Vec::new();
        let (start_time, end_time) = get_clip_interval(time, clip_time);

        let mut cam = self.connect_and_login().await?;
        let result = cam
            .list_local_files(
                chrono::DateTime::from(start_time),
                chrono::DateTime::from(end_time),
                "video",
                0,
            )
            .await;
        cam.close().await?;

        match result {
            Ok(files) => {
                tracing::info!("Found {} files.", files.len());

                for file in files.iter().take(MAX_FILES) {
                    let name = file
                        .get("FileName")
                        .and_then(|f| f.as_str())
                        .unwrap_or("Unknown")
                        .to_string();
                    let size_str = file
                        .get("FileLength")
                        .and_then(|s| s.as_str())
                        .unwrap_or("0");
                    let size =
                        u64::from_str_radix(size_str.trim_start_matches("0x"), 16).unwrap_or(0);
                    let size_mb = size as f64 / 1024.0;
                    let begin = file
                        .get("BeginTime")
                        .and_then(|t| t.as_str())
                        .unwrap_or("?")
                        .to_string();
                    let end = file
                        .get("EndTime")
                        .and_then(|t| t.as_str())
                        .unwrap_or("?")
                        .to_string();

                    recordings.push(Recording {
                        name,
                        size_mb,
                        begin,
                        end,
                    });
                }
            }
            Err(e) => anyhow::bail!("Error listing files: {}", e),
        }

        Ok(recordings)
    }

    async fn get_recordings_range(
        &self,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> anyhow::Result<Vec<RecordingSegment>> {
        if start >= end {
            return Ok(Vec::new());
        }

        let mut cam = self.connect_and_login().await?;
        let result = cam
            .list_local_files(DateTime::from(start), DateTime::from(end), "video", 0)
            .await;
        cam.close().await.ok();

        let files = result.map_err(|e| anyhow::anyhow!("Error listing files: {e}"))?;
        tracing::info!("XMeye range query found {} files.", files.len());
        Ok(normalize_xmeye_recordings(&files, None, start, end))
    }

    async fn get_recording_summary(
        &self,
        start_time: Option<DateTime<Utc>>,
        end_time: Option<DateTime<Utc>>,
    ) -> anyhow::Result<RecordingSummary> {
        let end = end_time.unwrap_or_else(Utc::now);
        let start = start_time.unwrap_or_else(|| end - Duration::days(30));

        let mut cam = self.connect_and_login().await?;
        let result = cam
            .list_local_files(
                chrono::DateTime::from(start),
                chrono::DateTime::from(end),
                "video",
                0,
            )
            .await;
        cam.close().await?;

        let files = result?;
        let total_files = files.len();
        let mut total_size_mb = 0.0;
        let mut first_begin = None;
        let mut last_end = None;

        for (i, file) in files.iter().enumerate() {
            let size_str = file
                .get("FileLength")
                .and_then(|s| s.as_str())
                .unwrap_or("0");
            let size = u64::from_str_radix(size_str.trim_start_matches("0x"), 16).unwrap_or(0);
            // FileLength in DVRIP is in KB, so dividing by 1024 gives MB.
            total_size_mb += size as f64 / 1024.0;

            if i == 0 {
                first_begin = file
                    .get("BeginTime")
                    .and_then(|t| t.as_str())
                    .map(|s| s.to_string());
            }
            if i == files.len() - 1 {
                last_end = file
                    .get("EndTime")
                    .and_then(|t| t.as_str())
                    .map(|s| s.to_string());
            }
        }

        Ok(RecordingSummary {
            total_files,
            total_size_mb,
            first_begin,
            last_end,
        })
    }

    async fn get_recording_list(
        &self,
        time: chrono::DateTime<chrono::Utc>,
        clip_time: chrono::Duration,
    ) -> anyhow::Result<Vec<Recording>> {
        let mut recordings = Vec::new();
        let (start_time, end_time) = get_clip_interval(time, clip_time);

        let mut cam = self.connect_and_login().await?;
        let result = cam
            .list_local_files(
                chrono::DateTime::from(start_time),
                chrono::DateTime::from(end_time),
                "video",
                0,
            )
            .await;
        cam.close().await?;

        match result {
            Ok(files) => {
                tracing::info!("Found {} files.", files.len());
                for file in files {
                    let name = file
                        .get("FileName")
                        .and_then(|f| f.as_str())
                        .unwrap_or("Unknown")
                        .to_string();
                    let size_str = file
                        .get("FileLength")
                        .and_then(|s| s.as_str())
                        .unwrap_or("0");
                    let size =
                        u64::from_str_radix(size_str.trim_start_matches("0x"), 16).unwrap_or(0);
                    let size_mb = size as f64 / 1024.0;
                    let begin = file
                        .get("BeginTime")
                        .and_then(|t| t.as_str())
                        .unwrap_or("?")
                        .to_string();
                    let end = file
                        .get("EndTime")
                        .and_then(|t| t.as_str())
                        .unwrap_or("?")
                        .to_string();

                    recordings.push(Recording {
                        name,
                        size_mb,
                        begin,
                        end,
                    });
                }
            }
            Err(e) => anyhow::bail!("Error listing files: {}", e),
        }

        Ok(recordings)
    }

    async fn download_recording(
        &self,
        recordings: &[Recording],
        event_time: DateTime<Utc>,
        clip_time: Duration,
        target_name: String,
    ) -> anyhow::Result<String> {
        if recordings.is_empty() {
            anyhow::bail!("no recordings to download");
        }

        let (start_time, end_time) = get_clip_interval_clamped(event_time, clip_time);

        let target_name_with_extension = self
            .download_window(recordings, event_time, start_time, end_time, &target_name)
            .await?;

        tracing::info!(
            "download_recording -> file {target_name_with_extension:?} downloaded from camera"
        );

        let total_seconds = (end_time - start_time).num_seconds().max(1);
        let output_file = format!("./{target_name}.mp4");

        if let Err(err) = ffmpeg_trim_and_convert(
            Path::new(&target_name_with_extension),
            Path::new(&output_file),
            Some("hevc"),
            0.0,
            total_seconds as f64,
            Some("hvc1"),
            false,
        )
        .await
        {
            tracing::error!("Error with ffmpeg or not installed: {:?}", err);
            Ok(target_name_with_extension)
        } else {
            tracing::info!(
                "file {output_file:?} succesfully codified with ffmpeg. deleting original file:{target_name_with_extension:?}"
            );
            tokio::fs::remove_file(&target_name_with_extension)
                .await
                .ok();
            Ok(output_file)
        }
    }

    async fn download_recording_segment_raw(
        &self,
        segment: &RecordingSegment,
        window_start: DateTime<Utc>,
        window_end: DateTime<Utc>,
        target_stem: &str,
    ) -> anyhow::Result<RawRecordingDownload> {
        let (clamp_begin, clamp_end) =
            compute_xmeye_bounded_window(segment.begin, segment.end, window_start, window_end)?;
        let clamp_begin_local = DateTime::<Local>::from(clamp_begin);
        let clamp_end_local = DateTime::<Local>::from(clamp_end);

        let final_path = format!("{target_stem}.h265x");
        let tmp_path = format!("{final_path}.tmp");
        if let Some(parent) = Path::new(&final_path).parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        let mut cam = self.connect_and_login().await?;
        let download_res = tokio::time::timeout(
            SEGMENT_TIMEOUT,
            cam.download_file_by_time(clamp_begin_local, clamp_end_local, CHANNEL, &tmp_path),
        )
        .await;
        let _ = tokio::time::timeout(std::time::Duration::from_secs(3), cam.close()).await;

        let got_bytes = match download_res {
            Ok(Ok(())) => tokio::fs::metadata(&tmp_path)
                .await
                .map(|m| m.len() > 0)
                .unwrap_or(false),
            Ok(Err(e)) => {
                tracing::warn!(
                    "XMeye download_recording_segment_raw error ({clamp_begin} - {clamp_end}): {e}"
                );
                tokio::fs::metadata(&tmp_path)
                    .await
                    .map(|m| m.len() > 0)
                    .unwrap_or(false)
            }
            Err(_elapsed) => {
                tracing::warn!(
                    "XMeye download_recording_segment_raw timeout ({SEGMENT_TIMEOUT:?}) for {clamp_begin} - {clamp_end}"
                );
                tokio::fs::metadata(&tmp_path)
                    .await
                    .map(|m| m.len() > 0)
                    .unwrap_or(false)
            }
        };

        if !got_bytes {
            tokio::fs::remove_file(&tmp_path).await.ok();
            anyhow::bail!("XMeye bounded window download produced no data");
        }

        tokio::fs::rename(&tmp_path, &final_path).await?;
        Ok(RawRecordingDownload {
            file_path: final_path,
            covers_full_segment: false,
            input_format: Some("hevc".to_string()),
        })
    }

    async fn set_optical_zoom(&self, _zoom: u8) -> anyhow::Result<()> {
        anyhow::bail!("not implemented");
    }

    async fn reboot(&self) -> anyhow::Result<()> {
        let mut cam = self.connect_and_login().await?;
        tracing::info!("reboot -> connected to XMeye/DVRIP camera");
        let result = cam.reboot().await;
        tracing::info!("reboot -> DVRIP result: {result:?}");

        match result {
            Ok(true) => {
                // Xmeye cameras take 5-10s to reboo, wait not to cancel reboot
                tokio::time::sleep(tokio::time::Duration::from_secs(5)).await;
                cam.close().await.ok();
                Ok(())
            }
            Ok(false) => {
                cam.close().await.ok();
                anyhow::bail!("DVRIP reboot command returned false/failed");
            }
            Err(e) => {
                cam.close().await.ok();
                anyhow::bail!("DVRIP reboot failed: {e}");
            }
        }
    }
}

impl DvrIpXmeyeApiCameraClient {
    async fn download_window(
        &self,
        recordings: &[Recording],
        event_time: DateTime<Utc>,
        start_time: DateTime<Utc>,
        end_time: DateTime<Utc>,
        target_name: &str,
    ) -> anyhow::Result<String> {
        let start_local: DateTime<Local> = DateTime::from(start_time);
        let end_local: DateTime<Local> = DateTime::from(end_time);
        let want_begin = start_local.naive_local();
        let want_end = end_local.naive_local();

        let mut sorted_segments: Vec<(NaiveDateTime, NaiveDateTime)> = recordings
            .iter()
            .filter_map(|r| {
                let seg_begin = NaiveDateTime::parse_from_str(&r.begin, CAMERA_TIME_FORMAT).ok()?;
                let seg_end = NaiveDateTime::parse_from_str(&r.end, CAMERA_TIME_FORMAT).ok()?;
                Some((seg_begin, seg_end))
            })
            .collect();
        sorted_segments.sort_by_key(|(begin, _)| *begin);

        if sorted_segments.is_empty() {
            anyhow::bail!("all segments has not a valid date");
        }

        let mut combined = Vec::new();
        let mut any_downloaded = false;

        // If there's an exact file that matches event_time or contains it, restrict the download
        // strictly to that segment to avoid downloading adjacent segments that share boundary timestamps.
        let local_offset = *event_time.with_timezone(&Local).offset();
        let target_segment = sorted_segments
            .iter()
            .find(|(begin, end)| {
                let seg_b = local_offset
                    .from_local_datetime(begin)
                    .single()
                    .map(|dt| dt.with_timezone(&Utc));
                let seg_e = local_offset
                    .from_local_datetime(end)
                    .single()
                    .map(|dt| dt.with_timezone(&Utc));
                if let (Some(b), Some(e)) = (seg_b, seg_e) {
                    b <= event_time && event_time < e
                } else {
                    false
                }
            })
            .copied();

        let segments_to_download: Vec<(NaiveDateTime, NaiveDateTime)> =
            if let Some(target) = target_segment {
                vec![target]
            } else {
                sorted_segments
            };

        for (idx, (seg_begin, seg_end)) in segments_to_download.into_iter().enumerate() {
            let clamp_begin = seg_begin.max(want_begin);
            let mut clamp_end = seg_end.min(want_end);

            if clamp_end == seg_end {
                // xmeye fix, stop 1 second before or it will be continue
                clamp_end -= Duration::seconds(1);
            }

            if clamp_begin >= clamp_end {
                continue;
            }

            let clamp_begin_local = Local.from_local_datetime(&clamp_begin).unwrap();
            let clamp_end_local = Local.from_local_datetime(&clamp_end).unwrap();
            let part_path = std::env::temp_dir().join(format!("{target_name}_{idx}.h265part"));
            let part_path_str = part_path.to_string_lossy().into_owned();

            let mut cam = match self.connect_and_login().await {
                Ok(cam) => cam,
                Err(e) => {
                    tracing::warn!(
                        "cannot connect to download segment {clamp_begin} - {clamp_end}: {e}"
                    );
                    continue;
                }
            };

            tracing::info!("downloading segment {clamp_begin} - {clamp_end}");
            let result = tokio::time::timeout(
                SEGMENT_TIMEOUT,
                cam.download_file_by_time(
                    clamp_begin_local,
                    clamp_end_local,
                    CHANNEL,
                    &part_path_str,
                ),
            )
            .await;

            match result {
                Ok(Ok(())) => {
                    let bytes = tokio::fs::read(&part_path).await?;
                    combined.extend_from_slice(&bytes);
                    tokio::fs::remove_file(&part_path).await.ok();
                    any_downloaded = true;
                }
                Ok(Err(e)) => {
                    tracing::warn!("cannot download segment {clamp_begin} - {clamp_end}: {e}");
                    if let Ok(bytes) = tokio::fs::read(&part_path).await
                        && !bytes.is_empty()
                    {
                        tracing::info!(
                            "using {} bytes before segment error {clamp_begin} - {clamp_end}",
                            bytes.len()
                        );
                        combined.extend_from_slice(&bytes);
                        any_downloaded = true;
                    }
                    tokio::fs::remove_file(&part_path).await.ok();
                }
                Err(_elapsed) => {
                    tracing::warn!(
                        "timeout ({SEGMENT_TIMEOUT:?}) downloading segment {clamp_begin} - {clamp_end}"
                    );
                    if let Ok(bytes) = tokio::fs::read(&part_path).await
                        && !bytes.is_empty()
                    {
                        tracing::info!(
                            "using {} bytes before segment timeout {clamp_begin} - {clamp_end}",
                            bytes.len()
                        );
                        combined.extend_from_slice(&bytes);
                        any_downloaded = true;
                    }
                    tokio::fs::remove_file(&part_path).await.ok();
                }
            }

            let _ = tokio::time::timeout(std::time::Duration::from_secs(3), cam.close()).await;
        }

        if !any_downloaded {
            anyhow::bail!("cannot download any segment");
        }

        let raw_path = format!("./{target_name}.h265x");
        tokio::fs::write(&raw_path, &combined).await?;
        Ok(raw_path)
    }
}

/// Computes the clamped `[begin, end]` download range for XMeye `download_file_by_time`,
/// applying the `clamp_end - 1s` workaround whenever the window reaches `seg_end` so
/// DVRIP cameras do not enter continuous live-streaming mode.
pub fn compute_xmeye_bounded_window(
    seg_begin: DateTime<Utc>,
    seg_end: DateTime<Utc>,
    window_start: DateTime<Utc>,
    window_end: DateTime<Utc>,
) -> anyhow::Result<(DateTime<Utc>, DateTime<Utc>)> {
    let clamp_begin = seg_begin.max(window_start);
    let mut clamp_end = seg_end.min(window_end);
    if clamp_end >= seg_end {
        clamp_end -= Duration::seconds(1);
    }
    if clamp_begin >= clamp_end {
        anyhow::bail!(
            "XMeye bounded window is empty after clamp_end - 1s (begin={clamp_begin}, end={clamp_end})"
        );
    }
    Ok((clamp_begin, clamp_end))
}

fn parse_xmeye_local_time(raw: &str, local_offset: Option<FixedOffset>) -> Option<DateTime<Utc>> {
    let naive = NaiveDateTime::parse_from_str(raw, CAMERA_TIME_FORMAT).ok()?;
    let dt = match local_offset {
        Some(offset) => offset.from_local_datetime(&naive).earliest()?.with_timezone(&Utc),
        None => Local.from_local_datetime(&naive).earliest()?.with_timezone(&Utc),
    };
    Some(dt)
}

fn normalize_xmeye_recordings(
    files: &[Value],
    local_offset: Option<FixedOffset>,
    range_start: DateTime<Utc>,
    range_end: DateTime<Utc>,
) -> Vec<RecordingSegment> {
    let mut segments: Vec<RecordingSegment> = files
        .iter()
        .filter_map(|file| {
            let name = file
                .get("FileName")
                .and_then(|f| f.as_str())
                .unwrap_or("Unknown")
                .to_string();
            let size_str = file
                .get("FileLength")
                .and_then(|s| s.as_str())
                .unwrap_or("0");
            let size_kb = u64::from_str_radix(size_str.trim_start_matches("0x"), 16).unwrap_or(0);
            let size_mb = size_kb as f64 / 1024.0;

            let begin_raw = file.get("BeginTime").and_then(|t| t.as_str())?;
            let end_raw = file.get("EndTime").and_then(|t| t.as_str())?;
            let begin = parse_xmeye_local_time(begin_raw, local_offset)?;
            let end = parse_xmeye_local_time(end_raw, local_offset)?;
            if end <= begin {
                return None;
            }

            let seg = RecordingSegment::new(name, begin, end, size_mb);
            seg.intersects(range_start, range_end).then_some(seg)
        })
        .collect();
    segments.sort_by_key(|s| s.begin);
    segments
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{FixedOffset, TimeZone};
    use serde_json::json;

    #[test]
    fn normalize_xmeye_recordings_returns_all_files_without_cap_in_utc() {
        let offset = FixedOffset::east_opt(3600).unwrap();
        let range_start = Utc.with_ymd_and_hms(2026, 12, 4, 0, 0, 0).unwrap();
        let range_end = Utc.with_ymd_and_hms(2026, 12, 4, 23, 59, 59).unwrap();

        // Create 8 files (> legacy MAX_FILES = 5) in reverse order to verify no cap and sorting
        let files: Vec<Value> = (0..8)
            .rev()
            .map(|i| {
                let hour = 10 + i;
                json!({
                    "FileName": format!("/idea0/2026-12-04/001/{hour:02}.00.00.h264"),
                    "FileLength": format!("0x{:X}", 1024 * (i + 1)),
                    "BeginTime": format!("2026-12-04 {hour:02}:00:00"),
                    "EndTime": format!("2026-12-04 {hour:02}:10:00")
                })
            })
            .collect();

        let segments = normalize_xmeye_recordings(&files, Some(offset), range_start, range_end);
        assert_eq!(segments.len(), 8);
        // First item corresponds to local 10:00 -> 09:00 UTC
        assert_eq!(
            segments[0].begin,
            Utc.with_ymd_and_hms(2026, 12, 4, 9, 0, 0).unwrap()
        );
        assert_eq!(
            segments[0].end,
            Utc.with_ymd_and_hms(2026, 12, 4, 9, 10, 0).unwrap()
        );
        assert_eq!(segments[0].duration_secs, 600);
        assert!((segments[0].size_mb - 1.0).abs() < 1e-6);
        assert_eq!(
            segments[7].begin,
            Utc.with_ymd_and_hms(2026, 12, 4, 16, 0, 0).unwrap()
        );
    }

    #[test]
    fn normalize_xmeye_recordings_filters_non_intersecting_and_invalid_entries() {
        let offset = FixedOffset::east_opt(0).unwrap();
        let range_start = Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap();
        let range_end = Utc.with_ymd_and_hms(2026, 12, 4, 12, 0, 0).unwrap();

        let files = vec![
            json!({
                "FileName": "before.h264",
                "FileLength": "0x400",
                "BeginTime": "2026-12-04 09:00:00",
                "EndTime": "2026-12-04 10:00:00"
            }),
            json!({
                "FileName": "invalid_date.h264",
                "FileLength": "0x400",
                "BeginTime": "?",
                "EndTime": "?"
            }),
            json!({
                "FileName": "inside.h264",
                "FileLength": "0x800",
                "BeginTime": "2026-12-04 11:30:00",
                "EndTime": "2026-12-04 12:15:00"
            }),
        ];

        let segments = normalize_xmeye_recordings(&files, Some(offset), range_start, range_end);
        assert_eq!(segments.len(), 1);
        assert_eq!(segments[0].name, "inside.h264");
        assert!((segments[0].size_mb - 2.0).abs() < 1e-6);
    }

    #[test]
    fn compute_xmeye_bounded_window_applies_clamp_end_minus_1s_at_segment_end() {
        let seg_begin = Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap();
        let seg_end = Utc.with_ymd_and_hms(2026, 12, 4, 10, 10, 0).unwrap();

        // When window ends at segment end, clamp_end - 1s is applied
        let (b1, e1) = compute_xmeye_bounded_window(
            seg_begin,
            seg_end,
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 8, 0).unwrap(),
            seg_end,
        )
        .unwrap();
        assert_eq!(b1, Utc.with_ymd_and_hms(2026, 12, 4, 10, 8, 0).unwrap());
        assert_eq!(e1, Utc.with_ymd_and_hms(2026, 12, 4, 10, 9, 59).unwrap());

        // When window ends strictly before segment end, no -1s adjustment
        let (b2, e2) = compute_xmeye_bounded_window(
            seg_begin,
            seg_end,
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 2, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 4, 0).unwrap(),
        )
        .unwrap();
        assert_eq!(b2, Utc.with_ymd_and_hms(2026, 12, 4, 10, 2, 0).unwrap());
        assert_eq!(e2, Utc.with_ymd_and_hms(2026, 12, 4, 10, 4, 0).unwrap());

        // Empty or 1s-exhausted window fails cleanly
        assert!(
            compute_xmeye_bounded_window(
                seg_begin,
                seg_end,
                Utc.with_ymd_and_hms(2026, 12, 4, 10, 9, 59).unwrap(),
                seg_end,
            )
            .is_err()
        );
    }
}
