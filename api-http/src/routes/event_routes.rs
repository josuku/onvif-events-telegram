use crate::{
    dto::{
        EventListResponse, EventResponse, EventsQuery, GenericMessageResponse, PurgeEventsRequest,
    },
    state::AppState,
};
use app_core::domain::event::{EventStats, PurgeResult};
use app_services::EventServiceError;
use axum::{
    Json,
    body::{Body, Bytes},
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use tracing::error;

#[utoipa::path(
    get,
    path = "/api/v1/events",
    tag = "Events",
    params(
        ("page" = Option<u32>, Query, description = "1-based page number (default 1)"),
        ("limit" = Option<u32>, Query, description = "Page size, clamped 1..=100 (default 24)")
    ),
    responses(
        (status = 200, description = "Paginated persisted camera events sorted newest-first", body = EventListResponse),
        (status = 500, description = "Database query error", body = GenericMessageResponse)
    )
)]
pub async fn get_events(
    State(state): State<AppState>,
    Query(query): Query<EventsQuery>,
) -> Result<Json<EventListResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    let page = query.page.unwrap_or(1).max(1);
    let limit = query.limit.unwrap_or(24).clamp(1, 100);

    match state.event_service.list_events(page, limit).await {
        Ok(result) => {
            let total_pages = if result.total == 0 {
                0
            } else {
                result.total.div_ceil(result.limit as u64) as u32
            };
            Ok(Json(EventListResponse {
                events: result.events.into_iter().map(EventResponse::from).collect(),
                total: result.total,
                page: result.page,
                limit: result.limit,
                total_pages,
            }))
        }
        Err(err) => {
            error!("Error listing persisted events: {}", err);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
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
    path = "/api/v1/events/{id}/snapshot",
    tag = "Events",
    params(
        ("id" = i64, Path, description = "Event ID")
    ),
    responses(
        (status = 200, description = "Persisted event snapshot JPEG", content_type = "image/jpeg"),
        (status = 404, description = "Event or snapshot not found", body = GenericMessageResponse),
        (status = 500, description = "Error reading snapshot", body = GenericMessageResponse)
    )
)]
pub async fn get_event_snapshot(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Response, (StatusCode, Json<GenericMessageResponse>)> {
    match state.event_service.get_event_snapshot(id).await {
        Ok(Some(bytes)) => {
            let mut headers = HeaderMap::new();
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/jpeg"));
            headers.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, max-age=300"),
            );
            Ok((headers, Body::from(bytes)).into_response())
        }
        Ok(None) => Err((
            StatusCode::NOT_FOUND,
            Json(GenericMessageResponse {
                success: false,
                message: format!("Snapshot not found for event {id}"),
            }),
        )),
        Err(err) => {
            error!("Error reading snapshot for event {}: {}", id, err);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(GenericMessageResponse {
                    success: false,
                    message: err.to_string(),
                }),
            ))
        }
    }
}

#[utoipa::path(
    delete,
    path = "/api/v1/events/{id}",
    tag = "Events",
    params(
        ("id" = i64, Path, description = "Event ID")
    ),
    responses(
        (status = 200, description = "Persisted event and snapshot deleted", body = GenericMessageResponse),
        (status = 404, description = "Event not found", body = GenericMessageResponse),
        (status = 500, description = "Error deleting event", body = GenericMessageResponse)
    )
)]
pub async fn delete_event(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<GenericMessageResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    match state.event_service.delete_event(id).await {
        Ok(()) => Ok(Json(GenericMessageResponse {
            success: true,
            message: format!("Event {id} deleted successfully"),
        })),
        Err(EventServiceError::NotFound(_)) => Err((
            StatusCode::NOT_FOUND,
            Json(GenericMessageResponse {
                success: false,
                message: format!("Event {id} not found"),
            }),
        )),
        Err(err) => {
            error!("Error deleting event {}: {}", id, err);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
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
    path = "/api/v1/events/stats",
    tag = "Events",
    responses(
        (status = 200, description = "Event history storage statistics and active retention policy", body = EventStats),
        (status = 500, description = "Database query error", body = GenericMessageResponse)
    )
)]
pub async fn get_events_stats(
    State(state): State<AppState>,
) -> Result<Json<EventStats>, (StatusCode, Json<GenericMessageResponse>)> {
    let retention = state.config_service.get_config().await.events;
    match state.event_service.get_stats(retention).await {
        Ok(stats) => Ok(Json(stats)),
        Err(err) => {
            error!("Error reading event storage stats: {}", err);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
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
    path = "/api/v1/events/purge",
    tag = "Events",
    request_body(content = Option<PurgeEventsRequest>, description = "Optional purge options (default runs FIFO retention)"),
    responses(
        (status = 200, description = "Purge completed using active cleanup mode", body = PurgeResult),
        (status = 400, description = "Invalid purge request payload", body = GenericMessageResponse),
        (status = 500, description = "Purge failed", body = GenericMessageResponse)
    )
)]
pub async fn purge_events(
    State(state): State<AppState>,
    body: Bytes,
) -> Result<Json<PurgeResult>, (StatusCode, Json<GenericMessageResponse>)> {
    let req: PurgeEventsRequest = if body.is_empty() {
        PurgeEventsRequest::default()
    } else {
        serde_json::from_slice(&body).map_err(|err| {
            (
                StatusCode::BAD_REQUEST,
                Json(GenericMessageResponse {
                    success: false,
                    message: format!("Invalid purge request: {err}"),
                }),
            )
        })?
    };

    let policy = state.config_service.get_config().await.events;
    match state.event_service.purge_events(&policy, req.all).await {
        Ok(result) => Ok(Json(result)),
        Err(err) => {
            error!("Error purging events: {}", err);
            Err((
                StatusCode::INTERNAL_SERVER_ERROR,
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
    use crate::{ApiDoc, create_router, dto::EventListResponse, state::AppState};
    use app_core::{
        domain::{
            camera::{
                CameraConnectionData, CameraData, CameraEvent, CameraEventType, CameraStatus,
                DeviceInfo, OnvifCameraEvent, SnapshotMethod,
            },
            config::{AuthConfig, BotConfig, DetectorConfig, StreamingConfig},
            object::{BoundingBox, Object, ObjectClass},
        },
        traits::{object_detector::ObjectDetector, onvif_camera_client::OnvifCameraClient},
    };
    use app_services::{
        AuthService, CameraService, ConfigService, EventService, LoginRequest, MediaService,
        StreamManager,
    };
    use async_trait::async_trait;
    use axum::{
        body::Body,
        http::{Request, StatusCode, header},
    };
    use http_body_util::BodyExt;
    use repository::{db_store::DbStore, memory_repository::MemoryRepository};
    use std::{collections::HashMap, sync::Arc};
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

    async fn build_event_test_state(auth_enabled: bool, dir: &std::path::Path) -> AppState {
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let event_service = Arc::new(EventService::new(store.clone(), dir));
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
            store,
        ));
        let stream_manager = Arc::new(StreamManager::new(
            repo.clone(),
            StreamingConfig::default(),
        ));
        let detector: Arc<Mutex<dyn ObjectDetector>> = Arc::new(Mutex::new(DummyDetector));
        let auth_service = Arc::new(AuthService::new(AuthConfig {
            enabled: auth_enabled,
            username: "admin".to_string(),
            password: "admin".to_string(),
            jwt_secret: "test-jwt-secret".to_string(),
            token_expiration_hours: 1,
        }));

        AppState {
            auth_service,
            camera_service: Arc::new(CameraService::new(repo.clone())),
            media_service: Arc::new(MediaService::new(repo.clone(), detector)),
            config_service: Arc::new(ConfigService::new(repo)),
            stream_manager,
            event_service,
        }
    }

    #[tokio::test]
    async fn test_events_endpoints_require_jwt_and_serve_paginated_events_and_snapshot() {
        let temp_dir = std::env::temp_dir().join(format!(
            "oet_http_events_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let state = build_event_test_state(true, &temp_dir).await;
        let jpeg_bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x42, 0xFF, 0xD9];

        let camera = CameraData {
            id: 5,
            name: "Driveway [CH1]".to_string(),
            address: "192.168.1.55".to_string(),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Rtsp,
            rtsp_uri: None,
            multi_channel_detection: false,
            device_info: None,
            onvif_client: Arc::new(DummyOnvifClient),
            api_camera_client: None,
            subscriptors: vec![],
            status: CameraStatus {
                last_polling: None,
                last_error: None,
                last_error_notified: false,
                last_notification_by_chat_id: HashMap::new(),
                today_notifications: vec![],
                event_subscription_failures: 0,
            },
        };

        let stored = state
            .event_service
            .persist_camera_event(&CameraEvent {
                r#type: CameraEventType::Motion,
                timestamp: chrono::Utc::now(),
                camera,
                snapshot: jpeg_bytes.clone(),
                objects: vec![Object {
                    class: ObjectClass::Car,
                    confidence: 0.94,
                    bbox: BoundingBox {
                        x1: 10.0,
                        y1: 20.0,
                        x2: 200.0,
                        y2: 180.0,
                    },
                }],
                bypass_notification_throttle: false,
            })
            .await
            .unwrap();

        let token = state
            .auth_service
            .login(&LoginRequest {
                username: "admin".to_string(),
                password: "admin".to_string(),
            })
            .unwrap()
            .token;

        let app = create_router(state);

        // Unauthenticated requests are rejected with 401
        let unauth_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/events")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

        // Authenticated list returns newest-first paginated events
        let list_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/events?page=1&limit=10")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let body_bytes = list_resp.into_body().collect().await.unwrap().to_bytes();
        let list: EventListResponse = serde_json::from_slice(&body_bytes).unwrap();
        assert_eq!(list.total, 1);
        assert_eq!(list.events.len(), 1);
        assert_eq!(list.events[0].id, stored.id);
        assert_eq!(list.events[0].camera_name, "Driveway [CH1]");
        assert_eq!(list.events[0].event_type, "motion");
        assert!(list.events[0].has_snapshot);
        assert_eq!(list.events[0].objects.len(), 1);
        assert_eq!(list.events[0].objects[0].class, "car");

        // Snapshot endpoint accepts ?token= query param for <img> tags
        let snap_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/events/{}/snapshot?token={token}", stored.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(snap_resp.status(), StatusCode::OK);
        assert_eq!(
            snap_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "image/jpeg"
        );
        let snap_bytes = snap_resp.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(snap_bytes.as_ref(), jpeg_bytes.as_slice());

        // Missing snapshot returns 404
        let missing_resp = app
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/events/999999/snapshot?token={token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_resp.status(), StatusCode::NOT_FOUND);

        // OpenAPI spec exposes both event endpoints
        let openapi = ApiDoc::openapi();
        assert!(openapi.paths.paths.contains_key("/api/v1/events"));
        assert!(openapi.paths.paths.contains_key("/api/v1/events/{id}/snapshot"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_embedded_web_assets_include_events_tab_and_script() {
        let index = crate::WebAssets::get("index.html").expect("index.html should be embedded");
        let index_html = std::str::from_utf8(&index.data).unwrap();
        assert!(index_html.contains("data-tab=\"events\""));
        assert!(index_html.contains("id=\"tab-events\""));
        assert!(index_html.contains("id=\"event-detail-dialog\""));
        assert!(index_html.contains("closedby=\"any\""));
        assert!(index_html.contains("id=\"event-detail-objects\""));
        assert!(index_html.contains("id=\"event-detail-delete-btn\""));
        assert!(index_html.contains("id=\"event-detail-go-recording-btn\""));
        assert!(index_html.contains("id=\"recording-time-input\""));
        assert!(index_html.contains("id=\"events-storage-monitor\""));
        assert!(index_html.contains("id=\"purge-events-btn\""));
        assert!(index_html.contains("id=\"cfg-events-max-storage-mb\""));
        assert!(index_html.contains("id=\"cfg-events-max-age-days\""));
        assert!(index_html.contains("id=\"cfg-events-cleanup-mode\""));

        assert!(crate::WebAssets::get("js/event-helpers.js").is_some());
        let api_asset = crate::WebAssets::get("js/api.js").unwrap();
        let api_js = std::str::from_utf8(&api_asset.data).unwrap();
        assert!(api_js.contains("deleteEvent"));

        let events_asset = crate::WebAssets::get("js/components/events.js").unwrap();
        let events_js = std::str::from_utf8(&events_asset.data).unwrap();
        assert!(events_js.contains("event-detail-dialog"));
        assert!(events_js.contains("deleteEvent"));
        assert!(events_js.contains("getRecordingsSummary"));
        assert!(events_js.contains("getEventStats"));
        assert!(events_js.contains("purgeEvents"));
        assert!(events_js.contains("Snapshot purged or unavailable"));

        let settings_js = crate::WebAssets::get("js/components/settings.js")
            .expect("settings.js should be embedded");
        let settings_js_str = std::str::from_utf8(&settings_js.data).unwrap();
        assert!(settings_js_str.contains("updateEventsRetentionConfig"));
    }

    #[tokio::test]
    async fn test_delete_event_endpoint_requires_jwt_removes_event_and_returns_404_when_missing() {
        use axum::http::Method;

        let temp_dir = std::env::temp_dir().join(format!(
            "oet_http_delete_event_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let state = build_event_test_state(true, &temp_dir).await;
        let jpeg_bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x55, 0xFF, 0xD9];

        let camera = CameraData {
            id: 6,
            name: "Yard [CH1]".to_string(),
            address: "192.168.1.56".to_string(),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Rtsp,
            rtsp_uri: None,
            multi_channel_detection: false,
            device_info: None,
            onvif_client: Arc::new(DummyOnvifClient),
            api_camera_client: None,
            subscriptors: vec![],
            status: CameraStatus {
                last_polling: None,
                last_error: None,
                last_error_notified: false,
                last_notification_by_chat_id: HashMap::new(),
                today_notifications: vec![],
                event_subscription_failures: 0,
            },
        };

        let stored = state
            .event_service
            .persist_camera_event(&CameraEvent {
                r#type: CameraEventType::Tamper,
                timestamp: chrono::Utc::now(),
                camera,
                snapshot: jpeg_bytes,
                objects: vec![],
                bypass_notification_throttle: false,
            })
            .await
            .unwrap();
        let snap_path = temp_dir.join(stored.snapshot_path.as_ref().unwrap());
        assert!(snap_path.exists());

        let token = state
            .auth_service
            .login(&LoginRequest {
                username: "admin".to_string(),
                password: "admin".to_string(),
            })
            .unwrap()
            .token;

        let app = create_router(state);

        // Unauthenticated DELETE is rejected
        let unauth_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri(format!("/api/v1/events/{}", stored.id))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth_resp.status(), StatusCode::UNAUTHORIZED);

        // Authenticated DELETE removes DB row and snapshot file
        let del_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri(format!("/api/v1/events/{}", stored.id))
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(del_resp.status(), StatusCode::OK);
        assert!(!snap_path.exists());

        // Subsequent GET /events returns 0 items and snapshot returns 404
        let list_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/events?page=1&limit=10")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(list_resp.status(), StatusCode::OK);
        let list_bytes = list_resp.into_body().collect().await.unwrap().to_bytes();
        let list: EventListResponse = serde_json::from_slice(&list_bytes).unwrap();
        assert_eq!(list.total, 0);

        // Deleting again returns 404
        let missing_resp = app
            .oneshot(
                Request::builder()
                    .method(Method::DELETE)
                    .uri(format!("/api/v1/events/{}", stored.id))
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_resp.status(), StatusCode::NOT_FOUND);

        // OpenAPI spec documents DELETE /api/v1/events/{id}
        let openapi = ApiDoc::openapi();
        let path_item = openapi
            .paths
            .paths
            .get("/api/v1/events/{id}")
            .expect("/api/v1/events/{id} should be documented in OpenAPI");
        assert!(path_item.delete.is_some());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn test_events_stats_and_purge_endpoints_and_openapi() {
        use app_core::domain::{
            config::CleanupMode,
            event::{EventStats, PurgeResult},
        };
        use chrono::Duration;

        let temp_dir = std::env::temp_dir().join(format!(
            "oet_http_events_stats_purge_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let state = build_event_test_state(true, &temp_dir).await;

        state
            .config_service
            .set_events_retention(Some(1024), Some(30), Some(CleanupMode::DeleteSnapshotOnly))
            .await
            .unwrap();

        let camera = CameraData {
            id: 5,
            name: "Driveway [CH1]".to_string(),
            address: "192.168.1.55".to_string(),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Rtsp,
            rtsp_uri: None,
            multi_channel_detection: false,
            device_info: None,
            onvif_client: Arc::new(DummyOnvifClient),
            api_camera_client: None,
            subscriptors: vec![],
            status: CameraStatus {
                last_polling: None,
                last_error: None,
                last_error_notified: false,
                last_notification_by_chat_id: HashMap::new(),
                today_notifications: vec![],
                event_subscription_failures: 0,
            },
        };
        let jpeg_bytes = vec![0xFF, 0xD8, 0xFF, 0xE0, 0x42, 0xFF, 0xD9];
        state
            .event_service
            .persist_camera_event(&CameraEvent {
                r#type: CameraEventType::Motion,
                timestamp: chrono::Utc::now() - Duration::days(45),
                camera: camera.clone(),
                snapshot: jpeg_bytes.clone(),
                objects: vec![],
                bypass_notification_throttle: false,
            })
            .await
            .unwrap();
        state
            .event_service
            .persist_camera_event(&CameraEvent {
                r#type: CameraEventType::Tamper,
                timestamp: chrono::Utc::now(),
                camera,
                snapshot: jpeg_bytes.clone(),
                objects: vec![],
                bypass_notification_throttle: false,
            })
            .await
            .unwrap();

        let token = state
            .auth_service
            .login(&LoginRequest {
                username: "admin".to_string(),
                password: "admin".to_string(),
            })
            .unwrap()
            .token;

        let app = create_router(state);

        // Unauthenticated stats rejected with 401
        let unauth = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/events/stats")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

        // Stats endpoint returns counts, bytes, and active retention policy
        let stats_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/events/stats")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(stats_resp.status(), StatusCode::OK);
        let stats: EventStats =
            serde_json::from_slice(&stats_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(stats.total_events, 2);
        assert_eq!(stats.snapshots_count, 2);
        assert_eq!(stats.total_snapshot_bytes, (jpeg_bytes.len() * 2) as u64);
        assert_eq!(stats.retention.cleanup_mode, CleanupMode::DeleteSnapshotOnly);

        // Manual purge with empty body enforces FIFO retention (DeleteSnapshotOnly clears 45d snapshot)
        let purge_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/events/purge")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(purge_resp.status(), StatusCode::OK);
        let purge: PurgeResult =
            serde_json::from_slice(&purge_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(purge.deleted_events, 0);
        assert_eq!(purge.deleted_snapshots, 1);

        // Listing events reflects has_snapshot = false for the purged event while keeping the row
        let list_resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/events?page=1&limit=10")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let list: EventListResponse =
            serde_json::from_slice(&list_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(list.total, 2);
        assert!(list.events[0].has_snapshot);
        assert!(!list.events[1].has_snapshot);

        let openapi = ApiDoc::openapi();
        assert!(openapi.paths.paths.contains_key("/api/v1/events/stats"));
        assert!(openapi.paths.paths.contains_key("/api/v1/events/purge"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
