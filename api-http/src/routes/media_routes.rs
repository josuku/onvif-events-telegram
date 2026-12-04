use crate::{
    dto::{
        DetectedObjectResponse, DetectionResponse, GenericMessageResponse, RecordingListQuery,
        RecordingSummaryQuery, RecordingTimelineQuery,
    },
    state::AppState,
};
use app_core::domain::camera::{Recording, RecordingSegment, RecordingSummary};
use app_services::MediaServiceError;
use axum::{
    Json,
    body::Body,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use base64::Engine as _;
use super::parse_flexible_datetime;
use chrono::{DateTime, Utc};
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
) -> Result<Json<Vec<RecordingSegment>>, (StatusCode, Json<GenericMessageResponse>)> {
    let bad_request = |message: String| {
        (
            StatusCode::BAD_REQUEST,
            Json(GenericMessageResponse {
                success: false,
                message,
            }),
        )
    };

    let from = parse_required_rfc3339(query.from.as_deref(), "from").map_err(bad_request)?;
    let to = parse_required_rfc3339(query.to.as_deref(), "to").map_err(bad_request)?;

    match state
        .media_service
        .get_recording_timeline(id, from, to)
        .await
    {
        Ok(segments) => Ok(Json(segments)),
        Err(MediaServiceError::InvalidRange(msg)) => Err(bad_request(msg)),
        Err(MediaServiceError::Internal(err)) => {
            error!(
                "Error getting recording timeline for camera {}: {}",
                id, err
            );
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
        async fn set_optical_zoom(&self, _: u8) -> anyhow::Result<()> {
            Ok(())
        }
        async fn reboot(&self) -> anyhow::Result<()> {
            Ok(())
        }
    }

    async fn build_media_test_state(
        segments: Vec<RecordingSegment>,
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
            },
            store.clone(),
        ));
        let mock_api: Arc<dyn app_core::traits::api_camera_client::ApiCameraClient> =
            Arc::new(MockApiClient { segments });
        repo.add_camera(CameraData {
            id: 0,
            name: "FrontCam".to_string(),
            address: "192.168.1.50".to_string(),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Rtsp,
            rtsp_uri: None,
            multi_channel_detection: false,
            device_info: None,
            onvif_client: Arc::new(DummyOnvifClient),
            api_camera_client: Some(mock_api),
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

        let state = AppState {
            auth_service,
            camera_service: Arc::new(CameraService::new(repo.clone())),
            media_service: Arc::new(MediaService::new(
                repo.clone(),
                Arc::new(Mutex::new(DummyDetector)),
            )),
            config_service: Arc::new(ConfigService::new(repo.clone())),
            stream_manager: Arc::new(StreamManager::new(repo, StreamingConfig::default())),
            event_service: Arc::new(EventService::new(store, std::env::temp_dir())),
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

        // Valid range returns 200 OK with sorted RecordingSegment list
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
        assert!(timeline_src.contains("No recording"));
    }
}
