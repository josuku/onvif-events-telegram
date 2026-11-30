use crate::{
    dto::{GenericMessageResponse, StreamQuery, WsClientCommand, WsServerEvent},
    state::AppState,
};
use app_core::CameraId;
use app_services::{StreamKey, StreamQuality, StreamStatusEvent, StreamStatusState};
use axum::{
    Json,
    body::Body,
    extract::{
        Path, Query, State, WebSocketUpgrade,
        ws::{Message, WebSocket},
    },
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use bytes::{BufMut, Bytes, BytesMut};
use futures_util::{SinkExt, StreamExt};
use std::collections::HashMap;
use tokio::{
    sync::{broadcast::error::RecvError, mpsc},
    task::JoinHandle,
};
use tracing::{debug, warn};

const WS_OUTBOUND_CAPACITY: usize = 64;

pub fn encode_binary_frame(camera_id: CameraId, quality: StreamQuality, jpeg_bytes: &[u8]) -> Bytes {
    let mut buf = BytesMut::with_capacity(9 + jpeg_bytes.len());
    buf.put_u64(camera_id as u64);
    buf.put_u8(quality.as_u8());
    buf.put_slice(jpeg_bytes);
    buf.freeze()
}

pub async fn ws_stream(ws: WebSocketUpgrade, State(state): State<AppState>) -> impl IntoResponse {
    ws.on_upgrade(move |socket| handle_socket(socket, state))
}

#[utoipa::path(
    get,
    path = "/api/v1/cameras/{id}/stream",
    tag = "Media",
    params(
        ("id" = i64, Path, description = "Camera ID"),
        ("quality" = Option<String>, Query, description = "Stream quality profile ('grid' or 'hd', defaults to 'grid')")
    ),
    responses(
        (status = 200, description = "MJPEG live video stream", content_type = "multipart/x-mixed-replace; boundary=frame"),
        (status = 400, description = "Invalid stream quality", body = GenericMessageResponse),
        (status = 401, description = "Unauthorized"),
        (status = 404, description = "Camera not found", body = GenericMessageResponse)
    )
)]
pub async fn get_camera_stream(
    State(state): State<AppState>,
    Path(id): Path<i64>,
    Query(query): Query<StreamQuery>,
) -> Result<Response, (StatusCode, Json<GenericMessageResponse>)> {
    let quality = match query.quality.as_deref() {
        Some(raw) => raw.parse::<StreamQuality>().map_err(|msg| {
            (
                StatusCode::BAD_REQUEST,
                Json(GenericMessageResponse {
                    success: false,
                    message: msg,
                }),
            )
        })?,
        None => StreamQuality::Grid,
    };

    if let Err(err) = state.camera_service.get_camera(id).await {
        return Err((
            StatusCode::NOT_FOUND,
            Json(GenericMessageResponse {
                success: false,
                message: err.to_string(),
            }),
        ));
    }

    let sub = state
        .stream_manager
        .subscribe(id, quality)
        .await
        .map_err(|err| {
            let status = if err.to_string().contains("not found") {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::BAD_GATEWAY
            };
            (
                status,
                Json(GenericMessageResponse {
                    success: false,
                    message: err.to_string(),
                }),
            )
        })?;

    let stream = futures_util::stream::unfold(sub, |mut sub| async move {
        loop {
            tokio::select! {
                frame_res = sub.frames.recv() => {
                    match frame_res {
                        Ok(jpeg) => {
                            let header = format!(
                                "--frame\r\nContent-Type: image/jpeg\r\nContent-Length: {}\r\n\r\n",
                                jpeg.len()
                            );
                            let mut chunk = BytesMut::with_capacity(header.len() + jpeg.len() + 2);
                            chunk.put_slice(header.as_bytes());
                            chunk.put_slice(&jpeg);
                            chunk.put_slice(b"\r\n");
                            return Some((Ok::<Bytes, std::convert::Infallible>(chunk.freeze()), sub));
                        }
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => return None,
                    }
                }
                changed = sub.status.changed() => {
                    if changed.is_err() {
                        return None;
                    }
                    let status = sub.status.borrow().clone();
                    if matches!(status.state, StreamStatusState::Error | StreamStatusState::Stopped) {
                        return None;
                    }
                }
            }
        }
    });

    let mut headers = HeaderMap::new();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("multipart/x-mixed-replace; boundary=frame"),
    );
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));

    Ok((headers, Body::from_stream(stream)).into_response())
}

async fn handle_socket(socket: WebSocket, state: AppState) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let (outbound_tx, mut outbound_rx) = mpsc::channel::<Message>(WS_OUTBOUND_CAPACITY);

    let writer_task = tokio::spawn(async move {
        while let Some(msg) = outbound_rx.recv().await {
            if ws_tx.send(msg).await.is_err() {
                break;
            }
        }
    });

    let mut active_streams: HashMap<StreamKey, JoinHandle<()>> = HashMap::new();

    while let Some(incoming) = ws_rx.next().await {
        match incoming {
            Ok(Message::Text(text)) => {
                handle_text_command(&text, &state, &outbound_tx, &mut active_streams).await;
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(err) => {
                debug!("WebSocket receive error: {}", err);
                break;
            }
        }
    }

    for (_, task) in active_streams.drain() {
        task.abort();
    }
    writer_task.abort();
}

async fn handle_text_command(
    text: &str,
    state: &AppState,
    outbound_tx: &mpsc::Sender<Message>,
    active_streams: &mut HashMap<StreamKey, JoinHandle<()>>,
) {
    let cmd: WsClientCommand = match serde_json::from_str(text) {
        Ok(c) => c,
        Err(err) => {
            warn!("Invalid WebSocket command JSON: {}", err);
            return;
        }
    };

    match cmd {
        WsClientCommand::Play { camera_id, quality } => {
            let key = StreamKey { camera_id, quality };
            if let Some(existing) = active_streams.get(&key)
                && !existing.is_finished()
            {
                return;
            }

            match state.stream_manager.subscribe(camera_id, quality).await {
                Ok(mut sub) => {
                    let tx = outbound_tx.clone();
                    let task = tokio::spawn(async move {
                        let initial = sub.status.borrow().clone();
                        send_status_event(&tx, initial).await;

                        loop {
                            tokio::select! {
                                frame_res = sub.frames.recv() => {
                                    match frame_res {
                                        Ok(jpeg) => {
                                            let payload = encode_binary_frame(camera_id, quality, &jpeg);
                                            if tx.send(Message::Binary(payload)).await.is_err() {
                                                break;
                                            }
                                        }
                                        Err(RecvError::Lagged(_)) => continue,
                                        Err(RecvError::Closed) => break,
                                    }
                                }
                                changed = sub.status.changed() => {
                                    if changed.is_err() {
                                        break;
                                    }
                                    let status = sub.status.borrow().clone();
                                    let is_terminal = matches!(status.state, StreamStatusState::Error | StreamStatusState::Stopped);
                                    send_status_event(&tx, status).await;
                                    if is_terminal {
                                        break;
                                    }
                                }
                            }
                        }
                    });
                    active_streams.insert(key, task);
                }
                Err(err) => {
                    send_status_event(
                        outbound_tx,
                        StreamStatusEvent {
                            camera_id,
                            quality,
                            state: StreamStatusState::Error,
                            message: Some(err.to_string()),
                        },
                    )
                    .await;
                }
            }
        }
        WsClientCommand::Stop { camera_id, quality } => {
            let key = StreamKey { camera_id, quality };
            if let Some(task) = active_streams.remove(&key) {
                task.abort();
                send_status_event(
                    outbound_tx,
                    StreamStatusEvent {
                        camera_id,
                        quality,
                        state: StreamStatusState::Stopped,
                        message: None,
                    },
                )
                .await;
            }
        }
        WsClientCommand::StopAll => {
            for (key, task) in active_streams.drain() {
                task.abort();
                send_status_event(
                    outbound_tx,
                    StreamStatusEvent {
                        camera_id: key.camera_id,
                        quality: key.quality,
                        state: StreamStatusState::Stopped,
                        message: None,
                    },
                )
                .await;
            }
        }
    }
}

async fn send_status_event(outbound_tx: &mpsc::Sender<Message>, event: StreamStatusEvent) {
    let payload: WsServerEvent = event.into();
    if let Ok(json) = serde_json::to_string(&payload) {
        let _ = outbound_tx.send(Message::Text(json.into())).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::create_router;
    use app_core::{
        domain::{
            camera::{
                CameraConnectionData, CameraData, CameraStatus, DeviceInfo, OnvifCameraEvent,
                SnapshotMethod,
            },
            config::{AuthConfig, BotConfig, DetectorConfig, StreamProfileConfig, StreamingConfig},
            object::{Object, ObjectClass},
        },
        traits::{
            object_detector::ObjectDetector, onvif_camera_client::OnvifCameraClient,
        },
    };
    use app_services::{
        AuthService, CameraService, ConfigService, FrameSource, FrameSourceFactory, MediaService,
        StreamManager,
    };
    use async_trait::async_trait;
    use axum::{
        body::Body,
        http::{Request, StatusCode},
    };
    use repository::{db_store::DbStore, memory_repository::MemoryRepository};
    use std::{
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tokio::sync::Mutex;
    use tokio_tungstenite::{
        WebSocketStream,
        tungstenite::{Message as TungsteniteMsg, protocol::Role},
    };
    use tower::ServiceExt;

    struct DummyDetector;
    impl ObjectDetector for DummyDetector {
        fn detect(&mut self, _: &[u8], _: f32, _: &[ObjectClass]) -> anyhow::Result<Vec<Object>> {
            Ok(vec![])
        }
    }

    struct DummyOnvifClient {
        conn: CameraConnectionData,
        fail_rtsp_lookup: bool,
    }

    #[async_trait]
    impl OnvifCameraClient for DummyOnvifClient {
        async fn get_snapshot_uri(&self) -> anyhow::Result<String> {
            Ok(String::new())
        }
        async fn get_rtsp_uri(&self) -> anyhow::Result<String> {
            if self.fail_rtsp_lookup {
                anyhow::bail!(
                    "ONVIF Media GetStreamUri failed for {}:{}",
                    self.conn.username,
                    self.conn.password
                );
            }
            Ok("rtsp://127.0.0.1:554/stream1".to_string())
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
            self.conn.clone()
        }
        async fn create_user_and_fix_snapshot_uri(&self, _: &str, _: &str) -> anyhow::Result<String> {
            Ok(String::new())
        }
        async fn unsubscribe(&self) {}
        async fn renew_subscription(&self, _: &str) {}
        async fn get_device_info(&self) -> anyhow::Result<DeviceInfo> {
            Ok(DeviceInfo {
                manufacturer: "Test".to_string(),
                model: "Cam".to_string(),
                firmware_version: "1.0".to_string(),
                serial_number: "123".to_string(),
            })
        }
    }

    struct MockFrameSourceFactory {
        open_calls: AtomicUsize,
    }

    impl MockFrameSourceFactory {
        fn new() -> Self {
            Self {
                open_calls: AtomicUsize::new(0),
            }
        }
    }

    #[async_trait]
    impl FrameSourceFactory for MockFrameSourceFactory {
        async fn open(&self, _: &str, _: &StreamProfileConfig) -> anyhow::Result<FrameSource> {
            self.open_calls.fetch_add(1, Ordering::SeqCst);
            let (tx, rx) = mpsc::channel(8);
            tokio::spawn(async move {
                let frame = Bytes::from_static(&[0xFF, 0xD8, 0x11, 0x22, 0xFF, 0xD9]);
                loop {
                    if tx.send(Ok(frame.clone())).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(15)).await;
                }
            });
            Ok(FrameSource {
                frames: rx,
                _guard: None,
            })
        }
    }

    async fn build_test_state(auth_enabled: bool) -> (AppState, Arc<MockFrameSourceFactory>) {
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
            },
            store,
        ));
        repo.add_camera(CameraData {
            id: 7,
            name: "Yard".to_string(),
            address: "192.168.1.77".to_string(),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Rtsp,
            rtsp_uri: Some("rtsp://192.168.1.77:554/stream1".to_string()),
            multi_channel_detection: false,
            device_info: None,
            onvif_client: Arc::new(DummyOnvifClient {
                conn: CameraConnectionData {
                    uri: "http://192.168.1.77/onvif/device_service".to_string(),
                    username: "admin".to_string(),
                    password: "secret".to_string(),
                },
                fail_rtsp_lookup: false,
            }),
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
        })
        .await
        .unwrap();

        let factory = Arc::new(MockFrameSourceFactory::new());
        let stream_manager = Arc::new(StreamManager::with_factory(
            repo.clone(),
            StreamingConfig::default(),
            factory.clone(),
            Duration::from_millis(80),
        ));
        let detector: Arc<Mutex<dyn ObjectDetector>> = Arc::new(Mutex::new(DummyDetector));
        let auth_service = Arc::new(AuthService::new(AuthConfig {
            enabled: auth_enabled,
            username: "admin".to_string(),
            password: "admin".to_string(),
            jwt_secret: "test-jwt-secret".to_string(),
            token_expiration_hours: 1,
        }));

        let state = AppState {
            auth_service,
            camera_service: Arc::new(CameraService::new(repo.clone())),
            media_service: Arc::new(MediaService::new(repo.clone(), detector)),
            config_service: Arc::new(ConfigService::new(repo)),
            stream_manager,
        };
        (state, factory)
    }

    #[test]
    fn test_encode_binary_frame_header_and_payload() {
        let encoded = encode_binary_frame(42, StreamQuality::Hd, &[0xFF, 0xD8, 0xFF, 0xD9]);
        assert_eq!(&encoded[..8], &42u64.to_be_bytes());
        assert_eq!(encoded[8], 1);
        assert_eq!(&encoded[9..], &[0xFF, 0xD8, 0xFF, 0xD9]);
    }

    #[tokio::test]
    async fn test_ws_stream_rejects_unauthenticated_request_when_auth_enabled() {
        let (state, _) = build_test_state(true).await;
        let app = create_router(state);

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/stream/ws")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    async fn connect_in_memory_ws(
        app: axum::Router,
        path_and_query: &str,
    ) -> WebSocketStream<hyper_util::rt::TokioIo<hyper::upgrade::Upgraded>> {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);

        tokio::spawn(async move {
            let service = hyper_util::service::TowerToHyperService::new(app);
            let _ = hyper::server::conn::http1::Builder::new()
                .serve_connection(hyper_util::rt::TokioIo::new(server_io), service)
                .with_upgrades()
                .await;
        });

        let (mut sender, conn) =
            hyper::client::conn::http1::handshake(hyper_util::rt::TokioIo::new(client_io))
                .await
                .unwrap();
        tokio::spawn(async move {
            let _ = conn.with_upgrades().await;
        });

        let req = Request::builder()
            .method("GET")
            .uri(path_and_query)
            .header("Host", "localhost")
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .body(Body::empty())
            .unwrap();

        let resp = sender.send_request(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::SWITCHING_PROTOCOLS);
        let upgraded = hyper::upgrade::on(resp).await.unwrap();
        WebSocketStream::from_raw_socket(
            hyper_util::rt::TokioIo::new(upgraded),
            Role::Client,
            None,
        )
        .await
    }

    #[tokio::test]
    async fn test_ws_stream_play_stop_and_per_session_fanout() {
        let (state, factory) = build_test_state(true).await;
        let token = state
            .auth_service
            .login(&app_services::LoginRequest {
                username: "admin".to_string(),
                password: "admin".to_string(),
            })
            .unwrap()
            .token;
        let app = create_router(state);

        let ws_path = format!("/api/v1/stream/ws?token={token}");
        let mut ws1 = connect_in_memory_ws(app.clone(), &ws_path).await;
        let mut ws2 = connect_in_memory_ws(app, &ws_path).await;

        let play_cmd = r#"{"type":"play","camera_id":7,"quality":"grid"}"#;
        ws1.send(TungsteniteMsg::Text(play_cmd.into())).await.unwrap();
        ws2.send(TungsteniteMsg::Text(play_cmd.into())).await.unwrap();

        // Wait until ws1 receives a binary frame and verify header + payload.
        let mut got_frame_1 = false;
        for _ in 0..15 {
            if let Some(Ok(TungsteniteMsg::Binary(bytes))) = ws1.next().await {
                assert_eq!(&bytes[..8], &7u64.to_be_bytes());
                assert_eq!(bytes[8], 0);
                assert_eq!(&bytes[9..], &[0xFF, 0xD8, 0x11, 0x22, 0xFF, 0xD9]);
                got_frame_1 = true;
                break;
            }
        }
        assert!(got_frame_1, "ws1 should receive binary JPEG frame");
        assert_eq!(factory.open_calls.load(Ordering::SeqCst), 1);

        // ws1 sends stop -> ws1 gets stopped status, ws2 keeps receiving frames!
        ws1.send(TungsteniteMsg::Text(
            r#"{"type":"stop","camera_id":7,"quality":"grid"}"#.into(),
        ))
        .await
        .unwrap();

        let mut ws1_stopped = false;
        for _ in 0..15 {
            if let Some(Ok(TungsteniteMsg::Text(txt))) = ws1.next().await
                && txt.contains("\"stopped\"")
            {
                ws1_stopped = true;
                break;
            }
        }
        assert!(ws1_stopped, "ws1 should receive stopped status");

        let mut ws2_still_streaming = false;
        for _ in 0..15 {
            if let Some(Ok(TungsteniteMsg::Binary(bytes))) = ws2.next().await {
                assert_eq!(&bytes[..8], &7u64.to_be_bytes());
                ws2_still_streaming = true;
                break;
            }
        }
        assert!(ws2_still_streaming, "ws2 should continue streaming after ws1 stopped");

        // ws2 sends stop_all -> receives stopped status.
        ws2.send(TungsteniteMsg::Text(r#"{"type":"stop_all"}"#.into()))
            .await
            .unwrap();
        let mut ws2_stopped = false;
        for _ in 0..15 {
            if let Some(Ok(TungsteniteMsg::Text(txt))) = ws2.next().await
                && txt.contains("\"stopped\"")
            {
                ws2_stopped = true;
                break;
            }
        }
        assert!(ws2_stopped, "ws2 should receive stopped status on stop_all");
    }

    #[tokio::test]
    async fn test_ws_stream_allows_unauthenticated_when_auth_disabled() {
        let (state, _) = build_test_state(false).await;
        let app = create_router(state);
        let mut ws = connect_in_memory_ws(app, "/api/v1/stream/ws").await;
        ws.send(TungsteniteMsg::Text(
            r#"{"type":"play","camera_id":7,"quality":"hd"}"#.into(),
        ))
        .await
        .unwrap();

        let mut got_hd_frame = false;
        for _ in 0..15 {
            if let Some(Ok(TungsteniteMsg::Binary(bytes))) = ws.next().await {
                assert_eq!(&bytes[..8], &7u64.to_be_bytes());
                assert_eq!(bytes[8], 1);
                got_hd_frame = true;
                break;
            }
        }
        assert!(got_hd_frame, "should stream hd binary frames when auth is disabled");
    }

    #[tokio::test]
    async fn test_ws_stream_emits_error_status_when_rtsp_lookup_fails_without_secret_leak() {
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
            },
            store,
        ));
        repo.add_camera(CameraData {
            id: 9,
            name: "No RTSP Cam".to_string(),
            address: "192.168.1.99".to_string(),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Rtsp,
            rtsp_uri: None,
            multi_channel_detection: false,
            device_info: None,
            onvif_client: Arc::new(DummyOnvifClient {
                conn: CameraConnectionData {
                    uri: "http://192.168.1.99/onvif/device_service".to_string(),
                    username: "secret_ws_user".to_string(),
                    password: "secret_ws_pass".to_string(),
                },
                fail_rtsp_lookup: true,
            }),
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
        })
        .await
        .unwrap();

        let factory = Arc::new(MockFrameSourceFactory::new());
        let stream_manager = Arc::new(StreamManager::with_factory(
            repo.clone(),
            StreamingConfig::default(),
            factory,
            Duration::from_millis(80),
        ));
        let detector: Arc<Mutex<dyn ObjectDetector>> = Arc::new(Mutex::new(DummyDetector));
        let auth_service = Arc::new(AuthService::new(AuthConfig {
            enabled: false,
            username: "admin".to_string(),
            password: "admin".to_string(),
            jwt_secret: "test-jwt-secret".to_string(),
            token_expiration_hours: 1,
        }));
        let state = AppState {
            auth_service,
            camera_service: Arc::new(CameraService::with_stream_manager(
                repo.clone(),
                stream_manager.clone(),
            )),
            media_service: Arc::new(MediaService::new(repo.clone(), detector)),
            config_service: Arc::new(ConfigService::new(repo)),
            stream_manager,
        };

        let app = create_router(state);
        let mut ws = connect_in_memory_ws(app, "/api/v1/stream/ws").await;
        ws.send(TungsteniteMsg::Text(
            r#"{"type":"play","camera_id":9,"quality":"grid"}"#.into(),
        ))
        .await
        .unwrap();

        let mut received_error = false;
        for _ in 0..10 {
            if let Some(Ok(TungsteniteMsg::Text(txt))) = ws.next().await {
                let json: serde_json::Value = serde_json::from_str(&txt).unwrap();
                if json["type"] == "status" && json["state"] == "error" {
                    assert_eq!(json["camera_id"], 9);
                    let msg = json["message"].as_str().unwrap_or_default();
                    assert!(
                        msg.contains("No RTSP stream available"),
                        "unexpected message: {msg}"
                    );
                    assert!(!msg.contains("secret_ws_user"));
                    assert!(!msg.contains("secret_ws_pass"));
                    received_error = true;
                    break;
                }
            }
        }
        assert!(received_error, "expected JSON status error event");
    }

    #[tokio::test]
    async fn test_mjpeg_stream_rejects_unauthenticated_request_when_auth_enabled() {
        let (state, _) = build_test_state(true).await;
        let app = create_router(state);

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/cameras/7/stream")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn test_mjpeg_stream_rejects_invalid_quality_with_400() {
        let (state, _) = build_test_state(false).await;
        let app = create_router(state);

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/cameras/7/stream?quality=ultra")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn test_mjpeg_stream_returns_404_for_unknown_camera() {
        use http_body_util::BodyExt;

        let (state, _) = build_test_state(false).await;
        let app = create_router(state);

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/cameras/999/stream?quality=grid")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        let body_bytes = response.into_body().collect().await.unwrap().to_bytes();
        let err: crate::dto::GenericMessageResponse = serde_json::from_slice(&body_bytes).unwrap();
        assert!(!err.success);
        assert!(err.message.contains("999"));
    }

    #[test]
    fn test_openapi_includes_mjpeg_stream_endpoint() {
        use utoipa::OpenApi;

        let spec = crate::ApiDoc::openapi();
        let path_item = spec
            .paths
            .paths
            .get("/api/v1/cameras/{id}/stream")
            .expect("OpenAPI spec should document /api/v1/cameras/{id}/stream");
        let get_op = path_item
            .get
            .as_ref()
            .expect("GET operation should be documented");
        assert!(get_op.responses.responses.contains_key("200"));
        assert!(get_op.responses.responses.contains_key("400"));
        assert!(get_op.responses.responses.contains_key("401"));
        assert!(get_op.responses.responses.contains_key("404"));
    }

    #[tokio::test]
    async fn test_mjpeg_stream_delivers_multipart_jpeg_with_token_query() {
        use http_body_util::BodyExt;

        let (state, _) = build_test_state(true).await;
        let token = state
            .auth_service
            .login(&app_services::LoginRequest {
                username: "admin".to_string(),
                password: "admin".to_string(),
            })
            .unwrap()
            .token;
        let app = create_router(state);

        let response = app
            .oneshot(
                Request::builder()
                    .uri(format!("/api/v1/cameras/7/stream?token={token}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok()),
            Some("multipart/x-mixed-replace; boundary=frame")
        );
        assert_eq!(
            response
                .headers()
                .get(axum::http::header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok()),
            Some("no-store")
        );

        let mut body = response.into_body();
        let mut collected = Vec::new();
        let expected_header = b"--frame\r\nContent-Type: image/jpeg\r\nContent-Length: 6\r\n\r\n";
        let expected_jpeg = [0xFF, 0xD8, 0x11, 0x22, 0xFF, 0xD9];

        let read_res = tokio::time::timeout(Duration::from_secs(2), async {
            while let Some(frame_res) = body.frame().await {
                if let Ok(frame) = frame_res
                    && let Some(data) = frame.data_ref()
                {
                    collected.extend_from_slice(data);
                    if collected
                        .windows(expected_header.len())
                        .any(|w| w == expected_header)
                        && collected
                            .windows(expected_jpeg.len())
                            .any(|w| w == expected_jpeg)
                    {
                        break;
                    }
                }
            }
        })
        .await;

        assert!(read_res.is_ok(), "timed out waiting for MJPEG frame");
        assert!(
            collected
                .windows(expected_header.len())
                .any(|w| w == expected_header),
            "expected multipart boundary header in MJPEG body"
        );
        assert!(
            collected
                .windows(expected_jpeg.len())
                .any(|w| w == expected_jpeg),
            "expected JPEG payload in MJPEG body"
        );
    }

    #[tokio::test]
    async fn test_mjpeg_stream_shares_stream_manager_fanout_with_ws() {
        use http_body_util::BodyExt;

        let (state, factory) = build_test_state(false).await;
        let app = create_router(state);

        let mut ws = connect_in_memory_ws(app.clone(), "/api/v1/stream/ws").await;
        ws.send(TungsteniteMsg::Text(
            r#"{"type":"play","camera_id":7,"quality":"grid"}"#.into(),
        ))
        .await
        .unwrap();

        let mut ws_got_frame = false;
        for _ in 0..15 {
            if let Some(Ok(TungsteniteMsg::Binary(bytes))) = ws.next().await {
                assert_eq!(&bytes[..8], &7u64.to_be_bytes());
                assert_eq!(bytes[8], 0);
                ws_got_frame = true;
                break;
            }
        }
        assert!(ws_got_frame, "WS client should receive frame");

        let response = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/cameras/7/stream?quality=grid")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);

        let mut body = response.into_body();
        let expected_jpeg = [0xFF, 0xD8, 0x11, 0x22, 0xFF, 0xD9];
        let mut collected = Vec::new();
        let read_res = tokio::time::timeout(Duration::from_secs(2), async {
            while let Some(frame_res) = body.frame().await {
                if let Ok(frame) = frame_res
                    && let Some(data) = frame.data_ref()
                {
                    collected.extend_from_slice(data);
                    if collected
                        .windows(expected_jpeg.len())
                        .any(|w| w == expected_jpeg)
                    {
                        break;
                    }
                }
            }
        })
        .await;

        assert!(read_res.is_ok(), "timed out waiting for MJPEG fan-out frame");
        assert_eq!(
            factory.open_calls.load(Ordering::SeqCst),
            1,
            "WS and MJPEG clients must share a single FrameSource"
        );
    }
}
