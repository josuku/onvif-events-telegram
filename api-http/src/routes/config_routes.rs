use crate::{
    dto::{
        GenericMessageResponse, UpdateDetectorConfigRequest, UpdateEventsRetentionConfigRequest,
        UpdateManualDetectionConfigRequest, UpdatePollingConfigRequest,
        UpdateTimelapseConfigRequest,
    },
    state::AppState,
};
use app_core::domain::{config::BotConfig, object::ObjectClass};
use axum::{Json, extract::State, http::StatusCode};

#[utoipa::path(
    get,
    path = "/api/v1/config",
    tag = "Config",
    responses(
        (status = 200, description = "Current configuration", body = BotConfig)
    )
)]
pub async fn get_config(State(state): State<AppState>) -> Json<BotConfig> {
    Json(state.config_service.get_config().await)
}

#[utoipa::path(
    post,
    path = "/api/v1/config/reset",
    tag = "Config",
    responses(
        (status = 200, description = "Config reset to default", body = BotConfig)
    )
)]
pub async fn reset_config(State(state): State<AppState>) -> Json<BotConfig> {
    Json(state.config_service.reset_config().await)
}

#[utoipa::path(
    get,
    path = "/api/v1/config/detector-types",
    tag = "Config",
    responses(
        (status = 200, description = "Available object classes for detection", body = Vec<ObjectClass>)
    )
)]
pub async fn get_available_detector_types(State(state): State<AppState>) -> Json<Vec<ObjectClass>> {
    Json(state.config_service.get_available_detector_types().await)
}

#[utoipa::path(
    patch,
    path = "/api/v1/config/detector",
    tag = "Config",
    request_body = UpdateDetectorConfigRequest,
    responses(
        (status = 200, description = "Detector config updated", body = GenericMessageResponse),
        (status = 400, description = "Update failed", body = GenericMessageResponse)
    )
)]
pub async fn update_detector_config(
    State(state): State<AppState>,
    Json(req): Json<UpdateDetectorConfigRequest>,
) -> Result<Json<GenericMessageResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    if let Some(enable) = req.enable {
        state
            .config_service
            .set_detector_enable(enable)
            .await
            .map_err(|e| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(GenericMessageResponse {
                        success: false,
                        message: e.to_string(),
                    }),
                )
            })?;
    }
    if let Some(min_conf) = req.min_confidence {
        state
            .config_service
            .set_detector_min_confidence(min_conf)
            .await
            .map_err(|e| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(GenericMessageResponse {
                        success: false,
                        message: e.to_string(),
                    }),
                )
            })?;
    }
    if let Some(types) = req.types {
        state
            .config_service
            .set_detector_types(types)
            .await
            .map_err(|e| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(GenericMessageResponse {
                        success: false,
                        message: e.to_string(),
                    }),
                )
            })?;
    }

    Ok(Json(GenericMessageResponse {
        success: true,
        message: "Detector configuration updated successfully".to_string(),
    }))
}

#[utoipa::path(
    patch,
    path = "/api/v1/config/polling",
    tag = "Config",
    request_body = UpdatePollingConfigRequest,
    responses(
        (status = 200, description = "Polling config updated", body = GenericMessageResponse),
        (status = 400, description = "Update failed", body = GenericMessageResponse)
    )
)]
pub async fn update_polling_config(
    State(state): State<AppState>,
    Json(req): Json<UpdatePollingConfigRequest>,
) -> Result<Json<GenericMessageResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    if let Some(secs) = req.polling_seconds {
        state
            .config_service
            .set_polling_seconds(secs)
            .await
            .map_err(|e| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(GenericMessageResponse {
                        success: false,
                        message: e.to_string(),
                    }),
                )
            })?;
    }
    if let Some(secs) = req.between_seconds {
        state
            .config_service
            .set_between_seconds(secs)
            .await
            .map_err(|e| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(GenericMessageResponse {
                        success: false,
                        message: e.to_string(),
                    }),
                )
            })?;
    }
    if let Some(send_errs) = req.send_errors {
        state
            .config_service
            .set_send_errors(send_errs)
            .await
            .map_err(|e| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(GenericMessageResponse {
                        success: false,
                        message: e.to_string(),
                    }),
                )
            })?;
    }
    if let Some(auto_renew) = req.auto_renewal {
        state
            .config_service
            .set_auto_renewal(auto_renew)
            .await
            .map_err(|e| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(GenericMessageResponse {
                        success: false,
                        message: e.to_string(),
                    }),
                )
            })?;
    }
    if let Some(clip_secs) = req.recording_clip {
        state
            .config_service
            .set_recording_clip(clip_secs)
            .await
            .map_err(|e| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(GenericMessageResponse {
                        success: false,
                        message: e.to_string(),
                    }),
                )
            })?;
    }

    Ok(Json(GenericMessageResponse {
        success: true,
        message: "Polling configuration updated successfully".to_string(),
    }))
}

#[utoipa::path(
    patch,
    path = "/api/v1/config/manual-detection",
    tag = "Config",
    request_body = UpdateManualDetectionConfigRequest,
    responses(
        (status = 200, description = "Manual detection config updated", body = GenericMessageResponse),
        (status = 400, description = "Update failed", body = GenericMessageResponse)
    )
)]
pub async fn update_manual_detection_config(
    State(state): State<AppState>,
    Json(req): Json<UpdateManualDetectionConfigRequest>,
) -> Result<Json<GenericMessageResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    state
        .config_service
        .set_manual_detection(req.enable, req.interval_seconds, req.types)
        .await
        .map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                Json(GenericMessageResponse {
                    success: false,
                    message: e.to_string(),
                }),
            )
        })?;

    Ok(Json(GenericMessageResponse {
        success: true,
        message: "Manual detection configuration updated successfully".to_string(),
    }))
}

#[utoipa::path(
    patch,
    path = "/api/v1/config/events",
    tag = "Config",
    request_body = UpdateEventsRetentionConfigRequest,
    responses(
        (status = 200, description = "Events retention config updated", body = GenericMessageResponse),
        (status = 400, description = "Update failed", body = GenericMessageResponse)
    )
)]
pub async fn update_events_config(
    State(state): State<AppState>,
    Json(req): Json<UpdateEventsRetentionConfigRequest>,
) -> Result<Json<GenericMessageResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    state
        .config_service
        .set_events_retention(req.max_storage_mb, req.max_age_days, req.cleanup_mode)
        .await
        .map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                Json(GenericMessageResponse {
                    success: false,
                    message: e.to_string(),
                }),
            )
        })?;

    Ok(Json(GenericMessageResponse {
        success: true,
        message: "Events retention configuration updated successfully".to_string(),
    }))
}

#[utoipa::path(
    patch,
    path = "/api/v1/config/timelapse",
    tag = "Config",
    request_body = UpdateTimelapseConfigRequest,
    responses(
        (status = 200, description = "Timelapse config updated", body = GenericMessageResponse),
        (status = 400, description = "Validation failed", body = GenericMessageResponse)
    )
)]
pub async fn update_timelapse_config(
    State(state): State<AppState>,
    Json(req): Json<UpdateTimelapseConfigRequest>,
) -> Result<Json<GenericMessageResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    state
        .config_service
        .set_timelapse_config(req.into())
        .await
        .map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                Json(GenericMessageResponse {
                    success: false,
                    message: e.to_string(),
                }),
            )
        })?;

    Ok(Json(GenericMessageResponse {
        success: true,
        message: "Timelapse configuration updated successfully".to_string(),
    }))
}

#[cfg(test)]
mod tests {
    use crate::{ApiDoc, create_router, state::AppState};
    use app_core::{
        domain::{
            config::{AuthConfig, BotConfig, CleanupMode, DetectorConfig, StreamingConfig},
            object::{Object, ObjectClass},
        },
        traits::object_detector::ObjectDetector,
    };
    use app_services::{
        AuthService, CameraService, ConfigService, EventService, LoginRequest, MediaService,
        StreamManager,
    };
    use axum::{
        body::Body,
        http::{Request, StatusCode, header},
    };
    use http_body_util::BodyExt;
    use repository::{db_store::DbStore, memory_repository::MemoryRepository};
    use std::sync::Arc;
    use tokio::sync::Mutex;
    use tower::ServiceExt;
    use utoipa::OpenApi;

    struct DummyDetector;
    impl ObjectDetector for DummyDetector {
        fn detect(&mut self, _: &[u8], _: f32, _: &[ObjectClass]) -> anyhow::Result<Vec<Object>> {
            Ok(vec![])
        }
    }

    #[tokio::test]
    async fn test_patch_events_retention_config_persists_and_registers_openapi() {
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let temp_dir = std::env::temp_dir().join("oet_http_config_events_test");
        let event_service = Arc::new(EventService::new(store.clone(), temp_dir));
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
            store,
        ));
        let stream_manager = Arc::new(StreamManager::new(
            repo.clone(),
            StreamingConfig::default(),
        ));
        let detector: Arc<Mutex<dyn ObjectDetector>> = Arc::new(Mutex::new(DummyDetector));
        let auth_service = Arc::new(AuthService::new(AuthConfig {
            enabled: true,
            username: "admin".to_string(),
            password: "admin".to_string(),
            jwt_secret: "test-jwt-secret".to_string(),
            token_expiration_hours: 1,
        }));
        let media_service = Arc::new(MediaService::new(repo.clone(), detector));
        let timelapse_service = Arc::new(app_services::TimelapseService::new(
            repo.clone(),
            media_service.clone(),
            std::env::temp_dir().join("oet_http_cfg_test_tl"),
        ));
        let state = AppState {
            auth_service: auth_service.clone(),
            camera_service: Arc::new(CameraService::new(repo.clone())),
            media_service,
            config_service: Arc::new(ConfigService::new(repo)),
            stream_manager,
            event_service,
            timelapse_service,
        };
        let token = auth_service
            .login(&LoginRequest {
                username: "admin".to_string(),
                password: "admin".to_string(),
            })
            .unwrap()
            .token;
        let app = create_router(state);

        let patch_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/v1/config/events")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"max_storage_mb":256,"max_age_days":14,"cleanup_mode":"delete_snapshot_only"}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(patch_resp.status(), StatusCode::OK);

        let get_resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/config")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_resp.status(), StatusCode::OK);
        let cfg: BotConfig =
            serde_json::from_slice(&get_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert_eq!(cfg.events.max_storage_mb, 256);
        assert_eq!(cfg.events.max_age_days, 14);
        assert_eq!(cfg.events.cleanup_mode, CleanupMode::DeleteSnapshotOnly);

        let openapi = ApiDoc::openapi();
        assert!(openapi.paths.paths.contains_key("/api/v1/config/events"));
    }

    #[tokio::test]
    async fn test_patch_timelapse_config_validates_persists_and_registers_openapi() {
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let temp_dir = std::env::temp_dir().join("oet_http_config_timelapse_test");
        let event_service = Arc::new(EventService::new(store.clone(), temp_dir));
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
            store,
        ));
        let stream_manager = Arc::new(StreamManager::new(
            repo.clone(),
            StreamingConfig::default(),
        ));
        let detector: Arc<Mutex<dyn ObjectDetector>> = Arc::new(Mutex::new(DummyDetector));
        let auth_service = Arc::new(AuthService::new(AuthConfig {
            enabled: true,
            username: "admin".to_string(),
            password: "admin".to_string(),
            jwt_secret: "test-jwt-secret".to_string(),
            token_expiration_hours: 1,
        }));
        let media_service = Arc::new(MediaService::new(repo.clone(), detector));
        let timelapse_service = Arc::new(app_services::TimelapseService::new(
            repo.clone(),
            media_service.clone(),
            std::env::temp_dir().join("oet_http_cfg_test_tl"),
        ));
        let state = AppState {
            auth_service: auth_service.clone(),
            camera_service: Arc::new(CameraService::new(repo.clone())),
            media_service,
            config_service: Arc::new(ConfigService::new(repo)),
            stream_manager,
            event_service,
            timelapse_service,
        };
        let token = auth_service
            .login(&LoginRequest {
                username: "admin".to_string(),
                password: "admin".to_string(),
            })
            .unwrap()
            .token;
        let app = create_router(state);

        // Invalid interval returns 400 Bad Request
        let bad_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/v1/config/timelapse")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"interval_minutes":4}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_resp.status(), StatusCode::BAD_REQUEST);

        // Invalid target_duration returns 400 Bad Request
        let bad_dur_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/v1/config/timelapse")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"target_duration_per_camera_seconds":61}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_dur_resp.status(), StatusCode::BAD_REQUEST);

        // Valid PATCH updates and persists
        let patch_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/v1/config/timelapse")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        r#"{"enable":true,"send_in_daily_report":false,"interval_minutes":15,"target_duration_per_camera_seconds":20,"retention_days":14}"#,
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(patch_resp.status(), StatusCode::OK);

        let get_resp = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/config")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_resp.status(), StatusCode::OK);
        let cfg: BotConfig =
            serde_json::from_slice(&get_resp.into_body().collect().await.unwrap().to_bytes())
                .unwrap();
        assert!(cfg.timelapse.enable);
        assert!(!cfg.timelapse.send_in_daily_report);
        assert_eq!(cfg.timelapse.interval_minutes, 15);
        assert_eq!(cfg.timelapse.target_duration_per_camera_seconds, 20);
        assert_eq!(cfg.timelapse.retention_days, 14);

        let openapi = ApiDoc::openapi();
        assert!(openapi.paths.paths.contains_key("/api/v1/config/timelapse"));
    }

    #[test]
    fn test_embedded_web_assets_include_daily_timelapse_settings_and_camera_toggle() {
        let html = crate::WebAssets::get("index.html").expect("index.html embedded");
        let html_str = std::str::from_utf8(&html.data).unwrap();
        assert!(html_str.contains("id=\"settings-timelapse-card\""));
        assert!(html_str.contains("id=\"cfg-timelapse-enable\""));
        assert!(html_str.contains("id=\"cfg-timelapse-interval-minutes\""));

        let cameras_js = crate::WebAssets::get("js/components/cameras.js").expect("cameras.js embedded");
        let cameras_str = std::str::from_utf8(&cameras_js.data).unwrap();
        assert!(cameras_str.contains("camera-timelapse-toggle"));
        assert!(cameras_str.contains("setCameraTimelapse"));

        assert!(crate::WebAssets::get("js/timelapse-settings-helpers.js").is_some());
    }

    #[tokio::test]
    async fn test_get_available_detector_types_always_includes_unknown_and_manual_detection_empty_types() {
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let temp_dir = std::env::temp_dir().join("oet_http_config_unknown_test");
        let event_service = Arc::new(EventService::new(store.clone(), temp_dir));
        let repo = Arc::new(MemoryRepository::new(
            BotConfig {
                polling_seconds: 1,
                between_seconds: 600,
                send_errors: false,
                auto_renewal: false,
                recording_clip: 10,
                detector: DetectorConfig {
                    enable: true,
                    min_confidence: 0.5,
                    types: vec![ObjectClass::Person, ObjectClass::Car],
                },
                manual_detection: Default::default(),
                events: Default::default(),
                timelapse: Default::default(),
            },
            store,
        ));
        let stream_manager = Arc::new(StreamManager::new(
            repo.clone(),
            StreamingConfig::default(),
        ));
        let detector: Arc<Mutex<dyn ObjectDetector>> = Arc::new(Mutex::new(DummyDetector));
        let auth_service = Arc::new(AuthService::new(AuthConfig {
            enabled: true,
            username: "admin".to_string(),
            password: "admin".to_string(),
            jwt_secret: "test-jwt-secret".to_string(),
            token_expiration_hours: 1,
        }));
        let media_service = Arc::new(MediaService::new(repo.clone(), detector));
        let timelapse_service = Arc::new(app_services::TimelapseService::new(
            repo.clone(),
            media_service.clone(),
            std::env::temp_dir().join("oet_http_cfg_unknown_tl"),
        ));
        let state = AppState {
            auth_service: auth_service.clone(),
            camera_service: Arc::new(CameraService::new(repo.clone())),
            media_service,
            config_service: Arc::new(ConfigService::new(repo)),
            stream_manager,
            event_service,
            timelapse_service,
        };
        let token = auth_service
            .login(&LoginRequest {
                username: "admin".to_string(),
                password: "admin".to_string(),
            })
            .unwrap()
            .token;
        let app = create_router(state.clone());

        let resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/config/detector-types")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::OK);
        let available: Vec<ObjectClass> =
            serde_json::from_slice(&resp.into_body().collect().await.unwrap().to_bytes()).unwrap();
        assert!(
            available.contains(&ObjectClass::Unknown),
            "available detector types should include unknown for manual selection, got {available:?}"
        );

        let patch_unknown = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/v1/config/manual-detection")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"enable":true,"types":["unknown"]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(patch_unknown.status(), StatusCode::OK);

        let cfg = state.config_service.get_config().await;
        assert_eq!(cfg.manual_detection.types, vec![ObjectClass::Unknown]);

        let patch_empty = app
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/v1/config/manual-detection")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"enable":true,"types":[]}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(patch_empty.status(), StatusCode::OK);

        let cfg_reloaded = state.config_service.get_config().await;
        assert!(cfg_reloaded.manual_detection.types.is_empty());
    }
}
