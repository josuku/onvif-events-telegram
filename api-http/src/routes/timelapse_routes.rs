use crate::{
    dto::{
        DailyTimelapseResponse, GenerateTimelapseRequest, GenerateTimelapseResponse,
        GenericMessageResponse, TimelapseTodayResponse, TimelapseVideoQuery,
    },
    routes::media_routes::serve_mp4_with_range_opts,
    state::AppState,
};
use axum::{
    Json,
    body::Bytes,
    extract::{Path, Query, State},
    http::{HeaderMap, StatusCode, header},
    response::Response,
};
use chrono::{Local, NaiveDate};
use tracing::error;

pub(crate) fn parse_strict_timelapse_date(raw: &str) -> Result<NaiveDate, String> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() != 10
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || !bytes[..4].iter().all(|b| b.is_ascii_digit())
        || !bytes[5..7].iter().all(|b| b.is_ascii_digit())
        || !bytes[8..10].iter().all(|b| b.is_ascii_digit())
    {
        return Err(format!("invalid date '{raw}' (expected YYYY-MM-DD)"));
    }
    NaiveDate::parse_from_str(trimmed, "%Y-%m-%d")
        .map_err(|_| format!("invalid date '{raw}' (expected YYYY-MM-DD)"))
}

fn bad_request(message: String) -> (StatusCode, Json<GenericMessageResponse>) {
    (
        StatusCode::BAD_REQUEST,
        Json(GenericMessageResponse {
            success: false,
            message,
        }),
    )
}

fn internal_error(message: String) -> (StatusCode, Json<GenericMessageResponse>) {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(GenericMessageResponse {
            success: false,
            message,
        }),
    )
}

#[utoipa::path(
    get,
    path = "/api/v1/timelapses",
    tag = "Timelapses",
    responses(
        (status = 200, description = "Stored daily timelapses ordered newest first", body = Vec<DailyTimelapseResponse>),
        (status = 500, description = "Database query error", body = GenericMessageResponse)
    )
)]
pub async fn list_timelapses(
    State(state): State<AppState>,
) -> Result<Json<Vec<DailyTimelapseResponse>>, (StatusCode, Json<GenericMessageResponse>)> {
    match state.timelapse_service.list_timelapses() {
        Ok(records) => Ok(Json(
            records
                .into_iter()
                .map(DailyTimelapseResponse::from)
                .collect(),
        )),
        Err(err) => {
            error!("Error listing daily timelapses: {}", err);
            Err(internal_error(err.to_string()))
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/timelapses/today",
    tag = "Timelapses",
    responses(
        (status = 200, description = "Today's live timelapse capture progress", body = TimelapseTodayResponse),
        (status = 500, description = "Status lookup error", body = GenericMessageResponse)
    )
)]
pub async fn get_today_timelapse_status(
    State(state): State<AppState>,
) -> Result<Json<TimelapseTodayResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    match state.timelapse_service.get_today_status().await {
        Ok(status) => Ok(Json(TimelapseTodayResponse::from(status))),
        Err(err) => {
            error!("Error retrieving today's timelapse status: {}", err);
            Err(internal_error(err.to_string()))
        }
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/timelapses/generate",
    tag = "Timelapses",
    request_body(content = Option<GenerateTimelapseRequest>, description = "Optional local date YYYY-MM-DD (defaults to today)"),
    responses(
        (status = 200, description = "Generation result and metadata when frames exist", body = GenerateTimelapseResponse),
        (status = 400, description = "Invalid date or JSON payload", body = GenericMessageResponse),
        (status = 500, description = "Timelapse encoding error", body = GenericMessageResponse)
    )
)]
pub async fn generate_timelapse(
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Json<GenerateTimelapseResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    let req: GenerateTimelapseRequest = if body.is_empty() {
        GenerateTimelapseRequest::default()
    } else {
        serde_json::from_slice(&body)
            .map_err(|err| bad_request(format!("Invalid timelapse generate request: {err}")))?
    };

    let target_date = match req.date.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => parse_strict_timelapse_date(raw).map_err(bad_request)?,
        None => Local::now().date_naive(),
    };
    let date_str = target_date.format("%Y-%m-%d").to_string();

    match state.timelapse_service.generate_timelapse(target_date).await {
        Ok(Some(record)) => Ok(Json(GenerateTimelapseResponse {
            generated: true,
            date: date_str.clone(),
            message: format!(
                "Generated daily timelapse for {date_str} ({} cameras, {} frames)",
                record.camera_count, record.frame_count
            ),
            timelapse: Some(DailyTimelapseResponse::from(record)),
        })),
        Ok(None) => Ok(Json(GenerateTimelapseResponse {
            generated: false,
            date: date_str.clone(),
            message: format!("No timelapse frames captured for {date_str}."),
            timelapse: None,
        })),
        Err(err) => {
            error!("Error generating timelapse for {}: {}", date_str, err);
            Err(internal_error(err.to_string()))
        }
    }
}

#[utoipa::path(
    get,
    path = "/api/v1/timelapses/{date}/video",
    tag = "Timelapses",
    params(
        ("date" = String, Path, description = "Local date in YYYY-MM-DD format"),
        ("download" = Option<bool>, Query, description = "Set true to include attachment Content-Disposition")
    ),
    responses(
        (status = 200, description = "Daily timelapse MP4 stream or download", content_type = "video/mp4"),
        (status = 206, description = "Partial MP4 byte range", content_type = "video/mp4"),
        (status = 400, description = "Invalid date format", body = GenericMessageResponse),
        (status = 404, description = "Timelapse video not found", body = GenericMessageResponse),
        (status = 416, description = "Range Not Satisfiable")
    )
)]
pub async fn stream_timelapse_video(
    State(state): State<AppState>,
    Path(date): Path<String>,
    Query(query): Query<TimelapseVideoQuery>,
    req_headers: HeaderMap,
) -> Result<Response, (StatusCode, Json<GenericMessageResponse>)> {
    let parsed_date = parse_strict_timelapse_date(&date).map_err(bad_request)?;
    let date_str = parsed_date.format("%Y-%m-%d").to_string();

    let video_path = state
        .timelapse_service
        .get_timelapse_video_path(&date_str)
        .await
        .map_err(|err| {
            error!("Error looking up timelapse video for {}: {}", date_str, err);
            internal_error(err.to_string())
        })?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(GenericMessageResponse {
                    success: false,
                    message: format!("Timelapse video for {date_str} not found"),
                }),
            )
        })?;

    let range_header = req_headers
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok());
    let disposition = if query.download.unwrap_or(false) {
        Some(format!("attachment; filename=\"timelapse-{date_str}.mp4\""))
    } else {
        None
    };

    serve_mp4_with_range_opts(
        &video_path,
        range_header,
        disposition.as_deref(),
        "private, no-cache",
    )
    .await
    .map_err(|err| {
        error!(
            "Error serving timelapse video {:?} for {}: {}",
            video_path, date_str, err
        );
        internal_error(format!("Failed to stream timelapse video: {err}"))
    })
}

#[utoipa::path(
    delete,
    path = "/api/v1/timelapses/{date}",
    tag = "Timelapses",
    params(
        ("date" = String, Path, description = "Local date in YYYY-MM-DD format")
    ),
    responses(
        (status = 200, description = "Timelapse video deleted and metadata cleared", body = GenericMessageResponse),
        (status = 400, description = "Invalid date format", body = GenericMessageResponse),
        (status = 404, description = "Timelapse video not found", body = GenericMessageResponse),
        (status = 500, description = "Delete failed", body = GenericMessageResponse)
    )
)]
pub async fn delete_timelapse(
    State(state): State<AppState>,
    Path(date): Path<String>,
) -> Result<Json<GenericMessageResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    let parsed_date = parse_strict_timelapse_date(&date).map_err(bad_request)?;
    let date_str = parsed_date.format("%Y-%m-%d").to_string();

    match state.timelapse_service.delete_timelapse_video(&date_str).await {
        Ok(true) => Ok(Json(GenericMessageResponse {
            success: true,
            message: format!("Timelapse for {date_str} deleted successfully"),
        })),
        Ok(false) => Err((
            StatusCode::NOT_FOUND,
            Json(GenericMessageResponse {
                success: false,
                message: format!("Timelapse video for {date_str} not found"),
            }),
        )),
        Err(err) => {
            error!("Error deleting timelapse for {}: {}", date_str, err);
            Err(internal_error(err.to_string()))
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        ApiDoc, create_router,
        dto::{DailyTimelapseResponse, GenerateTimelapseResponse, TimelapseTodayResponse},
        state::AppState,
    };
    use app_core::{
        domain::{
            camera::{
                CameraConnectionData, CameraData, CameraStatus, DeviceInfo, OnvifCameraEvent,
                SnapshotMethod,
            },
            config::{AuthConfig, BotConfig, DetectorConfig, StreamingConfig, TimelapseConfig},
            object::{Object, ObjectClass},
        },
        traits::{object_detector::ObjectDetector, onvif_camera_client::OnvifCameraClient},
    };
    use app_services::{
        AuthService, CameraService, ConfigService, EventService, LoginRequest, MediaService,
        StreamManager, TimelapseCameraInput, TimelapseEncodeResult, TimelapseEncoder,
        TimelapseService,
    };
    use async_trait::async_trait;
    use axum::{
        body::Body,
        http::{Request, StatusCode, header},
    };
    use chrono::{Local, NaiveDate, TimeZone, Utc};
    use http_body_util::BodyExt;
    use repository::{db_store::DbStore, memory_repository::MemoryRepository};
    use std::{
        collections::HashMap,
        path::{Path, PathBuf},
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
    };
    use tokio::sync::Mutex;
    use tower::ServiceExt;
    use utoipa::OpenApi;

    struct DummyDetector;
    impl ObjectDetector for DummyDetector {
        fn detect(&mut self, _: &[u8], _: f32, _: &[ObjectClass]) -> anyhow::Result<Vec<Object>> {
            Ok(vec![])
        }
    }

    struct DummyOnvifClient;

    #[async_trait]
    impl OnvifCameraClient for DummyOnvifClient {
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
        async fn get_event_message(&self) -> anyhow::Result<Option<OnvifCameraEvent>> {
            Ok(None)
        }
        fn connected(&self) -> bool {
            true
        }
        fn get_connection_data(&self) -> CameraConnectionData {
            CameraConnectionData {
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
        async fn get_device_info(&self) -> anyhow::Result<DeviceInfo> {
            anyhow::bail!("unused")
        }
    }

    struct MockTimelapseEncoder {
        payload: Vec<u8>,
    }

    impl MockTimelapseEncoder {
        fn new(payload: Vec<u8>) -> Self {
            Self { payload }
        }
    }

    #[async_trait]
    impl TimelapseEncoder for MockTimelapseEncoder {
        async fn encode_timelapse(
            &self,
            cameras: &[TimelapseCameraInput],
            output_path: &Path,
            _target_duration_per_camera_seconds: u64,
        ) -> anyhow::Result<TimelapseEncodeResult> {
            if let Some(parent) = output_path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(output_path, &self.payload).await?;
            let frame_count: u32 = cameras.iter().map(|c| c.frames.len() as u32).sum();
            let camera_count = cameras.len() as u32;
            Ok(TimelapseEncodeResult {
                video_path: output_path.to_path_buf(),
                camera_count,
                frame_count,
                duration_secs: (camera_count as f64) * 10.0,
                file_size_bytes: self.payload.len() as u64,
            })
        }
    }

    static TEST_DIR_SEQ: AtomicUsize = AtomicUsize::new(0);

    fn unique_test_dir(prefix: &str) -> PathBuf {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "{prefix}_{}_{}_{}",
            std::process::id(),
            seq,
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    fn make_camera(id: i64, name: &str, timelapse_enabled: bool) -> CameraData {
        CameraData {
            id,
            name: name.to_string(),
            address: format!("192.168.1.{id}"),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Rtsp,
            rtsp_uri: Some("rtsp://127.0.0.1/stream1".to_string()),
            multi_channel_detection: false,
            timelapse_enabled,
            device_info: None,
            onvif_client: Arc::new(DummyOnvifClient),
            api_camera_client: None,
            subscriptors: vec![],
            status: CameraStatus {
                last_polling: None,
                last_error: None,
                last_error_notified: false,
                last_notification_by_chat_id: HashMap::new(),
                event_subscription_failures: 0,
                api_snapshot_failures: 0,
            },
        }
    }

    async fn build_timelapse_test_state(
        dir: &Path,
        payload: Vec<u8>,
    ) -> (AppState, Arc<DbStore>, Arc<MemoryRepository>, String) {
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let event_service = Arc::new(EventService::new(store.clone(), dir.join("events")));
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
                timelapse: TimelapseConfig {
                    enable: true,
                    interval_minutes: 30,
                    ..Default::default()
                },
            },
            store.clone(),
        ));
        let stream_manager = Arc::new(StreamManager::new(
            repo.clone(),
            StreamingConfig::default(),
        ));
        let detector: Arc<Mutex<dyn ObjectDetector>> = Arc::new(Mutex::new(DummyDetector));
        let media_service = Arc::new(MediaService::new(repo.clone(), detector));
        let timelapse_service = Arc::new(TimelapseService::with_encoder(
            repo.clone(),
            media_service.clone(),
            dir.join("timelapse"),
            Arc::new(MockTimelapseEncoder::new(payload)),
        ));
        let auth_service = Arc::new(AuthService::new(AuthConfig {
            enabled: true,
            username: "admin".to_string(),
            password: "admin".to_string(),
            jwt_secret: "test-jwt-secret".to_string(),
            token_expiration_hours: 1,
        }));
        let token = auth_service
            .login(&LoginRequest {
                username: "admin".to_string(),
                password: "admin".to_string(),
            })
            .unwrap()
            .token;
        let state = AppState {
            auth_service,
            camera_service: Arc::new(CameraService::new(repo.clone())),
            media_service,
            config_service: Arc::new(ConfigService::new(repo.clone())),
            stream_manager,
            event_service,
            timelapse_service,
        };
        (state, store, repo, token)
    }

    #[tokio::test]
    async fn test_list_and_today_timelapses_require_jwt_and_return_expected_payloads() {
        let dir = unique_test_dir("oet_http_tl_list_today");
        let (state, store, repo, token) = build_timelapse_test_state(&dir, b"mp4bytes".to_vec()).await;
        repo.add_camera(make_camera(1, "Porch", true)).await.unwrap();
        repo.add_camera(make_camera(2, "Garage", false)).await.unwrap();

        let today_str = Local::now().format("%Y-%m-%d").to_string();
        let cam1_snap_dir = dir.join("timelapse/snapshots").join(&today_str).join("1");
        std::fs::create_dir_all(&cam1_snap_dir).unwrap();
        std::fs::write(cam1_snap_dir.join("080000.jpg"), b"jpg1").unwrap();
        std::fs::write(cam1_snap_dir.join("083000.jpg"), b"jpg2").unwrap();

        let sent_at = Utc.with_ymd_and_hms(2026, 12, 6, 0, 0, 5).unwrap();
        store.mark_daily_report_sent("2026-12-05", sent_at).unwrap();
        store
            .upsert_daily_timelapse_metadata(
                "2026-12-05",
                "/tmp/2026-12-05.mp4",
                2,
                48,
                20.0,
                1_200_000,
            )
            .unwrap();
        store
            .upsert_daily_timelapse_metadata(
                "2026-12-06",
                "/tmp/2026-12-06.mp4",
                1,
                24,
                10.0,
                600_000,
            )
            .unwrap();

        let app = create_router(state);

        // Unauthorized without token
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/timelapses")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // List newest first
        let list_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/timelapses")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let items: Vec<DailyTimelapseResponse> = serde_json::from_slice(
            &list_resp.into_body().collect().await.unwrap().to_bytes(),
        )
        .unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].date, "2026-12-06");
        assert_eq!(items[0].report_sent_at, None);
        assert_eq!(items[1].date, "2026-12-05");
        assert_eq!(items[1].camera_count, 2);
        assert_eq!(items[1].frame_count, 48);
        assert_eq!(items[1].file_size_bytes, 1_200_000);
        assert_eq!(items[1].report_sent_at, Some(sent_at));

        // Today live capture progress
        let today_resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/timelapses/today")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(today_resp.status(), StatusCode::OK);
        let today: TimelapseTodayResponse = serde_json::from_slice(
            &today_resp.into_body().collect().await.unwrap().to_bytes(),
        )
        .unwrap();
        assert_eq!(today.date, today_str);
        assert!(today.enabled);
        assert_eq!(today.interval_minutes, 30);
        assert!(today.next_capture_at.is_some());
        assert_eq!(today.total_frames, 2);
        assert_eq!(today.cameras.len(), 2);
        assert_eq!(today.cameras[0].camera_id, 1);
        assert_eq!(today.cameras[0].frame_count, 2);
        assert_eq!(today.cameras[1].camera_id, 2);
        assert_eq!(today.cameras[1].frame_count, 0);

        let openapi = ApiDoc::openapi();
        assert!(openapi.paths.paths.contains_key("/api/v1/timelapses"));
        assert!(openapi.paths.paths.contains_key("/api/v1/timelapses/today"));
        assert!(openapi.paths.paths.contains_key("/api/v1/timelapses/generate"));
        assert!(openapi.paths.paths.contains_key("/api/v1/timelapses/{date}/video"));
        assert!(openapi.paths.paths.contains_key("/api/v1/timelapses/{date}"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_generate_timelapse_handles_empty_frames_today_default_and_invalid_dates() {
        let dir = unique_test_dir("oet_http_tl_generate");
        let (state, _store, repo, token) =
            build_timelapse_test_state(&dir, b"generated-mp4-bytes".to_vec()).await;
        repo.add_camera(make_camera(1, "Porch", true)).await.unwrap();

        let app = create_router(state);
        let today_str = Local::now().format("%Y-%m-%d").to_string();

        // Invalid date format -> 400 Bad Request
        let bad_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/timelapses/generate")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"date":"2026-1-5"}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

        // Empty body defaults to today and returns generated=false when 0 frames exist
        let empty_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/timelapses/generate")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(empty_resp.status(), StatusCode::OK);
        let empty_payload: GenerateTimelapseResponse = serde_json::from_slice(
            &empty_resp.into_body().collect().await.unwrap().to_bytes(),
        )
        .unwrap();
        assert!(!empty_payload.generated);
        assert_eq!(empty_payload.date, today_str);
        assert!(empty_payload.timelapse.is_none());

        // Add snapshot for today and regenerate
        let snap_dir = dir.join("timelapse/snapshots").join(&today_str).join("1");
        std::fs::create_dir_all(&snap_dir).unwrap();
        std::fs::write(snap_dir.join("120000.jpg"), b"jpg").unwrap();

        let gen_resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/timelapses/generate")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(gen_resp.status(), StatusCode::OK);
        let gen_payload: GenerateTimelapseResponse = serde_json::from_slice(
            &gen_resp.into_body().collect().await.unwrap().to_bytes(),
        )
        .unwrap();
        assert!(gen_payload.generated);
        assert_eq!(gen_payload.date, today_str);
        let tl = gen_payload.timelapse.expect("expected generated metadata");
        assert_eq!(tl.date, today_str);
        assert_eq!(tl.camera_count, 1);
        assert_eq!(tl.frame_count, 1);
        assert_eq!(tl.file_size_bytes, 19);
        assert!(snap_dir.join("120000.jpg").exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_stream_timelapse_video_supports_range_download_query_token_and_400_404() {
        let dir = unique_test_dir("oet_http_tl_video");
        let payload = b"0123456789ABCDEF".to_vec();
        let (state, _store, repo, token) = build_timelapse_test_state(&dir, payload.clone()).await;
        repo.add_camera(make_camera(1, "Porch", true)).await.unwrap();

        let date_str = "2026-12-06";
        let snap_dir = dir.join("timelapse/snapshots").join(date_str).join("1");
        std::fs::create_dir_all(&snap_dir).unwrap();
        std::fs::write(snap_dir.join("090000.jpg"), b"jpg").unwrap();

        state
            .timelapse_service
            .generate_timelapse(NaiveDate::from_ymd_opt(2026, 12, 6).unwrap())
            .await
            .unwrap()
            .unwrap();

        let app = create_router(state);

        // Invalid date -> 400 Bad Request
        let bad_date = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/timelapses/not-a-date/video")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_date.status(), StatusCode::BAD_REQUEST);

        // Missing date -> 404 Not Found
        let missing = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/timelapses/2026-12-01/video")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing.status(), StatusCode::NOT_FOUND);

        // Full 200 OK using ?token= query parameter (for <video> element)
        let full = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/timelapses/{date_str}/video?token={token}"))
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
        assert!(full.headers().get(header::CONTENT_DISPOSITION).is_none());
        let full_bytes = full.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(full_bytes.as_ref(), payload.as_slice());

        // 206 Partial Content byte range
        let partial = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/timelapses/{date_str}/video?token={token}"))
                    .header(header::RANGE, "bytes=4-9")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(partial.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            partial.headers().get(header::CONTENT_RANGE).unwrap(),
            "bytes 4-9/16"
        );
        assert_eq!(
            partial.headers().get(header::CONTENT_LENGTH).unwrap(),
            "6"
        );
        let slice_bytes = partial.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(slice_bytes.as_ref(), b"456789");

        // 416 Range Not Satisfiable
        let unsatisfiable = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/timelapses/{date_str}/video"))
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::RANGE, "bytes=999-1000")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unsatisfiable.status(), StatusCode::RANGE_NOT_SATISFIABLE);

        // ?download=true adds Content-Disposition attachment
        let download = app
            .oneshot(
                Request::builder()
                    .uri(format!(
                        "/api/v1/timelapses/{date_str}/video?download=true&token={token}"
                    ))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(download.status(), StatusCode::OK);
        assert_eq!(
            download.headers().get(header::CONTENT_DISPOSITION).unwrap(),
            "attachment; filename=\"timelapse-2026-12-06.mp4\""
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn test_delete_timelapse_removes_video_clears_metadata_and_validates_date() {
        let dir = unique_test_dir("oet_http_tl_delete");
        let (state, store, repo, token) =
            build_timelapse_test_state(&dir, b"delete-me-mp4".to_vec()).await;
        repo.add_camera(make_camera(1, "Porch", true)).await.unwrap();

        let date_str = "2026-12-06";
        let snap_dir = dir.join("timelapse/snapshots").join(date_str).join("1");
        std::fs::create_dir_all(&snap_dir).unwrap();
        std::fs::write(snap_dir.join("090000.jpg"), b"jpg").unwrap();

        let sent_at = Utc.with_ymd_and_hms(2026, 12, 7, 0, 0, 5).unwrap();
        store.mark_daily_report_sent(date_str, sent_at).unwrap();
        state
            .timelapse_service
            .generate_timelapse(NaiveDate::from_ymd_opt(2026, 12, 6).unwrap())
            .await
            .unwrap()
            .unwrap();
        let mp4_path = state.timelapse_service.video_path_for_date(date_str);
        assert!(mp4_path.exists());

        let app = create_router(state);

        // Invalid date -> 400 Bad Request
        let bad = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri("/api/v1/timelapses/bad-date")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad.status(), StatusCode::BAD_REQUEST);

        // Delete existing timelapse -> 200 OK
        let del = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/v1/timelapses/{date_str}"))
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del.status(), StatusCode::OK);
        assert!(!mp4_path.exists());
        assert!(store.is_daily_report_sent(date_str).unwrap());
        assert!(store.list_daily_timelapses().unwrap().is_empty());

        // Deleting again or streaming deleted video -> 404 Not Found
        let del_again = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("DELETE")
                    .uri(format!("/api/v1/timelapses/{date_str}"))
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_again.status(), StatusCode::NOT_FOUND);

        let get_after = app
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/timelapses/{date_str}/video"))
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_after.status(), StatusCode::NOT_FOUND);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_embedded_web_assets_include_timelapses_tab_modal_and_scripts() {
        let index_bytes = crate::WebAssets::get("index.html")
            .expect("embedded index.html")
            .data;
        let index_html = std::str::from_utf8(&index_bytes).unwrap();
        assert!(index_html.contains("data-tab=\"timelapses\""));
        assert!(index_html.contains("id=\"tab-timelapses\""));
        assert!(index_html.contains("id=\"generate-today-timelapse-btn\""));
        assert!(index_html.contains("id=\"timelapse-video-dialog\""));
        assert!(index_html.contains("id=\"timelapse-modal-video\""));

        assert!(crate::WebAssets::get("js/timelapse-helpers.js").is_some());
        assert!(crate::WebAssets::get("js/components/timelapses.js").is_some());
    }
}
