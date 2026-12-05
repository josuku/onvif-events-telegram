use std::path::Path;

use anyhow::Context;
use chrono::{DateTime, Duration, Utc};

pub mod dahua_rpc_api_client;
pub mod dvrip_xmeye_client;
pub mod hikvision_isapi_client;

const MAX_FILES: usize = 5;
pub const MAX_DOWNLOAD_SECONDS: i64 = 600; // 10 minutes
pub const MAX_FILE_SIZE_BYTES: u64 = 49 * 1024 * 1024; // 49 MB to be safely within Telegram's 50 MB limit
const FFPROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
const FFMPEG_TRANSCODE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);

/// Stream codec metadata extracted via `ffprobe` for playback normalization.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaProbeInfo {
    pub video_codec: Option<String>,
    pub has_audio: bool,
}

#[derive(serde::Deserialize)]
struct FfprobeOutput {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
}

#[derive(serde::Deserialize)]
struct FfprobeStream {
    #[serde(default)]
    codec_type: String,
    #[serde(default)]
    codec_name: String,
}

/// Parses `ffprobe -show_entries stream=codec_type,codec_name -of json` output.
pub fn parse_ffprobe_streams_json(json_str: &str) -> anyhow::Result<MediaProbeInfo> {
    let parsed: FfprobeOutput =
        serde_json::from_str(json_str).context("failed to parse ffprobe JSON output")?;
    let video_codec = parsed
        .streams
        .iter()
        .find(|s| s.codec_type.eq_ignore_ascii_case("video"))
        .map(|s| s.codec_name.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let has_audio = parsed
        .streams
        .iter()
        .any(|s| s.codec_type.eq_ignore_ascii_case("audio"));
    Ok(MediaProbeInfo {
        video_codec,
        has_audio,
    })
}

/// Probes video codec and audio stream presence via `ffprobe` with an explicit timeout.
pub async fn probe_media_streams(
    input: &Path,
    input_format: Option<&str>,
) -> anyhow::Result<MediaProbeInfo> {
    let input_str = input
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("non-UTF8 input path: {input:?}"))?;
    let mut args: Vec<&str> = Vec::new();
    if let Some(fmt) = input_format {
        args.push("-f");
        args.push(fmt);
    }
    args.extend([
        "-v",
        "error",
        "-show_entries",
        "stream=codec_type,codec_name",
        "-of",
        "json",
        input_str,
    ]);

    let output = tokio::time::timeout(
        FFPROBE_TIMEOUT,
        tokio::process::Command::new("ffprobe")
            .args(&args)
            .output(),
    )
    .await
    .context("ffprobe timed out")?
    .context("cannot execute ffprobe")?;

    if !output.status.success() {
        anyhow::bail!(
            "ffprobe failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    parse_ffprobe_streams_json(&stdout)
}

/// Builds FFmpeg CLI arguments for generating a browser-ready H.264/AAC `+faststart` MP4.
pub fn build_playback_ffmpeg_args(
    input: &Path,
    output: &Path,
    input_format: Option<&str>,
    offset_secs: f64,
    duration_secs: f64,
    probe: &MediaProbeInfo,
    force_transcode: bool,
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(fmt) = input_format {
        args.push("-f".into());
        args.push(fmt.into());
    }
    if offset_secs > 0.05 {
        args.push("-ss".into());
        args.push(format!("{offset_secs:.3}"));
    }
    args.push("-i".into());
    args.push(input.to_string_lossy().into_owned());
    args.push("-t".into());
    args.push(format!("{duration_secs:.3}"));
    args.push("-map".into());
    args.push("0:v:0".into());

    let can_copy_h264 = !force_transcode && probe.video_codec.as_deref() == Some("h264");
    if can_copy_h264 {
        args.push("-c:v".into());
        args.push("copy".into());
    } else {
        args.push("-c:v".into());
        args.push("libx264".into());
        args.push("-preset".into());
        args.push("veryfast".into());
        args.push("-crf".into());
        args.push("23".into());
        args.push("-pix_fmt".into());
        args.push("yuv420p".into());
    }

    if probe.has_audio {
        args.push("-map".into());
        args.push("0:a:0?".into());
        args.push("-c:a".into());
        args.push("aac".into());
        args.push("-b:a".into());
        args.push("64k".into());
    } else {
        args.push("-an".into());
    }

    args.push("-avoid_negative_ts".into());
    args.push("make_zero".into());
    args.push("-movflags".into());
    args.push("+faststart".into());
    args.push("-f".into());
    args.push("mp4".into());
    args.push("-y".into());
    args.push(output.to_string_lossy().into_owned());
    args
}

/// Normalizes a raw vendor recording slice into a browser-compatible H.264/AAC `+faststart` MP4.
///
/// Uses `-c:v copy` when `ffprobe` confirms H.264, automatically falling back to `libx264`
/// (`veryfast`, CRF `23`) if stream copy fails or the input uses another codec (e.g. HEVC).
pub async fn transcode_playback_mp4(
    input: &Path,
    output: &Path,
    input_format: Option<&str>,
    offset_secs: f64,
    duration_secs: f64,
) -> anyhow::Result<()> {
    let probe = match probe_media_streams(input, input_format).await {
        Ok(info) => info,
        Err(err) => {
            tracing::warn!(
                "ffprobe failed for {:?} ({}); falling back to libx264 transcode",
                input,
                err
            );
            MediaProbeInfo {
                video_codec: input_format.map(str::to_ascii_lowercase),
                has_audio: false,
            }
        }
    };

    let duration_secs = duration_secs.max(0.5);
    let is_h264 = probe.video_codec.as_deref() == Some("h264");

    if is_h264 {
        let copy_args = build_playback_ffmpeg_args(
            input,
            output,
            input_format,
            offset_secs,
            duration_secs,
            &probe,
            false,
        );
        let copy_refs: Vec<&str> = copy_args.iter().map(String::as_str).collect();
        match run_ffmpeg_with_timeout(&copy_refs, FFMPEG_TRANSCODE_TIMEOUT).await {
            Ok(()) => {
                let non_empty = tokio::fs::metadata(output)
                    .await
                    .map(|m| m.len() > 0)
                    .unwrap_or(false);
                if non_empty {
                    return Ok(());
                }
                tracing::warn!("H.264 stream copy produced empty output; falling back to libx264");
            }
            Err(err) => {
                tracing::warn!(
                    "H.264 stream copy failed ({}); falling back to libx264",
                    err
                );
            }
        }
    }

    let transcode_args = build_playback_ffmpeg_args(
        input,
        output,
        input_format,
        offset_secs,
        duration_secs,
        &probe,
        true,
    );
    let transcode_refs: Vec<&str> = transcode_args.iter().map(String::as_str).collect();
    run_ffmpeg_with_timeout(&transcode_refs, FFMPEG_TRANSCODE_TIMEOUT).await
}

pub async fn run_ffmpeg_with_timeout(
    args: &[&str],
    timeout: std::time::Duration,
) -> anyhow::Result<()> {
    let result = tokio::time::timeout(
        timeout,
        tokio::process::Command::new("ffmpeg").args(args).output(),
    )
    .await
    .context("ffmpeg timed out")?
    .context("cannot execute ffmpeg")?;

    if !result.status.success() {
        anyhow::bail!(
            "error with ffmpeg: {}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    Ok(())
}

pub fn get_clip_interval(
    time: DateTime<Utc>,
    clip_time: Duration,
) -> (DateTime<Utc>, DateTime<Utc>) {
    let start_time = time - clip_time;
    let mut end_time = time + clip_time;
    if end_time > Utc::now() {
        end_time = Utc::now();
    }
    (start_time, end_time)
}

pub fn get_clip_interval_clamped(
    time: DateTime<Utc>,
    clip_time: Duration,
) -> (DateTime<Utc>, DateTime<Utc>) {
    let (start_time, mut end_time) = get_clip_interval(time, clip_time);
    let total_secs = (end_time - start_time).num_seconds();
    if total_secs > MAX_DOWNLOAD_SECONDS {
        end_time = start_time + Duration::seconds(MAX_DOWNLOAD_SECONDS);
        if end_time > Utc::now() {
            end_time = Utc::now();
        }
    }
    (start_time, end_time)
}

pub async fn run_ffmpeg(args: &[&str]) -> anyhow::Result<()> {
    run_ffmpeg_with_timeout(args, FFMPEG_TRANSCODE_TIMEOUT).await
}

#[allow(clippy::too_many_arguments)]
pub async fn ffmpeg_trim_and_convert(
    input: &Path,
    output: &Path,
    input_format: Option<&str>,
    offset_secs: f64,
    duration_secs: f64,
    video_tag: Option<&str>,
    has_audio: bool,
) -> anyhow::Result<()> {
    let input_str = input.to_str().unwrap();
    let output_str = output.to_str().unwrap();
    let offset_str = offset_secs.to_string();
    let duration_str = duration_secs.to_string();

    let common_prefix = || -> Vec<String> {
        let mut args = Vec::new();
        if let Some(fmt) = input_format {
            args.push("-f".into());
            args.push(fmt.into());
        }
        if offset_secs > 0.05 {
            args.push("-ss".into());
            args.push(offset_str.clone());
        }
        args.push("-i".into());
        args.push(input_str.into());
        args.push("-t".into());
        args.push(duration_str.clone());
        args
    };

    let common_suffix = || -> Vec<String> {
        let mut args = Vec::new();
        if has_audio {
            args.push("-c:a".into());
            args.push("aac".into());
            args.push("-b:a".into());
            args.push("64k".into());
        }
        args.push("-movflags".into());
        args.push("+faststart".into());
        args.push("-y".into());
        args.push(output_str.into());
        args
    };

    let mut fast_args = common_prefix();
    fast_args.push("-c:v".into());
    fast_args.push("copy".into());
    if let Some(tag) = video_tag {
        fast_args.push("-tag:v".into());
        fast_args.push(tag.into());
    }
    fast_args.extend(common_suffix());

    let fast_args_ref: Vec<&str> = fast_args.iter().map(String::as_str).collect();
    let fast_result = run_ffmpeg(&fast_args_ref).await;

    let fast_ok = fast_result.is_ok()
        && tokio::fs::metadata(output)
            .await
            .map(|m| m.len() > 0)
            .unwrap_or(false);

    if fast_ok {
        return Ok(());
    }

    tracing::warn!(
        "error doing fast remux ({:?}), trying to decoding as fallback",
        fast_result.err()
    );

    let mut fallback_args = common_prefix();
    fallback_args.push("-c:v".into());
    fallback_args.push("libx264".into());
    fallback_args.push("-preset".into());
    fallback_args.push("veryfast".into());
    fallback_args.push("-crf".into());
    fallback_args.push("23".into());
    fallback_args.extend(common_suffix());

    let fallback_args_ref: Vec<&str> = fallback_args.iter().map(String::as_str).collect();
    run_ffmpeg(&fallback_args_ref).await
}

pub async fn get_video_duration(video_path: &Path) -> anyhow::Result<f64> {
    let output = tokio::process::Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-show_entries",
            "format=duration",
            "-of",
            "default=noprint_wrappers=1:nokey=1",
            video_path.to_str().unwrap_or_default(),
        ])
        .output()
        .await
        .context("cannot execute ffprobe")?;

    if !output.status.success() {
        anyhow::bail!(
            "ffprobe failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    let out_str = String::from_utf8_lossy(&output.stdout);
    let dur = out_str
        .trim()
        .parse::<f64>()
        .context("failed to parse video duration from ffprobe")?;
    Ok(dur)
}

pub async fn split_video_if_needed(video_path: &Path) -> anyhow::Result<Vec<std::path::PathBuf>> {
    let metadata = tokio::fs::metadata(video_path)
        .await
        .with_context(|| format!("cannot get metadata for {video_path:?}"))?;
    let file_size = metadata.len();

    if file_size <= MAX_FILE_SIZE_BYTES {
        return Ok(vec![video_path.to_path_buf()]);
    }

    let duration_secs = match get_video_duration(video_path).await {
        Ok(d) if d > 1.0 => d,
        Ok(_) => anyhow::bail!("video duration is too short to split"),
        Err(e) => {
            tracing::warn!("could not probe duration for splitting: {e}");
            anyhow::bail!("cannot probe video duration for splitting: {e}");
        }
    };

    let num_parts = (file_size as f64 / MAX_FILE_SIZE_BYTES as f64).ceil() as u32 + 1;
    let num_parts = num_parts.max(2);
    let segment_time = (duration_secs / num_parts as f64).floor().max(1.0);

    let parent_dir = video_path.parent().unwrap_or_else(|| Path::new("."));
    let stem = video_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("video");
    let ext = video_path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("mp4");

    let segment_pattern = parent_dir
        .join(format!("{stem}_part%03d.{ext}"))
        .to_str()
        .unwrap()
        .to_string();
    let segment_time_str = format!("{segment_time:.2}");

    tracing::info!(
        "Splitting video {video_path:?} ({file_size} bytes, {duration_secs:.1}s) into {num_parts} parts (segment_time: {segment_time_str}s)"
    );

    let split_args = [
        "-i",
        video_path.to_str().unwrap(),
        "-c",
        "copy",
        "-map",
        "0",
        "-f",
        "segment",
        "-segment_time",
        &segment_time_str,
        "-reset_timestamps",
        "1",
        "-segment_format_options",
        "movflags=+faststart",
        "-y",
        &segment_pattern,
    ];

    run_ffmpeg(&split_args).await?;

    // Collect created part files matching {stem}_part*.{ext}
    let mut parts: Vec<std::path::PathBuf> = Vec::new();
    let mut read_dir = tokio::fs::read_dir(parent_dir).await?;
    let prefix = format!("{stem}_part");
    let extension = format!(".{ext}");

    while let Some(entry) = read_dir.next_entry().await? {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with(&prefix) && name_str.ends_with(&extension) {
            parts.push(entry.path());
        }
    }

    parts.sort();

    if parts.is_empty() {
        anyhow::bail!("ffmpeg segment completed but no split files were produced");
    }

    tracing::info!(
        "Successfully split {video_path:?} into {} files: {parts:?}",
        parts.len()
    );
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_ffprobe_streams_json_extracts_h264_and_audio() {
        let json = r#"{
            "streams": [
                { "codec_type": "video", "codec_name": "H264" },
                { "codec_type": "audio", "codec_name": "pcm_alaw" }
            ]
        }"#;
        let info = parse_ffprobe_streams_json(json).unwrap();
        assert_eq!(info.video_codec.as_deref(), Some("h264"));
        assert!(info.has_audio);
    }

    #[test]
    fn parse_ffprobe_streams_json_extracts_hevc_without_audio() {
        let json = r#"{
            "streams": [
                { "codec_type": "video", "codec_name": "hevc" },
                { "codec_type": "data", "codec_name": "bin_data" }
            ]
        }"#;
        let info = parse_ffprobe_streams_json(json).unwrap();
        assert_eq!(info.video_codec.as_deref(), Some("hevc"));
        assert!(!info.has_audio);
    }

    #[test]
    fn build_playback_ffmpeg_args_handles_h264_copy_hevc_transcode_and_audio() {
        let h264_audio = MediaProbeInfo {
            video_codec: Some("h264".to_string()),
            has_audio: true,
        };
        let copy_args = build_playback_ffmpeg_args(
            Path::new("/raw/seg.dav"),
            Path::new("/win/out.mp4.tmp"),
            None,
            12.5,
            120.0,
            &h264_audio,
            false,
        );
        assert!(copy_args.windows(2).any(|w| w == ["-c:v", "copy"]));
        assert!(copy_args.windows(2).any(|w| w == ["-c:a", "aac"]));
        assert!(copy_args.windows(2).any(|w| w == ["-b:a", "64k"]));
        assert!(copy_args.windows(2).any(|w| w == ["-movflags", "+faststart"]));
        assert!(copy_args.windows(2).any(|w| w == ["-f", "mp4"]));
        assert!(!copy_args.iter().any(|a| a == "-an"));

        let hevc_no_audio = MediaProbeInfo {
            video_codec: Some("hevc".to_string()),
            has_audio: false,
        };
        let x264_args = build_playback_ffmpeg_args(
            Path::new("/tmp/seg.h265x"),
            Path::new("/win/out.mp4.tmp"),
            Some("hevc"),
            0.0,
            60.0,
            &hevc_no_audio,
            true,
        );
        assert!(x264_args.windows(2).any(|w| w == ["-f", "hevc"]));
        assert!(x264_args.windows(2).any(|w| w == ["-c:v", "libx264"]));
        assert!(x264_args.windows(2).any(|w| w == ["-preset", "veryfast"]));
        assert!(x264_args.windows(2).any(|w| w == ["-crf", "23"]));
        assert!(x264_args.iter().any(|a| a == "-an"));
        assert!(!x264_args.iter().any(|a| a == "aac"));
    }
}
