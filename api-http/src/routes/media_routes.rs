use crate::{
    dto::{
        DetectedObjectResponse, DetectionResponse, GenericMessageResponse, RecordingClipQuery,
        RecordingListQuery, RecordingPlaybackPrefetchRequest, RecordingPlaybackQuery,
        RecordingSummaryQuery, RecordingTimelineQuery,
    },
    state::AppState,
};
use app_core::domain::camera::{Recording, RecordingSegment, RecordingSummary};
use app_services::{MediaServiceError, PlaybackWindowRequest};
use axum::{
    Json,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::Engine as _;
use super::parse_flexible_datetime;
use chrono::{DateTime, Utc};
use std::io::SeekFrom;
use tokio::io::{AsyncReadExt, AsyncSeekExt};
use tracing::error;

fn parse_query_date(raw: Option<&str>) -> DateTime<Utc> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| parse_flexible_datetime(s, false).ok())
        .unwrap_or_else(Utc::now)
}

#[utoipa::path(
    get,
    path = "/api/v1/cameras/{id}/snapshot",
    tag = "Media",
    params(
        ("id" = i64, Path, description = "Camera ID")
    ),
    responses(
        (status = 200, description = "Camera snapshot image", content_type = "image/jpeg"),
        (status = 404, description = "Camera not found or failed", body = GenericMessageResponse)
    )
)]
pub async fn get_snapshot(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Response, (StatusCode, Json<GenericMessageResponse>)> {
    match state.media_service.get_snapshot(id).await {
        Ok(bytes) => {
            let mut headers = HeaderMap::new();
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
            Ok((headers, Body::from(bytes)).into_response())
        }
        Err(err) => {
            error!("Error getting snapshot for camera {}: {}", id, err);
            Err((
                StatusCode::NOT_FOUND,
                Json(GenericMessageResponse {
                    success: false,
                    message: err.to_string(),
                }),
            ))
        }
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/cameras/{id}/detect",
    tag = "Media",
    params(
        ("id" = i64, Path, description = "Camera ID")
    ),
    responses(
        (status = 200, description = "Detected objects with YOLO", body = DetectionResponse),
        (status = 400, description = "Detection error", body = GenericMessageResponse)
    )
)]
pub async fn detect_objects(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<DetectionResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    match state.media_service.detect_objects(id).await {
        Ok(outcome) => {
            let detected = outcome
                .objects
                .into_iter()
                .map(|obj| DetectedObjectResponse {
                    class: obj.class.to_string(),
                    confidence: obj.confidence,
                    x1: obj.bbox.x1,
                    y1: obj.bbox.y1,
                    x2: obj.bbox.x2,
                    y2: obj.bbox.y2,
                })
                .collect();

            let snapshot_base64 =
                Some(base64::engine::general_purpose::STANDARD.encode(&outcome.snapshot));

            Ok(Json(DetectionResponse {
                camera_id: outcome.camera_id,
                camera_name: outcome.camera_name,
                objects: detected,
                snapshot_base64,
            }))
        }
        Err(err) => {
            error!("Error running detection for camera {}: {}", id, err);
            Err((
                StatusCode::BAD_REQUEST,
                Json(GenericMessageResponse {
                    success: false,
                    message: err.to_string(),
                }),
            ))
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/cameras/{id}/recordings/summary",
    tag = "Media",
    params(
        ("id" = i64, Path, description = "Camera ID"),
        ("days" = Option<i64>, Query, description = "Number of days in the past to query (default 7)")
    ),
    responses(
        (status = 200, description = "Recording summary", body = RecordingSummary),
        (status = 404, description = "Camera not found or API error", body = GenericMessageResponse)
    )
)]
pub async fn get_recording_summary(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<RecordingSummaryQuery>,
) -> Result<Json<RecordingSummary>, (StatusCode, Json<GenericMessageResponse>)> {
    let days = query.days.unwrap_or(7);
    match state
        .media_service
        .get_recording_summary(id, Some(days))
        .await
    {
        Ok(summary) => Ok(Json(summary)),
        Err(err) => {
            error!("Error getting recording summary for camera {}: {}", id, err);
            Err((
                StatusCode::NOT_FOUND,
                Json(GenericMessageResponse {
                    success: false,
                    message: err.to_string(),
                }),
            ))
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/cameras/{id}/recordings",
    tag = "Media",
    params(
        ("id" = i64, Path, description = "Camera ID"),
        ("date" = Option<String>, Query, description = "Date string (e.g. 2026-11-23, ISO8601)"),
        ("clip_seconds" = Option<u64>, Query, description = "Clip search window in seconds")
    ),
    responses(
        (status = 200, description = "List of recording files", body = Vec<Recording>),
        (status = 404, description = "Camera not found or API error", body = GenericMessageResponse)
    )
)]
pub async fn get_recording_list(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<RecordingListQuery>,
) -> Result<Json<Vec<Recording>>, (StatusCode, Json<GenericMessageResponse>)> {
    let date = parse_query_date(query.date.as_deref());
    match state
        .media_service
        .get_recording_list(id, date, query.clip_seconds)
        .await
    {
        Ok(recordings) => Ok(Json(recordings)),
        Err(err) => {
            error!("Error getting recording list for camera {}: {}", id, err);
            Err((
                StatusCode::NOT_FOUND,
                Json(GenericMessageResponse {
                    success: false,
                    message: err.to_string(),
                }),
            ))
        }
    }
}

fn parse_required_rfc3339(raw: Option<&str>, field: &str) -> Result<DateTime<Utc>, String> {
    let trimmed = raw
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("missing required '{field}' RFC3339 query parameter"))?;
    DateTime::parse_from_rfc3339(trimmed)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|_| format!("invalid '{field}' timestamp '{trimmed}' (expected RFC3339)"))
}

#[utoipa::path(
    get,
    path = "/api/v1/cameras/{id}/recordings/timeline",
    tag = "Media",
    params(
        ("id" = i64, Path, description = "Camera ID"),
        ("from" = String, Query, description = "Inclusive range start (RFC3339 UTC)"),
        ("to" = String, Query, description = "Exclusive range end (RFC3339 UTC, span <= 48h)")
    ),
    responses(
        (status = 200, description = "UTC-normalized recording segments intersecting [from, to]", body = Vec<RecordingSegment>),
        (status = 400, description = "Invalid or oversized (> 48h) time range", body = GenericMessageResponse),
        (status = 404, description = "Camera not found or API error", body = GenericMessageResponse)
    )
)]
pub async fn get_recording_timeline(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<RecordingTimelineQuery>,
) -> Result<Response, ApiErrorResponse> {
    let from = parse_required_rfc3339(query.from.as_deref(), "from").map_err(playback_bad_request)?;
    let to = parse_required_rfc3339(query.to.as_deref(), "to").map_err(playback_bad_request)?;

    let segments = state
        .media_service
        .get_recording_timeline(id, from, to)
        .await
        .map_err(|err| map_media_service_error(id, "getting recording timeline", err))?;

    let playback_cfg = state.media_service.playback_config();
    let mut headers = HeaderMap::new();
    if let Ok(val) = HeaderValue::from_str(&playback_cfg.window_seconds.to_string()) {
        headers.insert(HeaderName::from_static("x-playback-window-seconds"), val);
    }
    if let Ok(val) = HeaderValue::from_str(&playback_cfg.prefetch_lead_seconds.to_string()) {
        headers.insert(
            HeaderName::from_static("x-playback-prefetch-lead-seconds"),
            val,
        );
    }

    Ok((headers, Json(segments)).into_response())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ByteRangeDecision {
    Full,
    Partial { start: u64, end: u64 },
    Unsatisfiable,
}

pub(crate) fn parse_byte_range(range_header: Option<&str>, file_len: u64) -> ByteRangeDecision {
    let Some(raw) = range_header.map(str::trim).filter(|s| !s.is_empty()) else {
        return ByteRangeDecision::Full;
    };

    let Some(spec) = raw
        .strip_prefix("bytes=")
        .or_else(|| raw.strip_prefix("BYTES="))
    else {
        return ByteRangeDecision::Full;
    };

    if spec.contains(',') {
        return ByteRangeDecision::Full;
    }

    let Some((start_str, end_str)) = spec.split_once('-') else {
        return ByteRangeDecision::Full;
    };
    let start_str = start_str.trim();
    let end_str = end_str.trim();

    if file_len == 0 {
        return ByteRangeDecision::Unsatisfiable;
    }

    if start_str.is_empty() {
        let Ok(suffix) = end_str.parse::<u64>() else {
            return ByteRangeDecision::Full;
        };
        if suffix == 0 {
            return ByteRangeDecision::Unsatisfiable;
        }
        let start = file_len.saturating_sub(suffix);
        return ByteRangeDecision::Partial {
            start,
            end: file_len - 1,
        };
    }

    let Ok(start) = start_str.parse::<u64>() else {
        return ByteRangeDecision::Full;
    };
    if start >= file_len {
        return ByteRangeDecision::Unsatisfiable;
    }

    let end = if end_str.is_empty() {
        file_len - 1
    } else {
        let Ok(parsed_end) = end_str.parse::<u64>() else {
            return ByteRangeDecision::Full;
        };
        if parsed_end < start {
            return ByteRangeDecision::Unsatisfiable;
        }
        parsed_end.min(file_len - 1)
    };

    ByteRangeDecision::Partial { start, end }
}

struct CleanupTempFile(Option<std::path::PathBuf>);

impl Drop for CleanupTempFile {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn stream_file_slice(
    file: tokio::fs::File,
    remaining: u64,
    cleanup_path: Option<std::path::PathBuf>,
) -> Body {
    const CHUNK_SIZE: usize = 64 * 1024;
    let cleanup = CleanupTempFile(cleanup_path);
    let stream = futures_util::stream::try_unfold(
        (file, remaining, cleanup),
        |(mut f, rem, cleanup)| async move {
            if rem == 0 {
                return Ok::<_, std::io::Error>(None);
            }
            let to_read = (rem as usize).min(CHUNK_SIZE);
            let mut buf = vec![0u8; to_read];
            let n = f.read(&mut buf).await?;
            if n == 0 {
                return Ok(None);
            }
            buf.truncate(n);
            Ok(Some((
                axum::body::Bytes::from(buf),
                (f, rem - n as u64, cleanup),
            )))
        },
    );
    Body::from_stream(stream)
}

async fn serve_mp4_with_range(
    path: &std::path::Path,
    range_header: Option<&str>,
) -> std::io::Result<Response> {
    serve_mp4_with_range_opts(path, range_header, None, "private, max-age=300").await
}

pub(crate) async fn serve_mp4_with_range_opts(
    path: &std::path::Path,
    range_header: Option<&str>,
    content_disposition: Option<&str>,
    cache_control: &str,
) -> std::io::Result<Response> {
    let mut file = tokio::fs::File::open(path).await?;
    let file_len = file.metadata().await?.len();

    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
    headers.insert(header::ACCEPT_RANGES, HeaderValue::from_static("bytes"));
    if let Ok(cache_val) = HeaderValue::from_str(cache_control) {
        headers.insert(header::CACHE_CONTROL, cache_val);
    }
    if let Some(disposition) = content_disposition
        && let Ok(disp_val) = HeaderValue::from_str(disposition)
    {
        headers.insert(header::CONTENT_DISPOSITION, disp_val);
    }

    match parse_byte_range(range_header, file_len) {
        ByteRangeDecision::Full => {
            if let Ok(len_val) = HeaderValue::from_str(&file_len.to_string()) {
                headers.insert(header::CONTENT_LENGTH, len_val);
            }
            let body = stream_file_slice(file, file_len, None);
            Ok((StatusCode::OK, headers, body).into_response())
        }
        ByteRangeDecision::Partial { start, end } => {
            let slice_len = end - start + 1;
            file.seek(SeekFrom::Start(start)).await?;
            if let Ok(len_val) = HeaderValue::from_str(&slice_len.to_string()) {
                headers.insert(header::CONTENT_LENGTH, len_val);
            }
            if let Ok(range_val) =
                HeaderValue::from_str(&format!("bytes {start}-{end}/{file_len}"))
            {
                headers.insert(header::CONTENT_RANGE, range_val);
            }
            let body = stream_file_slice(file, slice_len, None);
            Ok((StatusCode::PARTIAL_CONTENT, headers, body).into_response())
        }
        ByteRangeDecision::Unsatisfiable => {
            if let Ok(range_val) = HeaderValue::from_str(&format!("bytes */{file_len}")) {
                headers.insert(header::CONTENT_RANGE, range_val);
            }
            Ok((StatusCode::RANGE_NOT_SATISFIABLE, headers, Body::empty()).into_response())
        }
    }
}

type ApiErrorResponse = (StatusCode, Json<GenericMessageResponse>);

struct ParsedPlaybackBounds {
    segment_begin: DateTime<Utc>,
    segment_end: DateTime<Utc>,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
}

impl ParsedPlaybackBounds {
    fn as_window_request<'a>(&self, segment_name: Option<&'a str>) -> PlaybackWindowRequest<'a> {
        PlaybackWindowRequest {
            segment_begin: self.segment_begin,
            segment_end: self.segment_end,
            start: self.start,
            end: self.end,
            segment_name,
        }
    }
}

fn playback_bad_request(message: String) -> ApiErrorResponse {
    (
        StatusCode::BAD_REQUEST,
        Json(GenericMessageResponse {
            success: false,
            message,
        }),
    )
}

fn parse_playback_bounds(
    segment_begin: Option<&str>,
    segment_end: Option<&str>,
    start: Option<&str>,
    end: Option<&str>,
) -> Result<ParsedPlaybackBounds, ApiErrorResponse> {
    Ok(ParsedPlaybackBounds {
        segment_begin: parse_required_rfc3339(segment_begin, "segment_begin")
            .map_err(playback_bad_request)?,
        segment_end: parse_required_rfc3339(segment_end, "segment_end")
            .map_err(playback_bad_request)?,
        start: parse_required_rfc3339(start, "start").map_err(playback_bad_request)?,
        end: parse_required_rfc3339(end, "end").map_err(playback_bad_request)?,
    })
}

fn map_media_service_error(
    id: i64,
    action: &str,
    err: MediaServiceError,
) -> ApiErrorResponse {
    match err {
        MediaServiceError::InvalidRange(msg) => playback_bad_request(msg),
        MediaServiceError::NotFound(msg) => (
            StatusCode::NOT_FOUND,
            Json(GenericMessageResponse {
                success: false,
                message: msg,
            }),
        ),
        MediaServiceError::Internal(err) => {
            error!("Error {action} for camera {id}: {err}");
            (
                StatusCode::BAD_GATEWAY,
                Json(GenericMessageResponse {
                    success: false,
                    message: err.to_string(),
                }),
            )
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/cameras/{id}/recordings/playback",
    tag = "Media",
    params(
        ("id" = i64, Path, description = "Camera ID"),
        ("segment_begin" = String, Query, description = "Segment start (RFC3339 UTC)"),
        ("segment_end" = String, Query, description = "Segment end (RFC3339 UTC)"),
        ("start" = String, Query, description = "Requested playback window start (RFC3339 UTC)"),
        ("end" = String, Query, description = "Requested playback window end (RFC3339 UTC)"),
        ("segment_name" = Option<String>, Query, description = "Optional vendor segment file/URI hint")
    ),
    responses(
        (status = 200, description = "Browser-compatible H.264/AAC MP4 playback window", content_type = "video/mp4"),
        (status = 206, description = "Partial MP4 byte range", content_type = "video/mp4"),
        (status = 400, description = "Invalid timestamps or empty window", body = GenericMessageResponse),
        (status = 404, description = "Camera or recording segment not found", body = GenericMessageResponse),
        (status = 416, description = "Range Not Satisfiable")
    )
)]
pub async fn get_recording_playback(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<RecordingPlaybackQuery>,
    req_headers: HeaderMap,
) -> Result<Response, (StatusCode, Json<GenericMessageResponse>)> {
    let bounds = parse_playback_bounds(
        query.segment_begin.as_deref(),
        query.segment_end.as_deref(),
        query.start.as_deref(),
        query.end.as_deref(),
    )?;

    let prepared = state
        .media_service
        .prepare_playback_window(id, bounds.as_window_request(query.segment_name.as_deref()))
        .await
        .map_err(|err| map_media_service_error(id, "preparing playback window", err))?;

    let range_header = req_headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());

    serve_mp4_with_range(&prepared.path, range_header)
        .await
        .map_err(|err| {
            error!(
                "Error serving playback MP4 {:?} for camera {}: {}",
                prepared.path, id, err
            );
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(GenericMessageResponse {
                    success: false,
                    message: format!("Failed to stream playback MP4: {err}"),
                }),
            )
        })
}

#[utoipa::path(
    post,
    path = "/api/v1/cameras/{id}/recordings/playback/prefetch",
    tag = "Media",
    params(
        ("id" = i64, Path, description = "Camera ID")
    ),
    request_body = RecordingPlaybackPrefetchRequest,
    responses(
        (status = 202, description = "Background playback window prefetch scheduled", body = GenericMessageResponse),
        (status = 400, description = "Invalid timestamps or empty window", body = GenericMessageResponse),
        (status = 404, description = "Camera not found", body = GenericMessageResponse)
    )
)]
pub async fn post_recording_playback_prefetch(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(body): Json<RecordingPlaybackPrefetchRequest>,
) -> Result<(StatusCode, Json<GenericMessageResponse>), (StatusCode, Json<GenericMessageResponse>)> {
    let bounds = parse_playback_bounds(
        Some(body.segment_begin.as_str()),
        Some(body.segment_end.as_str()),
        Some(body.start.as_str()),
        Some(body.end.as_str()),
    )?;

    state
        .media_service
        .prefetch_playback_window(id, bounds.as_window_request(body.segment_name.as_deref()))
        .await
        .map_err(|err| map_media_service_error(id, "scheduling playback prefetch", err))?;

    Ok((
        StatusCode::ACCEPTED,
        Json(GenericMessageResponse {
            success: true,
            message: "Playback prefetch scheduled".to_string(),
        }),
    ))
}

#[utoipa::path(
    get,
    path = "/api/v1/cameras/{id}/recordings/clip",
    tag = "Media",
    params(
        ("id" = i64, Path, description = "Camera ID"),
        ("start" = String, Query, description = "Clip start timestamp (RFC3339 UTC)"),
        ("end" = String, Query, description = "Clip end timestamp (RFC3339 UTC, <= 600s within a single segment)")
    ),
    responses(
        (status = 200, description = "Single-segment H.264/AAC MP4 clip attachment", content_type = "video/mp4"),
        (status = 400, description = "Invalid, oversized (> 600s), or cross-segment clip range", body = GenericMessageResponse),
        (status = 404, description = "Camera or recording not found", body = GenericMessageResponse)
    )
)]
pub async fn download_recording_clip(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<RecordingClipQuery>,
) -> Result<Response, (StatusCode, Json<GenericMessageResponse>)> {
    let start =
        parse_required_rfc3339(query.start.as_deref(), "start").map_err(playback_bad_request)?;
    let end = parse_required_rfc3339(query.end.as_deref(), "end").map_err(playback_bad_request)?;

    let exported = state
        .media_service
        .export_recording_clip(id, start, end)
        .await
        .map_err(|err| map_media_service_error(id, "exporting recording clip", err))?;

    let cleanup = CleanupTempFile(Some(exported.path.clone()));
    let file = tokio::fs::File::open(&exported.path).await.map_err(|err| {
        error!("Error opening exported clip {:?}: {}", exported.path, err);
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(GenericMessageResponse {
                success: false,
                message: format!("Failed to open exported clip: {err}"),
            }),
        )
    })?;
    let file_len = file.metadata().await.map(|m| m.len()).unwrap_or(0);

    let mut headers = HeaderMap::new();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
    if let Ok(val) =
        HeaderValue::from_str(&format!("attachment; filename=\"{}\"", exported.filename))
    {
        headers.insert(header::CONTENT_DISPOSITION, val);
    }
    if let Ok(len_val) = HeaderValue::from_str(&file_len.to_string()) {
        headers.insert(header::CONTENT_LENGTH, len_val);
    }

    std::mem::forget(cleanup);
    let body = stream_file_slice(file, file_len, Some(exported.path));
    Ok((StatusCode::OK, headers, body).into_response())
}

#[utoipa::path(
    get,
    path = "/api/v1/cameras/{id}/recordings/download",
    tag = "Media",
    params(
        ("id" = i64, Path, description = "Camera ID"),
        ("date" = Option<String>, Query, description = "Date string (e.g. 2026-11-23, ISO8601)"),
        ("clip_seconds" = Option<u64>, Query, description = "Clip duration in seconds")
    ),
    responses(
        (status = 200, description = "Recording video file", content_type = "video/mp4"),
        (status = 404, description = "Recording not found or download error", body = GenericMessageResponse)
    )
)]
pub async fn download_recording(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<RecordingListQuery>,
) -> Result<Response, (StatusCode, Json<GenericMessageResponse>)> {
    let date = parse_query_date(query.date.as_deref());
    match state
        .media_service
        .download_recording(id, date, query.clip_seconds)
        .await
    {
        Ok(file_path) => match tokio::fs::read(&file_path).await {
            Ok(bytes) => {
                let filename = std::path::Path::new(&file_path)
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("recording.mp4");

                let mut headers = HeaderMap::new();
                headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("video/mp4"));
                if let Ok(val) =
                    HeaderValue::from_str(&format!("attachment; filename=\"{}\"", filename))
                {
                    headers.insert(header::CONTENT_DISPOSITION, val);
                }
                tokio::fs::remove_file(&file_path).await.ok();
                Ok((headers, Body::from(bytes)).into_response())
            }
            Err(err) => {
                error!("Error reading downloaded recording {}: {}", file_path, err);
                Err((
                    StatusCode::INTERNAL_SERVER_ERROR,
                    Json(GenericMessageResponse {
                        success: false,
                        message: format!("Failed to read downloaded file: {}", err),
                    }),
                ))
            }
        },
        Err(err) => {
            error!("Error downloading recording for camera {}: {}", id, err);
            Err((
                StatusCode::NOT_FOUND,
                Json(GenericMessageResponse {
                    success: false,
                    message: err.to_string(),
                }),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::local_naive_to_utc;
    use super::*;
    use chrono::{NaiveDate, NaiveDateTime};

    #[test]
    fn test_parse_query_date_rfc3339_preserves_utc() {
        let parsed = parse_query_date(Some("2026-11-23T14:30:00Z"));
        assert_eq!(parsed.to_rfc3339(), "2026-11-23T14:30:00+00:00");
    }

    #[test]
    fn test_parse_query_date_naive_datetime_uses_local_timezone() {
        let raw = "2026-11-23 14:30:00";
        let naive = NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S").unwrap();
        let expected = local_naive_to_utc(naive);
        assert_eq!(parse_query_date(Some(raw)), expected);
    }

    #[test]
    fn test_parse_query_date_only_uses_local_midnight() {
        let raw = "2026-11-23";
        let naive = NaiveDate::parse_from_str(raw, "%Y-%m-%d")
            .unwrap()
            .and_hms_opt(0, 0, 0)
            .unwrap();
        let expected = local_naive_to_utc(naive);
        assert_eq!(parse_query_date(Some(raw)), expected);
    }

    struct DummyDetector;
    impl app_core::traits::object_detector::ObjectDetector for DummyDetector {
        fn detect(
            &mut self,
            _: &[u8],
            _: f32,
            _: &[app_core::domain::object::ObjectClass],
        ) -> anyhow::Result<Vec<app_core::domain::object::Object>> {
            Ok(vec![])
        }
    }

    struct DummyOnvifClient;
    #[async_trait::async_trait]
    impl app_core::traits::onvif_camera_client::OnvifCameraClient for DummyOnvifClient {
        async fn get_snapshot_uri(&self) -> anyhow::Result<String> {
            Ok(String::new())
        }
        async fn get_rtsp_uri(&self) -> anyhow::Result<String> {
            Ok(String::new())
        }
        async fn get_rtsp_channels(&self) -> anyhow::Result<Vec<(String, String)>> {
            Ok(vec![])
        }
        async fn snapshot(&self) -> anyhow::Result<Vec<u8>> {
            Ok(vec![])
        }
        async fn snapshot_via_rtsp(&self) -> anyhow::Result<Vec<u8>> {
            Ok(vec![])
        }
        async fn snapshot_via_rtsp_uri(&self, _: &str) -> anyhow::Result<Vec<u8>> {
            Ok(vec![])
        }
        async fn get_event_message(
            &self,
        ) -> anyhow::Result<Option<app_core::domain::camera::OnvifCameraEvent>> {
            Ok(None)
        }
        fn connected(&self) -> bool {
            true
        }
        fn get_connection_data(&self) -> app_core::domain::camera::CameraConnectionData {
            app_core::domain::camera::CameraConnectionData {
                uri: "http://127.0.0.1/onvif/device_service".to_string(),
                username: String::new(),
                password: String::new(),
            }
        }
        async fn create_user_and_fix_snapshot_uri(
            &self,
            _: &str,
            _: &str,
        ) -> anyhow::Result<String> {
            Ok(String::new())
        }
        async fn unsubscribe(&self) {}
        async fn renew_subscription(&self, _: &str) {}
        async fn get_device_info(&self) -> anyhow::Result<app_core::domain::camera::DeviceInfo> {
            anyhow::bail!("unused")
        }
    }

    struct MockApiClient {
        segments: Vec<RecordingSegment>,
    }

    #[async_trait::async_trait]
    impl app_core::traits::api_camera_client::ApiCameraClient for MockApiClient {
        async fn init(&mut self, _: Option<String>, _: Option<String>, _: Option<String>) {}
        async fn get_recordings(
            &self,
            _: DateTime<Utc>,
            _: chrono::Duration,
        ) -> anyhow::Result<Vec<Recording>> {
            Ok(vec![])
        }
        async fn get_recordings_range(
            &self,
            _start: DateTime<Utc>,
            _end: DateTime<Utc>,
        ) -> anyhow::Result<Vec<RecordingSegment>> {
            Ok(self.segments.clone())
        }
        async fn get_recording_summary(
            &self,
            _: Option<DateTime<Utc>>,
            _: Option<DateTime<Utc>>,
        ) -> anyhow::Result<RecordingSummary> {
            Ok(RecordingSummary::default())
        }
        async fn get_recording_list(
            &self,
            _: DateTime<Utc>,
            _: chrono::Duration,
        ) -> anyhow::Result<Vec<Recording>> {
            Ok(vec![])
        }
        async fn download_recording(
            &self,
            _: &[Recording],
            _: DateTime<Utc>,
            _: chrono::Duration,
            _: String,
        ) -> anyhow::Result<String> {
            anyhow::bail!("unused")
        }
        async fn download_recording_segment_raw(
            &self,
            _: &RecordingSegment,
            _: DateTime<Utc>,
            _: DateTime<Utc>,
            target_stem: &str,
        ) -> anyhow::Result<app_core::domain::camera::RawRecordingDownload> {
            let path = format!("{target_stem}.dav");
            if let Some(parent) = std::path::Path::new(&path).parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(&path, b"RAW_DAV").await?;
            Ok(app_core::domain::camera::RawRecordingDownload {
                file_path: path,
                covers_full_segment: true,
                input_format: None,
            })
        }
        async fn set_optical_zoom(&self, _: u8) -> anyhow::Result<()> {
            Ok(())
        }
        async fn reboot(&self) -> anyhow::Result<()> {
            Ok(())
        }
    }

    async fn build_media_test_state(segments: Vec<RecordingSegment>) -> (AppState, String) {
        build_media_test_state_with_playback(segments, None).await
    }

    async fn build_media_test_state_with_playback(
        segments: Vec<RecordingSegment>,
        playback_cache: Option<std::sync::Arc<app_services::PlaybackCache>>,
    ) -> (AppState, String) {
        let mock_api: std::sync::Arc<dyn app_core::traits::api_camera_client::ApiCameraClient> =
            std::sync::Arc::new(MockApiClient { segments });
        build_media_test_state_with_api(mock_api, playback_cache).await
    }

    async fn build_media_test_state_with_api(
        mock_api: std::sync::Arc<dyn app_core::traits::api_camera_client::ApiCameraClient>,
        playback_cache: Option<std::sync::Arc<app_services::PlaybackCache>>,
    ) -> (AppState, String) {
        use app_core::domain::{
            camera::{CameraData, CameraStatus, SnapshotMethod},
            config::{AuthConfig, BotConfig, DetectorConfig, StreamingConfig},
        };
        use app_services::{
            AuthService, CameraService, ConfigService, EventService, MediaService, StreamManager,
        };
        use repository::{db_store::DbStore, memory_repository::MemoryRepository};
        use std::{collections::HashMap, sync::Arc};
        use tokio::sync::Mutex;

        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let repo = Arc::new(MemoryRepository::new(
            BotConfig {
                polling_seconds: 1,
                between_seconds: 600,
                send_errors: false,
                auto_renewal: false,
                recording_clip: 10,
                detector: DetectorConfig {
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
        repo.add_camera(CameraData {
            id: 0,
            name: "FrontCam".to_string(),
            address: "192.168.1.50".to_string(),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Rtsp,
            rtsp_uri: None,
            multi_channel_detection: false,
            timelapse_enabled: true,
            device_info: None,
            onvif_client: Arc::new(DummyOnvifClient),
            api_camera_client: Some(mock_api),
            subscriptors: vec![],
            status: CameraStatus {
                last_polling: None,
                last_error: None,
                last_error_notified: false,
                last_notification_by_chat_id: HashMap::new(),
                event_subscription_failures: 0,
                api_snapshot_failures: 0,
            },
        })
        .await
        .unwrap();

        let auth_service = Arc::new(AuthService::new(AuthConfig {
            enabled: true,
            username: "admin".to_string(),
            password: "admin".to_string(),
            jwt_secret: "test-jwt-secret".to_string(),
            token_expiration_hours: 1,
        }));
        let token = auth_service
            .login(&app_services::LoginRequest {
                username: "admin".to_string(),
                password: "admin".to_string(),
            })
            .unwrap()
            .token;

        let media_service = match playback_cache {
            Some(cache) => MediaService::with_playback_cache(
                repo.clone(),
                Arc::new(Mutex::new(DummyDetector)),
                cache,
            ),
            None => MediaService::new(repo.clone(), Arc::new(Mutex::new(DummyDetector))),
        };

        let media_service = Arc::new(media_service);
        let timelapse_service = Arc::new(app_services::TimelapseService::new(
            repo.clone(),
            media_service.clone(),
            std::env::temp_dir().join("oet_http_media_test_tl"),
        ));

        let state = AppState {
            auth_service,
            camera_service: Arc::new(CameraService::new(repo.clone())),
            media_service,
            config_service: Arc::new(ConfigService::new(repo.clone())),
            stream_manager: Arc::new(StreamManager::new(repo, StreamingConfig::default())),
            event_service: Arc::new(EventService::new(store, std::env::temp_dir())),
            timelapse_service,
        };
        (state, token)
    }

    #[tokio::test]
    async fn timeline_endpoint_validates_auth_range_and_returns_sorted_utc_segments() {
        use axum::http::Request;
        use chrono::TimeZone;
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        use utoipa::OpenApi;

        let seg1 = RecordingSegment::new(
            "/mnt/sd/a.dav",
            Utc.with_ymd_and_hms(2026, 12, 4, 8, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 8, 10, 0).unwrap(),
            2.5,
        );
        let seg2 = RecordingSegment::new(
            "/mnt/sd/b.dav",
            Utc.with_ymd_and_hms(2026, 12, 4, 14, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 14, 20, 0).unwrap(),
            5.0,
        );
        let (state, token) = build_media_test_state(vec![seg2.clone(), seg1.clone()]).await;
        let app = crate::create_router(state);

        // Unauthorized without token
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/cameras/1/recordings/timeline?from=2026-12-04T00:00:00Z&to=2026-12-05T00:00:00Z")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Invalid / missing / >48h ranges return 400 Bad Request
        for bad_uri in [
            "/api/v1/cameras/1/recordings/timeline",
            "/api/v1/cameras/1/recordings/timeline?from=bad&to=2026-12-05T00:00:00Z",
            "/api/v1/cameras/1/recordings/timeline?from=2026-12-05T00:00:00Z&to=2026-12-04T00:00:00Z",
            "/api/v1/cameras/1/recordings/timeline?from=2026-12-04T00:00:00Z&to=2026-12-06T00:00:01Z",
        ] {
            let bad = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(bad_uri)
                        .header(header::AUTHORIZATION, format!("Bearer {token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(bad.status(), StatusCode::BAD_REQUEST, "expected 400 for {bad_uri}");
        }

        // Valid range returns 200 OK with sorted RecordingSegment list and timing headers
        let ok_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/cameras/1/recordings/timeline?from=2026-12-04T00:00:00Z&to=2026-12-05T00:00:00Z")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        assert_eq!(
            ok_resp
                .headers()
                .get("x-playback-window-seconds")
                .and_then(|v| v.to_str().ok()),
            Some("120")
        );
        assert_eq!(
            ok_resp
                .headers()
                .get("x-playback-prefetch-lead-seconds")
                .and_then(|v| v.to_str().ok()),
            Some("20")
        );
        let body_bytes = ok_resp.into_body().collect().await.unwrap().to_bytes();
        let segments: Vec<RecordingSegment> = serde_json::from_slice(&body_bytes).unwrap();
        assert_eq!(segments, vec![seg1, seg2]);

        // Missing camera returns 404 Not Found
        let missing = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/cameras/999/recordings/timeline?from=2026-12-04T00:00:00Z&to=2026-12-05T00:00:00Z")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);

        // OpenAPI spec exposes timeline route and RecordingSegment schema
        let openapi = crate::ApiDoc::openapi();
        assert!(
            openapi
                .paths
                .paths
                .contains_key("/api/v1/cameras/{id}/recordings/timeline")
        );
        assert!(
            openapi
                .components
                .as_ref()
                .unwrap()
                .schemas
                .contains_key("RecordingSegment")
        );
    }

    #[tokio::test]
    async fn timeline_endpoint_exposes_custom_playback_timing_headers_from_config() {
        use axum::http::Request;
        use tower::ServiceExt;

        let cache_dir = std::env::temp_dir().join(format!(
            "oet_http_tl_cfg_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(1)
        ));
        let cfg = app_core::domain::config::RecordingPlaybackConfig {
            window_seconds: 90,
            prefetch_lead_seconds: 15,
            cache_dir: cache_dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let cache = std::sync::Arc::new(app_services::PlaybackCache::new(cfg));
        let (state, token) = build_media_test_state_with_playback(vec![], Some(cache)).await;
        let app = crate::create_router(state);

        let resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/cameras/1/recordings/timeline?from=2026-12-04T00:00:00Z&to=2026-12-05T00:00:00Z")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers()
                .get("x-playback-window-seconds")
                .and_then(|v| v.to_str().ok()),
            Some("90")
        );
        assert_eq!(
            resp.headers()
                .get("x-playback-prefetch-lead-seconds")
                .and_then(|v| v.to_str().ok()),
            Some("15")
        );

        let _ = tokio::fs::remove_dir_all(&cache_dir).await;
    }

    #[test]
    fn embedded_web_assets_include_day_timeline_and_day_switcher() {
        let index = crate::WebAssets::get("index.html").expect("index.html should be embedded");
        let html = std::str::from_utf8(&index.data).unwrap();
        for expected_id in [
            "id=\"recording-camera-select\"",
            "id=\"recording-prev-day-btn\"",
            "id=\"recording-date-input\"",
            "id=\"recording-next-day-btn\"",
            "id=\"recording-today-btn\"",
            "id=\"recording-timeline-container\"",
            "id=\"recording-segments-details\"",
        ] {
            assert!(html.contains(expected_id), "index.html missing {expected_id}");
        }

        let api_js = crate::WebAssets::get("js/api.js").expect("js/api.js should be embedded");
        let api_src = std::str::from_utf8(&api_js.data).unwrap();
        assert!(api_src.contains("getRecordingTimeline"));

        let timeline_js = crate::WebAssets::get("js/recording-timeline.js")
            .expect("js/recording-timeline.js should be embedded");
        let timeline_src = std::str::from_utf8(&timeline_js.data).unwrap();
        assert!(timeline_src.contains("computeSegmentBarRects"));
        assert!(timeline_src.contains("computeZoomedViewport"));
        assert!(timeline_src.contains("computePinchViewport"));
        assert!(timeline_src.contains("timeline-zoom-in-btn"));
        assert!(timeline_src.contains("timeline-zoom-out-btn"));
        assert!(timeline_src.contains("timeline-zoom-reset-btn"));
        assert!(timeline_src.contains("No recording"));
    }

    #[test]
    fn embedded_web_assets_include_recording_player_and_controls() {
        let index = crate::WebAssets::get("index.html").expect("index.html should be embedded");
        let html = std::str::from_utf8(&index.data).unwrap();
        for expected_id in [
            "id=\"recording-player-stage\"",
            "id=\"recording-player-video\"",
            "id=\"recording-play-pause-btn\"",
            "id=\"recording-stop-btn\"",
            "id=\"recording-seek-back-btn\"",
            "id=\"recording-seek-fwd-btn\"",
            "id=\"recording-speed-select\"",
            "id=\"recording-mute-btn\"",
            "id=\"recording-volume-slider\"",
            "id=\"recording-current-time\"",
            "id=\"recording-interval-bounds\"",
            "id=\"recording-player-loading\"",
            "id=\"recording-player-error\"",
        ] {
            assert!(html.contains(expected_id), "index.html missing {expected_id}");
        }

        let api_js = crate::WebAssets::get("js/api.js").expect("js/api.js should be embedded");
        let api_src = std::str::from_utf8(&api_js.data).unwrap();
        assert!(api_src.contains("getRecordingPlaybackUrl"));

        let player_js = crate::WebAssets::get("js/recording-player.js")
            .expect("js/recording-player.js should be embedded");
        let player_src = std::str::from_utf8(&player_js.data).unwrap();
        assert!(player_src.contains("export class RecordingPlayer"));
        assert!(player_src.contains("computePlaybackWindow"));
        assert!(player_src.contains("isTimestampInWindow"));
    }

    #[test]
    fn embedded_web_assets_include_clip_mode_controls_and_helpers() {
        let index = crate::WebAssets::get("index.html").expect("index.html should be embedded");
        let html = std::str::from_utf8(&index.data).unwrap();
        for expected_id in [
            "id=\"recording-clip-mode-btn\"",
            "id=\"recording-clip-panel\"",
            "id=\"recording-clip-start-input\"",
            "id=\"recording-clip-end-input\"",
            "id=\"recording-clip-duration\"",
            "id=\"recording-download-clip-btn\"",
            "id=\"recording-clip-feedback\"",
        ] {
            assert!(html.contains(expected_id), "index.html missing {expected_id}");
        }

        let api_js = crate::WebAssets::get("js/api.js").expect("js/api.js should be embedded");
        let api_src = std::str::from_utf8(&api_js.data).unwrap();
        assert!(api_src.contains("getRecordingClipUrl"));
        assert!(api_src.contains("downloadRecordingClip"));

        let timeline_js = crate::WebAssets::get("js/recording-timeline.js")
            .expect("js/recording-timeline.js should be embedded");
        let timeline_src = std::str::from_utf8(&timeline_js.data).unwrap();
        assert!(timeline_src.contains("MAX_CLIP_SECONDS"));
        assert!(timeline_src.contains("computeInitialClipRange"));
        assert!(timeline_src.contains("clampClipRangeToSegment"));
        assert!(timeline_src.contains("timeline-clip-handle-start"));
        assert!(timeline_src.contains("timeline-clip-handle-end"));
    }

    #[test]
    fn embedded_web_assets_include_recording_fullscreen_hud() {
        let index = crate::WebAssets::get("index.html").expect("index.html should be embedded");
        let html = std::str::from_utf8(&index.data).unwrap();
        for expected_id in [
            "id=\"recording-fullscreen-btn\"",
            "id=\"recording-fullscreen-exit-btn\"",
            "id=\"recording-fullscreen-hud-top\"",
            "id=\"recording-fullscreen-hud-bottom\"",
            "id=\"recording-fullscreen-timeline-slot\"",
            "id=\"recording-fullscreen-camera-title\"",
            "id=\"recording-fullscreen-date-label\"",
            "id=\"recording-fullscreen-status-badge\"",
        ] {
            assert!(html.contains(expected_id), "index.html missing {expected_id}");
        }

        let fs_js = crate::WebAssets::get("js/recording-fullscreen.js")
            .expect("js/recording-fullscreen.js should be embedded");
        let fs_src = std::str::from_utf8(&fs_js.data).unwrap();
        assert!(fs_src.contains("mapPlayerStateToFullscreenLiveState"));
        assert!(fs_src.contains("dockElementToSlot"));
        assert!(fs_src.contains("restoreDockedElement"));
    }

    #[tokio::test]
    async fn playback_endpoint_serves_200_206_416_and_validates_auth_and_query() {
        use axum::http::Request;
        use chrono::TimeZone;
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        use utoipa::OpenApi;

        struct FakePlaybackTranscoder {
            bytes: Vec<u8>,
        }
        #[async_trait::async_trait]
        impl app_services::MediaTranscoder for FakePlaybackTranscoder {
            async fn transcode_to_mp4(
                &self,
                _: &std::path::Path,
                output: &std::path::Path,
                _: Option<&str>,
                _: f64,
                _: f64,
            ) -> anyhow::Result<()> {
                tokio::fs::write(output, &self.bytes).await?;
                Ok(())
            }
        }

        let payload = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ".to_vec();
        let seg = RecordingSegment::new(
            "/mnt/sd/play.dav",
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 10, 0).unwrap(),
            4.0,
        );
        let cache_dir = std::env::temp_dir().join(format!(
            "oet_http_pb_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(1)
        ));
        let cfg = app_core::domain::config::RecordingPlaybackConfig {
            cache_dir: cache_dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let cache = std::sync::Arc::new(app_services::PlaybackCache::with_transcoder(
            cfg,
            std::sync::Arc::new(FakePlaybackTranscoder {
                bytes: payload.clone(),
            }),
        ));
        let (state, token) = build_media_test_state_with_playback(vec![seg], Some(cache)).await;
        let app = crate::create_router(state);

        let base_query = "segment_begin=2026-12-04T10:00:00Z&segment_end=2026-12-04T10:10:00Z&start=2026-12-04T10:00:00Z&end=2026-12-04T10:02:00Z&segment_name=%2Fmnt%2Fsd%2Fplay.dav";

        // Unauthorized without token
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/cameras/1/recordings/playback?{base_query}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Missing / invalid query returns 400
        let bad = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/cameras/1/recordings/playback?token={token}&start=bad"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

        // Missing camera returns 404
        let missing = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/cameras/999/recordings/playback?token={token}&{base_query}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);

        // Full 200 OK via ?token= query auth (used by <video src>)
        let full = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/cameras/1/recordings/playback?{base_query}&token={token}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(full.status(), StatusCode::OK);
        assert_eq!(
            full.headers().get(header::CONTENT_TYPE).unwrap(),
            "video/mp4"
        );
        assert_eq!(
            full.headers().get(header::ACCEPT_RANGES).unwrap(),
            "bytes"
        );
        let full_bytes = full.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(full_bytes.as_ref(), payload.as_slice());

        // 206 Partial Content: Range bytes=0-9
        let p1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/cameras/1/recordings/playback?{base_query}"))
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::RANGE, "bytes=0-9")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(p1.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            p1.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 0-9/36"
        );
        assert_eq!(p1.headers().get(header::CONTENT_LENGTH).unwrap(), "10");
        assert_eq!(
            p1.into_body().collect().await.unwrap().to_bytes().as_ref(),
            b"0123456789"
        );

        // 206 Partial Content: open-ended Range bytes=26-
        let p2 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/cameras/1/recordings/playback?{base_query}"))
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::RANGE, "bytes=26-")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(p2.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            p2.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 26-35/36"
        );
        assert_eq!(
            p2.into_body().collect().await.unwrap().to_bytes().as_ref(),
            b"QRSTUVWXYZ"
        );

        // 206 Partial Content: suffix Range bytes=-5
        let p3 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/cameras/1/recordings/playback?{base_query}"))
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::RANGE, "bytes=-5")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(p3.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            p3.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 31-35/36"
        );
        assert_eq!(
            p3.into_body().collect().await.unwrap().to_bytes().as_ref(),
            b"VWXYZ"
        );

        // 416 Range Not Satisfiable
        let unsatisfiable = app
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/cameras/1/recordings/playback?{base_query}"))
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::RANGE, "bytes=100-200")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unsatisfiable.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(
            unsatisfiable.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes */36"
        );

        let openapi = crate::ApiDoc::openapi();
        assert!(
            openapi
                .paths
                .paths
                .contains_key("/api/v1/cameras/{id}/recordings/playback")
        );
        let _ = tokio::fs::remove_dir_all(&cache_dir).await;
    }

    #[tokio::test]
    async fn playback_prefetch_endpoint_returns_202_validates_and_deduplicates() {
        use app_core::domain::camera::RawRecordingDownload;
        use axum::http::Request;
        use chrono::TimeZone;
        use http_body_util::BodyExt;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use tower::ServiceExt;
        use utoipa::OpenApi;

        struct CountingPrefetchApi {
            seg: RecordingSegment,
            downloads: std::sync::Arc<AtomicUsize>,
        }
        #[async_trait::async_trait]
        impl app_core::traits::api_camera_client::ApiCameraClient for CountingPrefetchApi {
            async fn init(&mut self, _: Option<String>, _: Option<String>, _: Option<String>) {}
            async fn get_recordings(
                &self,
                _: chrono::DateTime<Utc>,
                _: chrono::Duration,
            ) -> anyhow::Result<Vec<Recording>> {
                Ok(vec![])
            }
            async fn get_recordings_range(
                &self,
                _: chrono::DateTime<Utc>,
                _: chrono::DateTime<Utc>,
            ) -> anyhow::Result<Vec<RecordingSegment>> {
                Ok(vec![self.seg.clone()])
            }
            async fn get_recording_summary(
                &self,
                _: Option<chrono::DateTime<Utc>>,
                _: Option<chrono::DateTime<Utc>>,
            ) -> anyhow::Result<RecordingSummary> {
                Ok(RecordingSummary::default())
            }
            async fn get_recording_list(
                &self,
                _: chrono::DateTime<Utc>,
                _: chrono::Duration,
            ) -> anyhow::Result<Vec<Recording>> {
                Ok(vec![])
            }
            async fn download_recording(
                &self,
                _: &[Recording],
                _: chrono::DateTime<Utc>,
                _: chrono::Duration,
                _: String,
            ) -> anyhow::Result<String> {
                Err(anyhow::anyhow!("unused"))
            }
            async fn download_recording_segment_raw(
                &self,
                _: &RecordingSegment,
                _: chrono::DateTime<Utc>,
                _: chrono::DateTime<Utc>,
                target_stem: &str,
            ) -> anyhow::Result<RawRecordingDownload> {
                self.downloads.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                let p = format!("{target_stem}.dav");
                if let Some(parent) = std::path::Path::new(&p).parent() {
                    tokio::fs::create_dir_all(parent).await?;
                }
                tokio::fs::write(&p, b"RAW").await?;
                Ok(RawRecordingDownload {
                    file_path: p,
                    covers_full_segment: true,
                    input_format: None,
                })
            }
            async fn set_optical_zoom(&self, _: u8) -> anyhow::Result<()> {
                Ok(())
            }
            async fn reboot(&self) -> anyhow::Result<()> {
                Ok(())
            }
        }

        struct CountingPrefetchTranscoder {
            transcodes: std::sync::Arc<AtomicUsize>,
            bytes: Vec<u8>,
        }
        #[async_trait::async_trait]
        impl app_services::MediaTranscoder for CountingPrefetchTranscoder {
            async fn transcode_to_mp4(
                &self,
                _: &std::path::Path,
                output: &std::path::Path,
                _: Option<&str>,
                _: f64,
                _: f64,
            ) -> anyhow::Result<()> {
                self.transcodes.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(std::time::Duration::from_millis(40)).await;
                tokio::fs::write(output, &self.bytes).await?;
                Ok(())
            }
        }

        let seg = RecordingSegment::new(
            "/mnt/sd/prefetch.dav",
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 10, 0).unwrap(),
            10.0,
        );
        let downloads = std::sync::Arc::new(AtomicUsize::new(0));
        let transcodes = std::sync::Arc::new(AtomicUsize::new(0));
        let payload = b"PREFETCH_MP4_BYTES".to_vec();

        let cache_dir = std::env::temp_dir().join(format!(
            "oet_http_prefetch_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(1)
        ));
        let cfg = app_core::domain::config::RecordingPlaybackConfig {
            cache_dir: cache_dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let cache = std::sync::Arc::new(app_services::PlaybackCache::with_transcoder(
            cfg,
            std::sync::Arc::new(CountingPrefetchTranscoder {
                transcodes: transcodes.clone(),
                bytes: payload.clone(),
            }),
        ));

        let (state, custom_token) = build_media_test_state_with_api(
            std::sync::Arc::new(CountingPrefetchApi {
                seg: seg.clone(),
                downloads: downloads.clone(),
            }),
            Some(cache),
        )
        .await;
        let app = crate::create_router(state);

        let valid_body = serde_json::json!({
            "segment_begin": "2026-12-04T10:00:00Z",
            "segment_end": "2026-12-04T10:10:00Z",
            "start": "2026-12-04T10:02:00Z",
            "end": "2026-12-04T10:04:00Z",
            "segment_name": "/mnt/sd/prefetch.dav"
        })
        .to_string();

        // Unauthorized without token
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/cameras/1/recordings/playback/prefetch")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(valid_body.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Invalid range -> 400
        let bad_body = serde_json::json!({
            "segment_begin": "2026-12-04T10:00:00Z",
            "segment_end": "2026-12-04T10:10:00Z",
            "start": "2026-12-04T10:10:00Z",
            "end": "2026-12-04T10:12:00Z"
        })
        .to_string();
        let bad = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/cameras/1/recordings/playback/prefetch")
                    .header(header::AUTHORIZATION, format!("Bearer {custom_token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(bad_body))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

        // Missing camera -> 404
        let missing = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/cameras/999/recordings/playback/prefetch")
                    .header(header::AUTHORIZATION, format!("Bearer {custom_token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(valid_body.clone()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);

        // Two concurrent 202 prefetch requests + GET /playback share single-flight
        let (p1, p2) = tokio::join!(
            app.clone().oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/cameras/1/recordings/playback/prefetch")
                    .header(header::AUTHORIZATION, format!("Bearer {custom_token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(valid_body.clone()))
                    .unwrap(),
            ),
            app.clone().oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/cameras/1/recordings/playback/prefetch")
                    .header(header::AUTHORIZATION, format!("Bearer {custom_token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(valid_body))
                    .unwrap(),
            ),
        );
        let p1 = p1.unwrap();
        let p2 = p2.unwrap();
        assert_eq!(p1.status(), StatusCode::ACCEPTED);
        assert_eq!(p2.status(), StatusCode::ACCEPTED);
        let msg: GenericMessageResponse =
            serde_json::from_slice(&p1.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert!(msg.success);

        let playback = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/cameras/1/recordings/playback?segment_begin=2026-12-04T10:00:00Z&segment_end=2026-12-04T10:10:00Z&start=2026-12-04T10:02:00Z&end=2026-12-04T10:04:00Z&segment_name=%2Fmnt%2Fsd%2Fprefetch.dav")
                    .header(header::AUTHORIZATION, format!("Bearer {custom_token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(playback.status(), StatusCode::OK);
        assert_eq!(
            playback.into_body().collect().await.unwrap().to_bytes().as_ref(),
            payload.as_slice()
        );
        assert_eq!(downloads.load(Ordering::SeqCst), 1);
        assert_eq!(transcodes.load(Ordering::SeqCst), 1);

        let openapi = crate::ApiDoc::openapi();
        assert!(
            openapi
                .paths
                .paths
                .contains_key("/api/v1/cameras/{id}/recordings/playback/prefetch")
        );
        let _ = tokio::fs::remove_dir_all(&cache_dir).await;
    }

    #[tokio::test]
    async fn clip_endpoint_validates_auth_range_and_streams_mp4_attachment() {
        use axum::http::Request;
        use chrono::TimeZone;
        use http_body_util::BodyExt;
        use tower::ServiceExt;
        use utoipa::OpenApi;

        struct FakeClipTranscoder {
            bytes: Vec<u8>,
        }
        #[async_trait::async_trait]
        impl app_services::MediaTranscoder for FakeClipTranscoder {
            async fn transcode_to_mp4(
                &self,
                _: &std::path::Path,
                output: &std::path::Path,
                _: Option<&str>,
                _: f64,
                _: f64,
            ) -> anyhow::Result<()> {
                tokio::fs::write(output, &self.bytes).await?;
                Ok(())
            }
        }

        let payload = b"MP4_CLIP_PAYLOAD".to_vec();
        let seg1 = RecordingSegment::new(
            "/mnt/sd/clip1.dav",
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 0, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 15, 0).unwrap(),
            12.0,
        );
        let seg2 = RecordingSegment::new(
            "/mnt/sd/clip2.dav",
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 16, 0).unwrap(),
            Utc.with_ymd_and_hms(2026, 12, 4, 10, 25, 0).unwrap(),
            8.0,
        );
        let cache_dir = std::env::temp_dir().join(format!(
            "oet_http_clip_{}",
            Utc::now().timestamp_nanos_opt().unwrap_or(1)
        ));
        let cfg = app_core::domain::config::RecordingPlaybackConfig {
            cache_dir: cache_dir.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let cache = std::sync::Arc::new(app_services::PlaybackCache::with_transcoder(
            cfg,
            std::sync::Arc::new(FakeClipTranscoder {
                bytes: payload.clone(),
            }),
        ));
        let (state, token) =
            build_media_test_state_with_playback(vec![seg1, seg2], Some(cache)).await;
        let app = crate::create_router(state);

        // Unauthorized without token
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/cameras/1/recordings/clip?start=2026-12-04T10:01:00Z&end=2026-12-04T10:03:00Z")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Invalid / > 600s / cross-segment queries return 400 Bad Request
        for bad_uri in [
            "/api/v1/cameras/1/recordings/clip",
            "/api/v1/cameras/1/recordings/clip?start=bad&end=2026-12-04T10:03:00Z",
            "/api/v1/cameras/1/recordings/clip?start=2026-12-04T10:05:00Z&end=2026-12-04T10:03:00Z",
            "/api/v1/cameras/1/recordings/clip?start=2026-12-04T10:00:00Z&end=2026-12-04T10:10:01Z",
            "/api/v1/cameras/1/recordings/clip?start=2026-12-04T10:14:00Z&end=2026-12-04T10:17:00Z",
        ] {
            let bad = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(bad_uri)
                        .header(header::AUTHORIZATION, format!("Bearer {token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(bad.status(), StatusCode::BAD_REQUEST, "expected 400 for {bad_uri}");
        }

        // Missing camera or gap with no recording returns 404 Not Found
        for missing_uri in [
            "/api/v1/cameras/999/recordings/clip?start=2026-12-04T10:01:00Z&end=2026-12-04T10:02:00Z",
            "/api/v1/cameras/1/recordings/clip?start=2026-12-04T10:15:10Z&end=2026-12-04T10:15:50Z",
        ] {
            let missing = app
                .clone()
                .oneshot(
                    Request::builder()
                        .uri(missing_uri)
                        .header(header::AUTHORIZATION, format!("Bearer {token}"))
                        .body(Body::empty())
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(missing.status(), StatusCode::NOT_FOUND, "expected 404 for {missing_uri}");
        }

        // Valid single-segment range via ?token= returns 200 OK video/mp4 attachment
        let ok_resp = app
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/cameras/1/recordings/clip?start=2026-12-04T10:01:00Z&end=2026-12-04T10:03:30Z&token={token}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(ok_resp.status(), StatusCode::OK);
        assert_eq!(
            ok_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "video/mp4"
        );
        assert_eq!(
            ok_resp.headers().get(header::CONTENT_DISPOSITION).unwrap(),
            "attachment; filename=\"camera_1_20261204_100100_20261204_100330.mp4\""
        );
        let body_bytes = ok_resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(body_bytes.as_ref(), payload.as_slice());

        // Registered in OpenAPI ApiDoc
        let openapi = crate::ApiDoc::openapi();
        assert!(
            openapi
                .paths
                .paths
                .contains_key("/api/v1/cameras/{id}/recordings/clip")
        );

        let _ = tokio::fs::remove_dir_all(&cache_dir).await;
    }
}
