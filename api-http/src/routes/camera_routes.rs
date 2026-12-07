use crate::{
    dto::{
        AddCameraRequest, CameraResponse, GenericMessageResponse, SetCameraNameRequest,
        SetCameraTimelapseRequest, SetCredentialsRequest, SetMultiChannelDetectionRequest,
        SetSnapshotMethodRequest,
    },
    state::AppState,
};
use app_core::domain::camera::SnapshotMethod;
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use tracing::error;

#[utoipa::path(
    get,
    path = "/api/v1/cameras",
    tag = "Cameras",
    responses(
        (status = 200, description = "List of all registered cameras", body = Vec<CameraResponse>)
    )
)]
pub async fn get_cameras(State(state): State<AppState>) -> Json<Vec<CameraResponse>> {
    let dtos = state.camera_service.get_cameras_dto().await;
    Json(dtos.into_iter().map(CameraResponse::from).collect())
}

#[utoipa::path(
    get,
    path = "/api/v1/cameras/{id}",
    tag = "Cameras",
    params(
        ("id" = i64, Path, description = "Camera ID")
    ),
    responses(
        (status = 200, description = "Camera details", body = CameraResponse),
        (status = 404, description = "Camera not found", body = GenericMessageResponse)
    )
)]
pub async fn get_camera(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<CameraResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    match state.camera_service.get_camera_dto(id).await {
        Ok(dto) => Ok(Json(CameraResponse::from(dto))),
        Err(err) => Err((
            StatusCode::NOT_FOUND,
            Json(GenericMessageResponse {
                success: false,
                message: err.to_string(),
            }),
        )),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/cameras",
    tag = "Cameras",
    request_body = AddCameraRequest,
    responses(
        (status = 201, description = "Camera added successfully", body = GenericMessageResponse),
        (status = 400, description = "Error adding camera", body = GenericMessageResponse)
    )
)]
pub async fn add_camera(
    State(state): State<AppState>,
    Json(req): Json<AddCameraRequest>,
) -> Result<(StatusCode, Json<GenericMessageResponse>), (StatusCode, Json<GenericMessageResponse>)>
{
    match state
        .camera_service
        .add_camera(&req.uri, &req.username, &req.password)
        .await
    {
        Ok(camera_id) => Ok((
            StatusCode::CREATED,
            Json(GenericMessageResponse {
                success: true,
                message: format!("Camera added successfully with id: {}", camera_id),
            }),
        )),
        Err(err) => {
            error!("Error adding camera: {}", err);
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
    delete,
    path = "/api/v1/cameras/{id}",
    tag = "Cameras",
    params(
        ("id" = i64, Path, description = "Camera ID")
    ),
    responses(
        (status = 200, description = "Camera deleted successfully", body = GenericMessageResponse),
        (status = 400, description = "Error deleting camera", body = GenericMessageResponse)
    )
)]
pub async fn delete_camera(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<GenericMessageResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    match state.camera_service.delete_camera(id).await {
        Ok(_) => Ok(Json(GenericMessageResponse {
            success: true,
            message: format!("Camera {} deleted successfully", id),
        })),
        Err(err) => {
            error!("Error deleting camera {}: {}", id, err);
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
    put,
    path = "/api/v1/cameras/{id}/name",
    tag = "Cameras",
    params(
        ("id" = i64, Path, description = "Camera ID")
    ),
    request_body = SetCameraNameRequest,
    responses(
        (status = 200, description = "Camera name updated", body = GenericMessageResponse),
        (status = 400, description = "Error updating name", body = GenericMessageResponse)
    )
)]
pub async fn set_camera_name(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<SetCameraNameRequest>,
) -> Result<Json<GenericMessageResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    match state.camera_service.set_camera_name(id, &req.name).await {
        Ok(_) => Ok(Json(GenericMessageResponse {
            success: true,
            message: "Camera name updated successfully".to_string(),
        })),
        Err(err) => Err((
            StatusCode::BAD_REQUEST,
            Json(GenericMessageResponse {
                success: false,
                message: err.to_string(),
            }),
        )),
    }
}

#[utoipa::path(
    put,
    path = "/api/v1/cameras/{id}/credentials",
    tag = "Cameras",
    params(
        ("id" = i64, Path, description = "Camera ID")
    ),
    request_body = SetCredentialsRequest,
    responses(
        (status = 200, description = "Camera credentials updated", body = GenericMessageResponse),
        (status = 400, description = "Error updating credentials", body = GenericMessageResponse)
    )
)]
pub async fn set_credentials(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<SetCredentialsRequest>,
) -> Result<Json<GenericMessageResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    match state
        .camera_service
        .set_credentials(id, &req.username, &req.password)
        .await
    {
        Ok(_) => Ok(Json(GenericMessageResponse {
            success: true,
            message: "Credentials updated successfully".to_string(),
        })),
        Err(err) => Err((
            StatusCode::BAD_REQUEST,
            Json(GenericMessageResponse {
                success: false,
                message: err.to_string(),
            }),
        )),
    }
}

#[utoipa::path(
    put,
    path = "/api/v1/cameras/{id}/snapshot-method",
    tag = "Cameras",
    params(
        ("id" = i64, Path, description = "Camera ID")
    ),
    request_body = SetSnapshotMethodRequest,
    responses(
        (status = 200, description = "Snapshot method updated", body = GenericMessageResponse),
        (status = 400, description = "Invalid method or error", body = GenericMessageResponse)
    )
)]
pub async fn set_snapshot_method(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<SetSnapshotMethodRequest>,
) -> Result<Json<GenericMessageResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    let method: SnapshotMethod = req.method.parse().map_err(|err: String| {
        (
            StatusCode::BAD_REQUEST,
            Json(GenericMessageResponse {
                success: false,
                message: err,
            }),
        )
    })?;

    match state.camera_service.set_snapshot_method(id, method).await {
        Ok(_) => Ok(Json(GenericMessageResponse {
            success: true,
            message: format!("Snapshot method updated to '{}'", method),
        })),
        Err(err) => Err((
            StatusCode::BAD_REQUEST,
            Json(GenericMessageResponse {
                success: false,
                message: err.to_string(),
            }),
        )),
    }
}

#[utoipa::path(
    put,
    path = "/api/v1/cameras/{id}/multi-channel-detection",
    tag = "Cameras",
    params(
        ("id" = i64, Path, description = "Camera ID")
    ),
    request_body = SetMultiChannelDetectionRequest,
    responses(
        (status = 200, description = "Multi-channel detection updated", body = GenericMessageResponse),
        (status = 400, description = "Error updating setting", body = GenericMessageResponse)
    )
)]
pub async fn set_multi_channel_detection(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<SetMultiChannelDetectionRequest>,
) -> Result<Json<GenericMessageResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    match state
        .camera_service
        .set_multi_channel_detection(id, req.enable)
        .await
    {
        Ok(_) => Ok(Json(GenericMessageResponse {
            success: true,
            message: format!("Multi-channel detection set to {}", req.enable),
        })),
        Err(err) => Err((
            StatusCode::BAD_REQUEST,
            Json(GenericMessageResponse {
                success: false,
                message: err.to_string(),
            }),
        )),
    }
}

#[utoipa::path(
    post,
    path = "/api/v1/cameras/{id}/fix-snapshot-uri",
    tag = "Cameras",
    params(
        ("id" = i64, Path, description = "Camera ID")
    ),
    responses(
        (status = 200, description = "Snapshot URI fixed", body = GenericMessageResponse),
        (status = 400, description = "Error fixing URI", body = GenericMessageResponse)
    )
)]
pub async fn fix_snapshot_uri(
    State(state): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<GenericMessageResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    match state.camera_service.fix_snapshot_uri(id).await {
        Ok(uri) => Ok(Json(GenericMessageResponse {
            success: true,
            message: format!("Snapshot URI resolved/fixed: {}", uri),
        })),
        Err(err) => Err((
            StatusCode::BAD_REQUEST,
            Json(GenericMessageResponse {
                success: false,
                message: err.to_string(),
            }),
        )),
    }
}

#[utoipa::path(
    patch,
    path = "/api/v1/cameras/{id}/timelapse",
    tag = "Cameras",
    params(
        ("id" = i64, Path, description = "Camera ID")
    ),
    request_body = SetCameraTimelapseRequest,
    responses(
        (status = 200, description = "Camera timelapse flag updated", body = GenericMessageResponse),
        (status = 404, description = "Camera not found", body = GenericMessageResponse)
    )
)]
pub async fn set_camera_timelapse(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Json(req): Json<SetCameraTimelapseRequest>,
) -> Result<Json<GenericMessageResponse>, (StatusCode, Json<GenericMessageResponse>)> {
    if let Err(err) = state.camera_service.get_camera(id).await {
        return Err((
            StatusCode::NOT_FOUND,
            Json(GenericMessageResponse {
                success: false,
                message: err.to_string(),
            }),
        ));
    }

    match state
        .camera_service
        .set_timelapse_enabled(id, req.enable)
        .await
    {
        Ok(_) => Ok(Json(GenericMessageResponse {
            success: true,
            message: format!("Timelapse set to {} for camera {}", req.enable, id),
        })),
        Err(err) => Err((
            StatusCode::BAD_REQUEST,
            Json(GenericMessageResponse {
                success: false,
                message: err.to_string(),
            }),
        )),
    }
}

#[cfg(test)]
mod tests {
    use crate::{ApiDoc, create_router, state::AppState};
    use app_core::{
        domain::{
            camera::{
                CameraConnectionData, CameraData, CameraStatus, DeviceInfo, OnvifCameraEvent,
                SnapshotMethod,
            },
            config::{AuthConfig, BotConfig, DetectorConfig, StreamingConfig},
            object::{Object, ObjectClass},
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
                uri: "http://192.168.1.50/onvif".to_string(),
                username: String::new(),
                password: String::new(),
            }
        }
        async fn create_user_and_fix_snapshot_uri(&self, _: &str, _: &str) -> anyhow::Result<String> {
            anyhow::bail!("unused")
        }
        async fn unsubscribe(&self) {}
        async fn renew_subscription(&self, _: &str) {}
        async fn get_device_info(&self) -> anyhow::Result<DeviceInfo> {
            Ok(DeviceInfo {
                manufacturer: "Generic".to_string(),
                model: "Cam".to_string(),
                firmware_version: "1.0".to_string(),
                serial_number: "1".to_string(),
            })
        }
    }

    #[tokio::test]
    async fn test_patch_camera_timelapse_updates_dto_and_handles_missing_camera() {
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let event_service = Arc::new(EventService::new(
            store.clone(),
            std::env::temp_dir().join("oet_http_cam_tl_test"),
        ));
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
        repo.add_camera(CameraData {
            id: 0,
            name: "FrontCam".to_string(),
            address: "uuid:front".to_string(),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Api,
            rtsp_uri: None,
            multi_channel_detection: false,
            timelapse_enabled: true,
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
        let detector: Arc<Mutex<dyn ObjectDetector>> = Arc::new(Mutex::new(DummyDetector));
        let stream_manager = Arc::new(StreamManager::new(
            repo.clone(),
            StreamingConfig::default(),
        ));
        let media_service = Arc::new(MediaService::new(repo.clone(), detector));
        let timelapse_service = Arc::new(app_services::TimelapseService::new(
            repo.clone(),
            media_service.clone(),
            std::env::temp_dir().join("oet_http_cam_test_tl"),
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

        // PATCH disable
        let patch_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/v1/cameras/1/timelapse")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"enable":false}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(patch_resp.status(), StatusCode::OK);

        // GET camera confirms timelapse_enabled is false
        let get_resp = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/cameras/1")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(get_resp.status(), StatusCode::OK);
        let cam_json: serde_json::Value = serde_json::from_slice(
            &get_resp.into_body().collect().await.unwrap().to_bytes(),
        )
        .unwrap();
        assert_eq!(cam_json["timelapse_enabled"], false);

        // Missing camera returns 404
        let missing_resp = app
            .oneshot(
                Request::builder()
                    .method("PATCH")
                    .uri("/api/v1/cameras/999/timelapse")
                    .header(header::AUTHORIZATION, format!("Bearer {token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(r#"{"enable":true}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(missing_resp.status(), StatusCode::NOT_FOUND);

        let openapi = ApiDoc::openapi();
        assert!(
            openapi
                .paths
                .paths
                .contains_key("/api/v1/cameras/{id}/timelapse")
        );
    }
}
