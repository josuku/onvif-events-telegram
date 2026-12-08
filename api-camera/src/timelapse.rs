use std::{
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use anyhow::Context;
use app_core::{CameraId, domain::timelapse::frame_hold_duration_secs};

use crate::{
    FFMPEG_TRANSCODE_TIMEOUT, H264Encoder, get_video_duration, run_ffmpeg_with_timeout,
    run_h264_transcode_with_fallback,
};

const MAX_FRAMES_PER_CHUNK: usize = 20;
const MAX_VF_FILTER_BYTES: usize = 8000;
static WORK_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelapseFrameInput {
    pub path: PathBuf,
    pub timestamp_label: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelapseCameraInput {
    pub camera_id: CameraId,
    pub camera_name: String,
    pub frames: Vec<TimelapseFrameInput>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TimelapseEncodeResult {
    pub video_path: PathBuf,
    pub camera_count: u32,
    pub frame_count: u32,
    pub duration_secs: f64,
    pub file_size_bytes: u64,
}

struct TempWorkGuard {
    work_dir: PathBuf,
    tmp_output: Option<PathBuf>,
}

impl Drop for TempWorkGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.work_dir);
        if let Some(tmp) = &self.tmp_output {
            let _ = std::fs::remove_file(tmp);
        }
    }
}

/// Normalizes slashes and escapes single quotes for FFmpeg `ffconcat` manifests.
pub fn escape_concat_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .replace('\'', "'\\''")
}

/// Builds an `ffconcat` manifest for image frames with explicit hold duration and
/// repeats the final frame entry so FFmpeg honors its hold duration.
pub fn build_ffconcat_manifest(frames: &[TimelapseFrameInput], hold_secs: f64) -> String {
    let mut out = String::from("ffconcat version 1.0\n");
    for frame in frames {
        let escaped = escape_concat_path(&frame.path);
        out.push_str(&format!("file '{escaped}'\n"));
        out.push_str(&format!("duration {hold_secs:.3}\n"));
    }
    if let Some(last) = frames.last() {
        let escaped = escape_concat_path(&last.path);
        out.push_str(&format!("file '{escaped}'\n"));
    }
    out
}

/// Builds an `ffconcat` manifest for already-encoded MP4 segments.
pub fn build_segments_ffconcat_manifest(segments: &[PathBuf]) -> String {
    let mut out = String::from("ffconcat version 1.0\n");
    for seg in segments {
        let escaped = escape_concat_path(seg);
        out.push_str(&format!("file '{escaped}'\n"));
    }
    out
}

/// Escapes overlay text for FFmpeg `drawtext` inside a single-quoted `-filter_script:v` expression.
pub fn escape_drawtext_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            ':' => out.push_str("\\:"),
            '\'' => out.push_str("'\\''"),
            '%' => out.push_str("\\%"),
            '\r' | '\n' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

/// Escapes a font file path for FFmpeg `drawtext=fontfile='...'` (preserving drive colons on Windows).
pub fn escape_drawtext_fontfile(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .replace(':', "\\:")
        .replace('\'', "'\\''")
}

/// Formats the canonical corner overlay label for a timelapse frame.
pub fn format_timelapse_overlay_text(
    camera_id: CameraId,
    camera_name: &str,
    timestamp_label: &str,
) -> String {
    format!("Cam {camera_id} - {camera_name} | {timestamp_label}")
}

/// Locates a standard system TrueType font so FFmpeg `drawtext` works without fontconfig defaults.
pub fn find_default_font_path() -> Option<PathBuf> {
    let candidates = [
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        r"C:\Windows\Fonts\arial.ttf",
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\consola.ttf",
        "/System/Library/Fonts/Supplemental/Arial.ttf",
        "/System/Library/Fonts/Helvetica.ttc",
    ];
    candidates.iter().map(PathBuf::from).find(|p| p.is_file())
}

/// Builds the FFmpeg video filter chain normalizing frames to `1280x720` letterboxed `yuv420p`
/// and optionally burning per-frame `drawtext` corner overlays.
pub fn build_timelapse_segment_filter(
    camera_id: CameraId,
    camera_name: &str,
    frames: &[TimelapseFrameInput],
    hold_secs: f64,
    font_file: Option<&Path>,
    include_drawtext: bool,
) -> String {
    let mut filters = vec![
        "scale=1280:720:force_original_aspect_ratio=decrease".to_string(),
        "pad=1280:720:(ow-iw)/2:(oh-ih)/2:black".to_string(),
        "setsar=1".to_string(),
    ];

    if include_drawtext {
        let font_opt = font_file
            .map(|p| format!("fontfile='{}':", escape_drawtext_fontfile(p)))
            .unwrap_or_default();
        let last_idx = frames.len().saturating_sub(1);
        for (idx, frame) in frames.iter().enumerate() {
            let start = idx as f64 * hold_secs;
            let end = (idx + 1) as f64 * hold_secs;
            let enable = if idx == last_idx {
                format!("gte(t,{start:.3})")
            } else {
                format!("gte(t,{start:.3})*lt(t,{end:.3})")
            };
            let label = format_timelapse_overlay_text(
                camera_id,
                camera_name,
                &frame.timestamp_label,
            );
            let escaped_text = escape_drawtext_text(&label);
            filters.push(format!(
                "drawtext={font_opt}text='{escaped_text}':x=16:y=h-th-16:fontsize=20:fontcolor=white:box=1:boxcolor=black@0.55:boxborderw=6:expansion=none:enable='{enable}'"
            ));
        }
    }

    filters.push("format=yuv420p".to_string());
    filters.join(",")
}

/// Resolves relative paths against the current working directory without adding
/// Windows `\\?\` UNC prefixes (which FFmpeg `concat`/`drawtext` reject).
fn resolve_absolute_path(path: &Path) -> anyhow::Result<PathBuf> {
    if path.is_absolute() {
        return Ok(path.to_path_buf());
    }
    std::path::absolute(path).with_context(|| format!("failed resolving absolute path for {path:?}"))
}

/// Splits a camera's frames into chunks bounded by both `MAX_FRAMES_PER_CHUNK` and
/// `MAX_VF_FILTER_BYTES` so inline `-vf` filter chains stay well below OS CLI length limits.
fn chunk_frames_for_vf<'a>(
    camera_id: CameraId,
    camera_name: &str,
    frames: &'a [TimelapseFrameInput],
    hold_secs: f64,
    font_file: Option<&Path>,
) -> Vec<&'a [TimelapseFrameInput]> {
    let mut chunks = Vec::new();
    let mut start = 0;
    while start < frames.len() {
        let max_end = (start + MAX_FRAMES_PER_CHUNK).min(frames.len());
        let mut end = start + 1;
        while end < max_end {
            let candidate_len = build_timelapse_segment_filter(
                camera_id,
                camera_name,
                &frames[start..=end],
                hold_secs,
                font_file,
                true,
            )
            .len();
            if candidate_len > MAX_VF_FILTER_BYTES {
                break;
            }
            end += 1;
        }
        chunks.push(&frames[start..end]);
        start = end;
    }
    chunks
}

/// Builds FFmpeg CLI arguments to encode one image concat chunk using inline `-vf`.
pub fn build_timelapse_segment_ffmpeg_args(
    concat_file: &Path,
    filter_graph: &str,
    output_segment: &Path,
    encoder: H264Encoder,
) -> Vec<String> {
    let mut args = vec![
        "-f".into(),
        "concat".into(),
        "-safe".into(),
        "0".into(),
        "-i".into(),
        concat_file.to_string_lossy().into_owned(),
        "-vf".into(),
        filter_graph.to_string(),
        "-fps_mode".into(),
        "vfr".into(),
    ];
    args.extend(encoder.ffmpeg_args().iter().map(|s| (*s).to_string()));
    args.extend([
        "-an".into(),
        "-f".into(),
        "mp4".into(),
        "-y".into(),
        output_segment.to_string_lossy().into_owned(),
    ]);
    args
}

/// Builds FFmpeg CLI arguments to concatenate normalized H.264 segments with `+faststart`.
pub fn build_timelapse_concat_ffmpeg_args(
    segments_concat_file: &Path,
    tmp_output: &Path,
) -> Vec<String> {
    vec![
        "-f".into(),
        "concat".into(),
        "-safe".into(),
        "0".into(),
        "-i".into(),
        segments_concat_file.to_string_lossy().into_owned(),
        "-c".into(),
        "copy".into(),
        "-movflags".into(),
        "+faststart".into(),
        "-an".into(),
        "-f".into(),
        "mp4".into(),
        "-y".into(),
        tmp_output.to_string_lossy().into_owned(),
    ]
}

fn prepare_ordered_cameras(cameras: &[TimelapseCameraInput]) -> Vec<&TimelapseCameraInput> {
    let mut non_empty: Vec<&TimelapseCameraInput> =
        cameras.iter().filter(|c| !c.frames.is_empty()).collect();
    non_empty.sort_by_key(|c| c.camera_id);
    non_empty
}

async fn run_segment_with_drawtext_fallback<F, Fut>(
    use_drawtext: &mut bool,
    mut run_encode: F,
) -> anyhow::Result<()>
where
    F: FnMut(bool) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<()>>,
{
    if *use_drawtext {
        match run_encode(true).await {
            Ok(()) => return Ok(()),
            Err(err) if !err.to_string().contains("ffmpeg timed out") => {
                tracing::warn!(
                    "Timelapse drawtext overlay failed ({}); falling back to encoding without overlay",
                    err
                );
                *use_drawtext = false;
            }
            Err(err) => return Err(err),
        }
    }
    run_encode(false).await
}

/// Encodes all non-empty cameras' snapshots sequentially (ordered by ascending `CameraId`)
/// into a single `1280x720` H.264 `+faststart` silent MP4 written atomically to `output_path`.
pub async fn encode_timelapse_mp4(
    cameras: &[TimelapseCameraInput],
    output_path: &Path,
    target_duration_per_camera_seconds: u64,
) -> anyhow::Result<TimelapseEncodeResult> {
    let ordered_cameras = prepare_ordered_cameras(cameras);
    if ordered_cameras.is_empty() {
        anyhow::bail!("no timelapse frames to encode");
    }

    let abs_output_path = resolve_absolute_path(output_path)?;
    let parent_dir = abs_output_path.parent().unwrap_or_else(|| Path::new("."));
    tokio::fs::create_dir_all(parent_dir)
        .await
        .with_context(|| format!("failed to create timelapse output dir {parent_dir:?}"))?;

    let seq = WORK_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let stem = abs_output_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("timelapse");
    let work_dir = parent_dir.join(format!(".{stem}_{nanos}_{seq}_work"));
    tokio::fs::create_dir_all(&work_dir)
        .await
        .with_context(|| format!("failed to create temp work dir {work_dir:?}"))?;
    let tmp_output = parent_dir.join(format!("{stem}.{nanos}_{seq}.tmp.mp4"));
    let mut guard = TempWorkGuard {
        work_dir: work_dir.clone(),
        tmp_output: Some(tmp_output.clone()),
    };

    let font_file = find_default_font_path();
    let mut use_drawtext = true;
    let mut segment_paths = Vec::new();
    let mut total_frames: u32 = 0;
    let mut estimated_duration: f64 = 0.0;

    for (cam_idx, cam) in ordered_cameras.iter().enumerate() {
        let abs_frames: Vec<TimelapseFrameInput> = cam
            .frames
            .iter()
            .map(|f| {
                Ok(TimelapseFrameInput {
                    path: resolve_absolute_path(&f.path)?,
                    timestamp_label: f.timestamp_label.clone(),
                })
            })
            .collect::<anyhow::Result<Vec<_>>>()?;

        let hold_secs =
            frame_hold_duration_secs(target_duration_per_camera_seconds, abs_frames.len());
        total_frames = total_frames.saturating_add(abs_frames.len() as u32);
        estimated_duration += abs_frames.len() as f64 * hold_secs;

        let font_ref = font_file.as_deref();
        let chunks = chunk_frames_for_vf(
            cam.camera_id,
            &cam.camera_name,
            &abs_frames,
            hold_secs,
            font_ref,
        );

        for (chunk_idx, chunk_frames) in chunks.into_iter().enumerate() {
            let concat_path = work_dir.join(format!("frames_{cam_idx}_{chunk_idx}.txt"));
            let manifest = build_ffconcat_manifest(chunk_frames, hold_secs);
            tokio::fs::write(&concat_path, manifest)
                .await
                .with_context(|| format!("failed writing concat file {concat_path:?}"))?;

            let seg_path = work_dir.join(format!("seg_{cam_idx}_{chunk_idx}.mp4"));

            run_segment_with_drawtext_fallback(&mut use_drawtext, |with_text| {
                let filter_content = build_timelapse_segment_filter(
                    cam.camera_id,
                    &cam.camera_name,
                    chunk_frames,
                    hold_secs,
                    font_ref,
                    with_text,
                );
                let concat_path = concat_path.clone();
                let seg_path = seg_path.clone();
                async move {
                    run_h264_transcode_with_fallback(
                        &seg_path,
                        FFMPEG_TRANSCODE_TIMEOUT,
                        |encoder| {
                            build_timelapse_segment_ffmpeg_args(
                                &concat_path,
                                &filter_content,
                                &seg_path,
                                encoder,
                            )
                        },
                    )
                    .await
                }
            })
            .await?;

            segment_paths.push(seg_path);
        }
    }

    let segments_manifest_path = work_dir.join("segments.txt");
    let segments_manifest = build_segments_ffconcat_manifest(&segment_paths);
    tokio::fs::write(&segments_manifest_path, segments_manifest)
        .await
        .with_context(|| format!("failed writing segments concat {segments_manifest_path:?}"))?;

    let concat_args = build_timelapse_concat_ffmpeg_args(&segments_manifest_path, &tmp_output);
    let concat_refs: Vec<&str> = concat_args.iter().map(String::as_str).collect();
    run_ffmpeg_with_timeout(&concat_refs, FFMPEG_TRANSCODE_TIMEOUT).await?;

    let metadata = tokio::fs::metadata(&tmp_output)
        .await
        .with_context(|| format!("missing encoded timelapse output {tmp_output:?}"))?;
    let file_size_bytes = metadata.len();
    if file_size_bytes == 0 {
        anyhow::bail!("encoded timelapse MP4 is empty");
    }

    let duration_secs = get_video_duration(&tmp_output)
        .await
        .unwrap_or(estimated_duration);

    tokio::fs::rename(&tmp_output, &abs_output_path)
        .await
        .with_context(|| format!("failed renaming {tmp_output:?} -> {abs_output_path:?}"))?;
    guard.tmp_output = None;

    Ok(TimelapseEncodeResult {
        video_path: output_path.to_path_buf(),
        camera_count: ordered_cameras.len() as u32,
        frame_count: total_frames,
        duration_secs,
        file_size_bytes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn concat_manifest_normalizes_windows_paths_escapes_quotes_and_repeats_last_frame() {
        let frames = vec![
            TimelapseFrameInput {
                path: PathBuf::from(r"C:\data\timelapse\O'Brien\080000.jpg"),
                timestamp_label: "2026-12-07 08:00".to_string(),
            },
            TimelapseFrameInput {
                path: PathBuf::from(r"C:\data\timelapse\O'Brien\083000.jpg"),
                timestamp_label: "2026-12-07 08:30".to_string(),
            },
        ];

        let manifest = build_ffconcat_manifest(&frames, 0.5);
        let expected = "\
ffconcat version 1.0
file 'C:/data/timelapse/O'\\''Brien/080000.jpg'
duration 0.500
file 'C:/data/timelapse/O'\\''Brien/083000.jpg'
duration 0.500
file 'C:/data/timelapse/O'\\''Brien/083000.jpg'
";
        assert_eq!(manifest, expected);
    }

    #[test]
    fn drawtext_escaping_handles_backslash_colon_apostrophe_percent_and_fontfile() {
        let escaped = escape_drawtext_text(r"Cam 1 - O'Brien\Gate 100% | 2026-12-07 10:30");
        assert_eq!(
            escaped,
            r"Cam 1 - O'\''Brien\\Gate 100\% | 2026-12-07 10\:30"
        );

        let font_escaped = escape_drawtext_fontfile(Path::new(r"C:\Windows\Fonts\arial.ttf"));
        assert_eq!(font_escaped, r"C\:/Windows/Fonts/arial.ttf");
    }

    #[test]
    fn segment_filter_normalizes_1280x720_with_and_without_drawtext() {
        let frames = vec![
            TimelapseFrameInput {
                path: PathBuf::from("/tmp/1.jpg"),
                timestamp_label: "2026-12-07 09:00".to_string(),
            },
            TimelapseFrameInput {
                path: PathBuf::from("/tmp/2.jpg"),
                timestamp_label: "2026-12-07 09:30".to_string(),
            },
        ];

        let with_text = build_timelapse_segment_filter(
            2,
            "Driveway",
            &frames,
            0.5,
            Some(Path::new("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf")),
            true,
        );
        assert!(with_text.starts_with(
            "scale=1280:720:force_original_aspect_ratio=decrease,pad=1280:720:(ow-iw)/2:(oh-ih)/2:black,setsar=1,"
        ));
        assert!(with_text.contains(
            "drawtext=fontfile='/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf':text='Cam 2 - Driveway | 2026-12-07 09\\:00'"
        ));
        assert!(with_text.contains("enable='gte(t,0.000)*lt(t,0.500)'"));
        assert!(with_text.contains("enable='gte(t,0.500)'"));
        assert!(with_text.ends_with(",format=yuv420p"));

        let without_text = build_timelapse_segment_filter(
            2,
            "Driveway",
            &frames,
            0.5,
            None,
            false,
        );
        assert_eq!(
            without_text,
            "scale=1280:720:force_original_aspect_ratio=decrease,pad=1280:720:(ow-iw)/2:(oh-ih)/2:black,setsar=1,format=yuv420p"
        );
    }

    #[test]
    fn segment_and_final_concat_ffmpeg_args_contain_required_flags() {
        let seg_args = build_timelapse_segment_ffmpeg_args(
            Path::new("/tmp/frames.txt"),
            "scale=1280:720,format=yuv420p",
            Path::new("/tmp/seg0.mp4"),
            H264Encoder::Libx264,
        );
        assert!(seg_args.windows(2).any(|w| w == ["-f", "concat"]));
        assert!(seg_args.windows(2).any(|w| w == ["-safe", "0"]));
        assert!(
            seg_args
                .windows(2)
                .any(|w| w == ["-vf", "scale=1280:720,format=yuv420p"])
        );
        assert!(!seg_args.iter().any(|a| a.contains("filter_script")));
        assert!(seg_args.windows(2).any(|w| w == ["-c:v", "libx264"]));
        assert!(seg_args.windows(2).any(|w| w == ["-preset", "veryfast"]));
        assert!(seg_args.windows(2).any(|w| w == ["-crf", "23"]));
        assert!(seg_args.windows(2).any(|w| w == ["-pix_fmt", "yuv420p"]));
        assert!(seg_args.iter().any(|a| a == "-an"));

        let concat_args = build_timelapse_concat_ffmpeg_args(
            Path::new("/tmp/segments.txt"),
            Path::new("/tmp/2026-12-07.tmp.mp4"),
        );
        assert!(concat_args.windows(2).any(|w| w == ["-c", "copy"]));
        assert!(concat_args.windows(2).any(|w| w == ["-movflags", "+faststart"]));
        assert!(concat_args.iter().any(|a| a == "-an"));
    }

    #[tokio::test]
    async fn drawtext_fallback_retries_without_overlay_and_persists_fallback_state() {
        let mut use_drawtext = true;
        let mut attempts = Vec::new();

        run_segment_with_drawtext_fallback(&mut use_drawtext, |with_text| {
            attempts.push(with_text);
            async move {
                if with_text {
                    anyhow::bail!("No such filter: 'drawtext'");
                }
                Ok(())
            }
        })
        .await
        .unwrap();

        assert_eq!(attempts, vec![true, false]);
        assert!(!use_drawtext);
    }

    #[test]
    fn prepare_ordered_cameras_sorts_by_id_and_skips_zero_frame_cameras() {
        let cams = vec![
            TimelapseCameraInput {
                camera_id: 5,
                camera_name: "Back".to_string(),
                frames: vec![TimelapseFrameInput {
                    path: PathBuf::from("/5.jpg"),
                    timestamp_label: "10:00".to_string(),
                }],
            },
            TimelapseCameraInput {
                camera_id: 1,
                camera_name: "Empty".to_string(),
                frames: vec![],
            },
            TimelapseCameraInput {
                camera_id: 2,
                camera_name: "Front".to_string(),
                frames: vec![TimelapseFrameInput {
                    path: PathBuf::from("/2.jpg"),
                    timestamp_label: "10:00".to_string(),
                }],
            },
        ];

        let ordered = prepare_ordered_cameras(&cams);
        let ids: Vec<CameraId> = ordered.iter().map(|c| c.camera_id).collect();
        assert_eq!(ids, vec![2, 5]);
    }

    #[tokio::test]
    async fn encode_timelapse_mp4_produces_1280x720_silent_h264_from_heterogeneous_cameras() {
        let seq = WORK_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let temp_dir = std::env::temp_dir().join(format!(
            "oet_tl_e2e_ffmpeg_{}_{}_{}",
            std::process::id(),
            seq,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&temp_dir).unwrap();

        let jpg1 = temp_dir.join("cam1_a.jpg");
        let jpg2 = temp_dir.join("cam1_b.jpg");
        let jpg3 = temp_dir.join("cam2_a.jpg");

        for (out, color, size) in [
            (&jpg1, "red", "640x480"),
            (&jpg2, "green", "640x480"),
            (&jpg3, "blue", "1920x1080"),
        ] {
            let status = std::process::Command::new("ffmpeg")
                .args([
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("color=c={color}:s={size}:d=0.1"),
                    "-frames:v",
                    "1",
                    out.to_str().unwrap(),
                ])
                .output()
                .expect("ffmpeg must be installed");
            assert!(status.status.success(), "failed generating test jpg");
        }

        let cameras = vec![
            TimelapseCameraInput {
                camera_id: 5,
                camera_name: "O'Brien: Gate 100%".to_string(),
                frames: vec![TimelapseFrameInput {
                    path: jpg3,
                    timestamp_label: "2026-12-07 11:00".to_string(),
                }],
            },
            TimelapseCameraInput {
                camera_id: 3,
                camera_name: "Empty".to_string(),
                frames: vec![],
            },
            TimelapseCameraInput {
                camera_id: 1,
                camera_name: "Front".to_string(),
                frames: vec![
                    TimelapseFrameInput {
                        path: jpg1,
                        timestamp_label: "2026-12-07 09:00".to_string(),
                    },
                    TimelapseFrameInput {
                        path: jpg2,
                        timestamp_label: "2026-12-07 09:30".to_string(),
                    },
                ],
            },
        ];

        let output_mp4 = temp_dir.join("videos/2026-12-07.mp4");
        let result = encode_timelapse_mp4(&cameras, &output_mp4, 3)
            .await
            .expect("encode_timelapse_mp4 should succeed");

        assert_eq!(result.video_path, output_mp4);
        assert_eq!(result.camera_count, 2);
        assert_eq!(result.frame_count, 3);
        assert!(result.file_size_bytes > 0);
        assert!(result.duration_secs > 1.5);
        assert!(output_mp4.exists());

        let probe = crate::probe_media_streams(&output_mp4, None).await.unwrap();
        assert_eq!(probe.video_codec.as_deref(), Some("h264"));
        assert!(!probe.has_audio);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn encode_timelapse_mp4_succeeds_with_relative_snapshot_and_output_paths() {
        struct DirCleanup(PathBuf);
        impl Drop for DirCleanup {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let seq = WORK_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let rel_root = PathBuf::from(format!("./.tmp_tl_rel_test_{}_{}", std::process::id(), seq));
        let _cleanup = DirCleanup(rel_root.clone());
        let snap_dir = rel_root.join("snapshots/2026-12-07/1");
        std::fs::create_dir_all(&snap_dir).unwrap();

        let rel_jpg = snap_dir.join("180000.jpg");
        let status = std::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=640x480:d=0.1",
                "-frames:v",
                "1",
                rel_jpg.to_str().unwrap(),
            ])
            .output()
            .expect("ffmpeg must be installed");
        assert!(status.status.success(), "failed generating relative test jpg");

        let cameras = vec![TimelapseCameraInput {
            camera_id: 1,
            camera_name: "Garage".to_string(),
            frames: vec![TimelapseFrameInput {
                path: rel_jpg,
                timestamp_label: "2026-12-07 18:00".to_string(),
            }],
        }];

        let rel_output = rel_root.join("videos/2026-12-07.mp4");
        let result = encode_timelapse_mp4(&cameras, &rel_output, 5)
            .await
            .expect("encode_timelapse_mp4 must handle relative snapshot and output paths");
        assert!(result.file_size_bytes > 0);
        assert!(rel_output.exists());
    }

    #[test]
    fn chunk_frames_for_vf_respects_frame_count_and_filter_byte_budget() {
        let long_name = "Camera With A Very Long Descriptive Location Name 0123456789";
        let frames: Vec<TimelapseFrameInput> = (0..55)
            .map(|i| TimelapseFrameInput {
                path: PathBuf::from(format!("/tmp/frame_{i:02}.jpg")),
                timestamp_label: format!("2026-12-07 12:{i:02}"),
            })
            .collect();

        let font = Path::new("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf");
        let chunks = chunk_frames_for_vf(1, long_name, &frames, 0.25, Some(font));
        assert!(chunks.len() >= 3);
        let total: usize = chunks.iter().map(|c| c.len()).sum();
        assert_eq!(total, frames.len());
        for chunk in chunks {
            assert!(chunk.len() <= MAX_FRAMES_PER_CHUNK);
            let vf = build_timelapse_segment_filter(1, long_name, chunk, 0.25, Some(font), true);
            assert!(vf.len() <= MAX_VF_FILTER_BYTES);
        }
    }
}
