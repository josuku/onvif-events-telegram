use std::path::Path;

use anyhow::Context;
use chrono::{DateTime, Duration, Utc};

pub mod dahua_rpc_api_client;
pub mod dvrip_xmeye_client;
pub mod hikvision_isapi_client;
pub mod timelapse;

pub use timelapse::{
    TimelapseCameraInput, TimelapseEncodeResult, TimelapseFrameInput, encode_timelapse_mp4,
};

const MAX_FILES: usize = 5;
pub const MAX_DOWNLOAD_SECONDS: i64 = 600; // 10 minutes
pub const MAX_FILE_SIZE_BYTES: u64 = 49 * 1024 * 1024; // 49 MB to be safely within Telegram's 50 MB limit
const FFPROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);
pub(crate) const FFMPEG_TRANSCODE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(180);

static AVAILABLE_H264_ENCODERS: tokio::sync::OnceCell<Vec<H264Encoder>> =
    tokio::sync::OnceCell::const_new();

/// Supported FFmpeg H.264 encoders ordered by preference for browser-compatible MP4 output.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum H264Encoder {
    Libx264,
    H264Mf,
    Libopenh264,
}

impl H264Encoder {
    /// Returns the FFmpeg encoder name as reported by `ffmpeg -encoders`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Libx264 => "libx264",
            Self::H264Mf => "h264_mf",
            Self::Libopenh264 => "libopenh264",
        }
    }

    /// Returns the FFmpeg video codec arguments for this encoder.
    ///
    /// Note that `h264_mf` and `libopenh264` do not support `-preset` or `-crf`
    /// and instead use a target bitrate (`-b:v 2M`).
    pub const fn ffmpeg_args(self) -> &'static [&'static str] {
        match self {
            Self::Libx264 => &[
                "-c:v",
                "libx264",
                "-preset",
                "veryfast",
                "-crf",
                "23",
                "-pix_fmt",
                "yuv420p",
            ],
            Self::H264Mf => &["-c:v", "h264_mf", "-b:v", "2M", "-pix_fmt", "yuv420p"],
            Self::Libopenh264 => &["-c:v", "libopenh264", "-b:v", "2M", "-pix_fmt", "yuv420p"],
        }
    }
}

/// Parses `ffmpeg -hide_banner -encoders` output into supported H.264 encoders in priority order.
pub fn parse_available_h264_encoders(encoders_output: &str) -> Vec<H264Encoder> {
    let mut has_libx264 = false;
    let mut has_h264_mf = false;
    let mut has_libopenh264 = false;

    for line in encoders_output.lines() {
        let mut parts = line.split_whitespace();
        let (Some(flags), Some(name)) = (parts.next(), parts.next()) else {
            continue;
        };
        if name == "="
            || flags.len() < 6
            || !flags.starts_with('V')
            || !flags
                .chars()
                .all(|c| matches!(c, 'V' | 'F' | 'S' | 'X' | 'B' | 'D' | '.'))
        {
            continue;
        }

        match name {
            "libx264" => has_libx264 = true,
            "h264_mf" => has_h264_mf = true,
            "libopenh264" => has_libopenh264 = true,
            _ => {}
        }
    }

    let mut encoders = Vec::with_capacity(3);
    if has_libx264 {
        encoders.push(H264Encoder::Libx264);
    }
    if has_h264_mf {
        encoders.push(H264Encoder::H264Mf);
    }
    if has_libopenh264 {
        encoders.push(H264Encoder::Libopenh264);
    }
    encoders
}

/// Detects and caches supported H.264 encoders available in the installed `ffmpeg` binary.
pub async fn detect_available_h264_encoders() -> anyhow::Result<&'static [H264Encoder]> {
    let encoders = AVAILABLE_H264_ENCODERS
        .get_or_try_init(|| async {
            let output = tokio::time::timeout(
                FFPROBE_TIMEOUT,
                tokio::process::Command::new("ffmpeg")
                    .args(["-hide_banner", "-encoders"])
                    .output(),
            )
            .await
            .context("ffmpeg -encoders timed out")?
            .context("cannot execute ffmpeg")?;

            if !output.status.success() {
                anyhow::bail!(
                    "ffmpeg -encoders failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }

            let stdout = String::from_utf8_lossy(&output.stdout);
            let encoders = parse_available_h264_encoders(&stdout);
            if !encoders.contains(&H264Encoder::Libx264) {
                let fallback_names: Vec<&str> = encoders.iter().map(|e| e.name()).collect();
                tracing::warn!(
                    "FFmpeg build lacks 'libx264' (likely an LGPL build); detected fallback H.264 encoders: {:?}. Install a GPL build of FFmpeg with libx264 (e.g. on Windows: winget install BtbN.FFmpeg.GPL) for best compatibility and performance.",
                    fallback_names
                );
            } else {
                tracing::debug!("Detected available FFmpeg H.264 encoders: {:?}", encoders);
            }
            Ok::<Vec<H264Encoder>, anyhow::Error>(encoders)
        })
        .await?;

    Ok(encoders.as_slice())
}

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

/// Builds FFmpeg CLI arguments for generating a browser-ready H.264/AAC `+faststart` MP4
/// using a specific fallback H.264 encoder when transcoding is required.
#[allow(clippy::too_many_arguments)]
pub fn build_playback_ffmpeg_args_with_encoder(
    input: &Path,
    output: &Path,
    input_format: Option<&str>,
    offset_secs: f64,
    duration_secs: f64,
    probe: &MediaProbeInfo,
    force_transcode: bool,
    encoder: H264Encoder,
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
        args.extend(encoder.ffmpeg_args().iter().map(|s| (*s).to_string()));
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
    build_playback_ffmpeg_args_with_encoder(
        input,
        output,
        input_format,
        offset_secs,
        duration_secs,
        probe,
        force_transcode,
        H264Encoder::Libx264,
    )
}

async fn run_h264_transcode_candidates<Build, Run, Fut>(
    encoders: &[H264Encoder],
    build_args: Build,
    mut run_attempt: Run,
) -> anyhow::Result<()>
where
    Build: Fn(H264Encoder) -> Vec<String>,
    Run: FnMut(H264Encoder, Vec<String>) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<()>>,
{
    if encoders.is_empty() {
        anyhow::bail!(
            "no supported H.264 encoder (libx264, h264_mf, libopenh264) found in ffmpeg; install a GPL build of FFmpeg with libx264 (e.g. on Windows: winget install BtbN.FFmpeg.GPL)"
        );
    }

    let mut last_err: Option<anyhow::Error> = None;
    for (idx, &encoder) in encoders.iter().enumerate() {
        let args = build_args(encoder);
        match run_attempt(encoder, args).await {
            Ok(()) => return Ok(()),
            Err(err) => {
                let is_timeout = err.to_string().contains("ffmpeg timed out");
                if is_timeout {
                    last_err = Some(err);
                    break;
                }
                if idx + 1 < encoders.len() {
                    tracing::warn!(
                        "H.264 transcode failed with encoder '{}' ({}); trying fallback encoder '{}'",
                        encoder.name(),
                        err,
                        encoders[idx + 1].name()
                    );
                }
                last_err = Some(err);
            }
        }
    }

    let err = last_err.expect("encoders is non-empty");
    if !encoders.contains(&H264Encoder::Libx264) {
        return Err(err.context(
            "all fallback H.264 encoders failed and 'libx264' is missing from this FFmpeg build; install a GPL build of FFmpeg with libx264 (e.g. on Windows: winget install BtbN.FFmpeg.GPL)",
        ));
    }
    Err(err)
}

pub(crate) async fn run_h264_transcode_with_fallback<F>(
    output: &Path,
    timeout: std::time::Duration,
    build_args: F,
) -> anyhow::Result<()>
where
    F: Fn(H264Encoder) -> Vec<String>,
{
    let encoders = detect_available_h264_encoders().await?;
    run_h264_transcode_candidates(encoders, build_args, |encoder, args| async move {
        let args_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        run_ffmpeg_with_timeout(&args_refs, timeout).await?;
        let non_empty = tokio::fs::metadata(output)
            .await
            .map(|m| m.len() > 0)
            .unwrap_or(false);
        if !non_empty {
            anyhow::bail!(
                "ffmpeg transcode with encoder '{}' produced empty output",
                encoder.name()
            );
        }
        Ok(())
    })
    .await
}

/// Normalizes a raw vendor recording slice into a browser-compatible H.264/AAC `+faststart` MP4.
///
/// Uses `-c:v copy` when `ffprobe` confirms H.264, automatically falling back to an available
/// H.264 encoder (`libx264`, `h264_mf`, or `libopenh264`) if stream copy fails or the input
/// uses another codec (e.g. HEVC).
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
                "ffprobe failed for {:?} ({}); falling back to H.264 transcode",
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
                tracing::warn!(
                    "H.264 stream copy produced empty output; falling back to H.264 transcode"
                );
            }
            Err(err) => {
                tracing::warn!(
                    "H.264 stream copy failed ({}); falling back to H.264 transcode",
                    err
                );
            }
        }
    }

    run_h264_transcode_with_fallback(output, FFMPEG_TRANSCODE_TIMEOUT, |encoder| {
        build_playback_ffmpeg_args_with_encoder(
            input,
            output,
            input_format,
            offset_secs,
            duration_secs,
            &probe,
            true,
            encoder,
        )
    })
    .await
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

    run_h264_transcode_with_fallback(output, FFMPEG_TRANSCODE_TIMEOUT, |encoder| {
        let mut fallback_args = common_prefix();
        fallback_args.extend(encoder.ffmpeg_args().iter().map(|s| (*s).to_string()));
        fallback_args.extend(common_suffix());
        fallback_args
    })
    .await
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

    #[test]
    fn parse_available_h264_encoders_prioritizes_gpl_and_ignores_legends_and_rgb() {
        let output = "\
Encoders:
 V..... = Video
 A..... = Audio
 S..... = Subtitle
 .F.... = Frame-level multithreading
 ------
 V....D libx264rgb           libx264 H.264 / AVC RGB (codec h264)
 V....D libopenh264          OpenH264 H.264 / AVC (codec h264)
 V....D h264_mf              H264 via MediaFoundation (codec h264)
 V....D libx264              libx264 H.264 / AVC / MPEG-4 AVC (codec h264)
 V....D libx264              duplicate entry should be deduplicated
";
        assert_eq!(
            parse_available_h264_encoders(output),
            vec![
                H264Encoder::Libx264,
                H264Encoder::H264Mf,
                H264Encoder::Libopenh264,
            ]
        );
    }

    #[test]
    fn parse_available_h264_encoders_handles_lgpl_build_without_libx264() {
        let output = "\
 V..... = Video
 ------
 V....D libopenh264          OpenH264 H.264 / AVC (codec h264)
 V....D h264_mf              H264 via MediaFoundation (codec h264)
 V....D h264_qsv             H.264 Intel Quick Sync (codec h264)
";
        assert_eq!(
            parse_available_h264_encoders(output),
            vec![H264Encoder::H264Mf, H264Encoder::Libopenh264]
        );
    }

    #[test]
    fn parse_available_h264_encoders_returns_empty_when_none_available() {
        let output = "\
 V..... = Video
 ------
 V....D libvpx               libvpx VP8 (codec vp8)
 A....D aac                  AAC (Advanced Audio Coding)
";
        assert!(parse_available_h264_encoders(output).is_empty());
    }

    #[test]
    fn build_playback_ffmpeg_args_with_encoder_uses_encoder_specific_flags() {
        let hevc_no_audio = MediaProbeInfo {
            video_codec: Some("hevc".to_string()),
            has_audio: false,
        };

        let mf_args = build_playback_ffmpeg_args_with_encoder(
            Path::new("/tmp/seg.h265x"),
            Path::new("/win/out.mp4.tmp"),
            Some("hevc"),
            0.0,
            60.0,
            &hevc_no_audio,
            true,
            H264Encoder::H264Mf,
        );
        assert!(mf_args.windows(2).any(|w| w == ["-c:v", "h264_mf"]));
        assert!(mf_args.windows(2).any(|w| w == ["-b:v", "2M"]));
        assert!(mf_args.windows(2).any(|w| w == ["-pix_fmt", "yuv420p"]));
        assert!(!mf_args.iter().any(|a| a == "-preset" || a == "-crf"));

        let openh264_args = build_playback_ffmpeg_args_with_encoder(
            Path::new("/tmp/seg.h265x"),
            Path::new("/win/out.mp4.tmp"),
            Some("hevc"),
            0.0,
            60.0,
            &hevc_no_audio,
            true,
            H264Encoder::Libopenh264,
        );
        assert!(openh264_args.windows(2).any(|w| w == ["-c:v", "libopenh264"]));
        assert!(openh264_args.windows(2).any(|w| w == ["-b:v", "2M"]));
        assert!(openh264_args.windows(2).any(|w| w == ["-pix_fmt", "yuv420p"]));
        assert!(!openh264_args.iter().any(|a| a == "-preset" || a == "-crf"));
    }

    #[tokio::test]
    async fn run_h264_transcode_candidates_falls_back_on_runtime_failure() {
        let mut attempted = Vec::new();
        let res = run_h264_transcode_candidates(
            &[H264Encoder::H264Mf, H264Encoder::Libopenh264],
            |encoder| vec![encoder.name().to_string()],
            |encoder, _args| {
                attempted.push(encoder);
                async move {
                    if encoder == H264Encoder::H264Mf {
                        anyhow::bail!("MF init failed");
                    }
                    Ok(())
                }
            },
        )
        .await;

        assert!(res.is_ok());
        assert_eq!(
            attempted,
            vec![H264Encoder::H264Mf, H264Encoder::Libopenh264]
        );
    }

    #[tokio::test]
    async fn run_h264_transcode_candidates_errors_actionably_when_empty_or_all_lgpl_fail() {
        let empty_err = run_h264_transcode_candidates(
            &[],
            |encoder| vec![encoder.name().to_string()],
            |_encoder, _args| async move { Ok(()) },
        )
        .await
        .unwrap_err();
        assert!(empty_err.to_string().contains("BtbN.FFmpeg.GPL"));

        let lgpl_err = run_h264_transcode_candidates(
            &[H264Encoder::H264Mf, H264Encoder::Libopenh264],
            |encoder| vec![encoder.name().to_string()],
            |encoder, _args| async move { anyhow::bail!("{} failed", encoder.name()) },
        )
        .await
        .unwrap_err();
        let msg = format!("{lgpl_err:#}");
        assert!(msg.contains("BtbN.FFmpeg.GPL"));
        assert!(msg.contains("libopenh264 failed"));
    }

    #[tokio::test]
    async fn run_h264_transcode_candidates_stops_on_timeout() {
        let mut attempted = Vec::new();
        let err = run_h264_transcode_candidates(
            &[H264Encoder::H264Mf, H264Encoder::Libopenh264],
            |encoder| vec![encoder.name().to_string()],
            |encoder, _args| {
                attempted.push(encoder);
                async move { anyhow::bail!("ffmpeg timed out") }
            },
        )
        .await
        .unwrap_err();

        assert_eq!(attempted, vec![H264Encoder::H264Mf]);
        assert!(format!("{err:#}").contains("ffmpeg timed out"));
    }
}
