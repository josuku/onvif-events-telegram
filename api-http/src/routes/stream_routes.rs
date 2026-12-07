use crate::{
    dto::{
        GenericMessageResponse, StreamQuery, WsClientCommand, WsDetectedObject, WsServerEvent,
    },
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
    sync::{broadcast::error::RecvError, mpsc, watch},
    task::JoinHandle,
};
use tracing::{debug, warn};

const WS_OUTBOUND_CAPACITY: usize = 64;

struct ActiveStreamSession {
    task: JoinHandle<()>,
    yolo_tx: watch::Sender<bool>,
}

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

    let mut active_streams: HashMap<StreamKey, ActiveStreamSession> = HashMap::new();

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

    for (_, session) in active_streams.drain() {
        session.task.abort();
    }
    writer_task.abort();
}

async fn handle_text_command(
    text: &str,
    state: &AppState,
    outbound_tx: &mpsc::Sender<Message>,
    active_streams: &mut HashMap<StreamKey, ActiveStreamSession>,
) {
    let cmd: WsClientCommand = match serde_json::from_str(text) {
        Ok(c) => c,
        Err(err) => {
            warn!("Invalid WebSocket command JSON: {}", err);
            return;
        }
    };

    match cmd {
        WsClientCommand::Play {
            camera_id,
            quality,
            yolo,
        } => {
            let key = StreamKey { camera_id, quality };
            if let Some(existing) = active_streams.get(&key)
                && !existing.task.is_finished()
            {
                let _ = existing.yolo_tx.send(yolo);
                return;
            }

            match state.stream_manager.subscribe(camera_id, quality).await {
                Ok(mut sub) => {
                    let tx = outbound_tx.clone();
                    let state_clone = state.clone();
                    let (yolo_tx, mut yolo_rx) = watch::channel(yolo);
                    let interval_dur = state.stream_manager.live_yolo_interval();

                    let task = tokio::spawn(async move {
                        let initial = sub.status.borrow().clone();
                        send_status_event(&tx, initial).await;

                        let mut yolo_enabled = *yolo_rx.borrow();
                        let mut yolo_interval = tokio::time::interval(interval_dur);
                        yolo_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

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
                                res = yolo_rx.changed() => {
                                    if res.is_err() {
                                        break;
                                    }
                                    let next_enabled = *yolo_rx.borrow();
                                    if next_enabled && !yolo_enabled {
                                        // Re-arm interval so enabling Live YOLO runs immediately on the next tick.
                                        yolo_interval = tokio::time::interval(interval_dur);
                                        yolo_interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                                    }
                                    yolo_enabled = next_enabled;
                                }
                                _ = yolo_interval.tick(), if yolo_enabled => {
                                    let Some(frame) = state_clone.stream_manager.latest_frame(key).await else {
                                        continue;
                                    };
                                    let Some(objects) = state_clone.media_service.try_detect_frame(&frame).await else {
                                        continue;
                                    };
                                    let (frame_width, frame_height) =
                                        parse_jpeg_dimensions(&frame).unwrap_or((0, 0));
                                    let event = WsServerEvent::Detections {
                                        camera_id,
                                        quality,
                                        frame_width,
                                        frame_height,
                                        objects: objects.into_iter().map(WsDetectedObject::from).collect(),
                                    };
                                    send_ws_event(&tx, event).await;
                                }
                            }
                        }
                    });
                    active_streams.insert(key, ActiveStreamSession { task, yolo_tx });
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
            if let Some(session) = active_streams.remove(&key) {
                stop_session_stream(key, session, outbound_tx).await;
            }
        }
        WsClientCommand::StopAll => {
            for (key, session) in active_streams.drain() {
                stop_session_stream(key, session, outbound_tx).await;
            }
        }
        WsClientCommand::SetYolo {
            camera_id,
            quality,
            enabled,
        } => {
            let key = StreamKey { camera_id, quality };
            if let Some(session) = active_streams.get(&key)
                && !session.task.is_finished()
            {
                let _ = session.yolo_tx.send(enabled);
            }
        }
    }
}

async fn stop_session_stream(
    key: StreamKey,
    session: ActiveStreamSession,
    outbound_tx: &mpsc::Sender<Message>,
) {
    session.task.abort();
    let _ = session.task.await;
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

async fn send_status_event(outbound_tx: &mpsc::Sender<Message>, event: StreamStatusEvent) {
    send_ws_event(outbound_tx, event.into()).await;
}

async fn send_ws_event(outbound_tx: &mpsc::Sender<Message>, payload: WsServerEvent) {
    if let Ok(json) = serde_json::to_string(&payload) {
        let _ = outbound_tx.send(Message::Text(json.into())).await;
    }
}

/// Extracts `(width, height)` from a JPEG SOF marker without decoding pixel data.
pub fn parse_jpeg_dimensions(jpeg: &[u8]) -> Option<(u32, u32)> {
    if jpeg.len() < 4 || jpeg[0] != 0xFF || jpeg[1] != 0xD8 {
        return None;
    }

    let mut pos = 2;
    while pos + 1 < jpeg.len() {
        while pos < jpeg.len() && jpeg[pos] != 0xFF {
            pos += 1;
        }
        while pos < jpeg.len() && jpeg[pos] == 0xFF {
            pos += 1;
        }
        if pos >= jpeg.len() {
            break;
        }

        let marker = jpeg[pos];
        pos += 1;

        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if marker == 0x00 || marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }

        if pos + 2 > jpeg.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([jpeg[pos], jpeg[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > jpeg.len() {
            break;
        }

        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof && seg_len >= 7 {
            let height = u16::from_be_bytes([jpeg[pos + 3], jpeg[pos + 4]]) as u32;
            let width = u16::from_be_bytes([jpeg[pos + 5], jpeg[pos + 6]]) as u32;
            return Some((width, height));
        }

        pos += seg_len;
    }

    None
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
        let event_service = Arc::new(app_services::EventService::new(
            store.clone(),
            std::env::temp_dir().join("oet_stream_test_snapshots"),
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
            id: 7,
            name: "Yard".to_string(),
            address: "192.168.1.77".to_string(),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Rtsp,
            rtsp_uri: Some("rtsp://192.168.1.77:554/stream1".to_string()),
            multi_channel_detection: false,
            timelapse_enabled: true,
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
                event_subscription_failures: 0,
                api_snapshot_failures: 0,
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

        let media_service = Arc::new(MediaService::new(repo.clone(), detector));
        let timelapse_service = Arc::new(app_services::TimelapseService::new(
            repo.clone(),
            media_service.clone(),
            std::env::temp_dir().join("oet_http_stream_test_tl"),
        ));

        let state = AppState {
            auth_service,
            camera_service: Arc::new(CameraService::new(repo.clone())),
            media_service,
            config_service: Arc::new(ConfigService::new(repo)),
            stream_manager,
            event_service,
            timelapse_service,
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
        let event_service = Arc::new(app_services::EventService::new(
            store.clone(),
            std::env::temp_dir().join("oet_stream_test_snapshots"),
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
            id: 9,
            name: "No RTSP Cam".to_string(),
            address: "192.168.1.99".to_string(),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Rtsp,
            rtsp_uri: None,
            multi_channel_detection: false,
            timelapse_enabled: true,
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
                event_subscription_failures: 0,
                api_snapshot_failures: 0,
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
        let media_service = Arc::new(MediaService::new(repo.clone(), detector));
        let timelapse_service = Arc::new(app_services::TimelapseService::new(
            repo.clone(),
            media_service.clone(),
            std::env::temp_dir().join("oet_http_stream_test_tl2"),
        ));
        let state = AppState {
            auth_service,
            camera_service: Arc::new(CameraService::with_stream_manager(
                repo.clone(),
                stream_manager.clone(),
            )),
            media_service,
            config_service: Arc::new(ConfigService::new(repo)),
            stream_manager,
            event_service,
            timelapse_service,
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

    fn minimal_jpeg_with_dimensions(width: u16, height: u16) -> Bytes {
        let mut bytes = vec![
            0xFF, 0xD8, // SOI
            0xFF, 0xC0, // SOF0
            0x00, 0x11, // length = 17
            0x08, // precision = 8
        ];
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&[
            0x03, // components
            0x01, 0x11, 0x00, // Y
            0x02, 0x11, 0x01, // Cb
            0x03, 0x11, 0x01, // Cr
            0xFF, 0xD9, // EOI
        ]);
        Bytes::from(bytes)
    }

    struct CustomFrameFactory {
        frame: Bytes,
    }

    #[async_trait]
    impl FrameSourceFactory for CustomFrameFactory {
        async fn open(&self, _: &str, _: &StreamProfileConfig) -> anyhow::Result<FrameSource> {
            let (tx, rx) = mpsc::channel(8);
            let frame = self.frame.clone();
            tokio::spawn(async move {
                loop {
                    if tx.send(Ok(frame.clone())).await.is_err() {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            });
            Ok(FrameSource {
                frames: rx,
                _guard: None,
            })
        }
    }

    struct MockYoloDetector {
        calls: Arc<AtomicUsize>,
        objects: Vec<Object>,
    }

    impl ObjectDetector for MockYoloDetector {
        fn detect(&mut self, _: &[u8], _: f32, _: &[ObjectClass]) -> anyhow::Result<Vec<Object>> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            Ok(self.objects.clone())
        }
    }

    async fn build_yolo_test_state(
        detector: Arc<Mutex<dyn ObjectDetector>>,
        bot_config: BotConfig,
        streaming_config: StreamingConfig,
        frame: Bytes,
    ) -> AppState {
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let event_service = Arc::new(app_services::EventService::new(
            store.clone(),
            std::env::temp_dir().join("oet_stream_test_snapshots"),
        ));
        let repo = Arc::new(MemoryRepository::new(bot_config, store));
        repo.add_camera(CameraData {
            id: 7,
            name: "Yard".to_string(),
            address: "192.168.1.77".to_string(),
            snapshot_uri: None,
            snapshot_method: SnapshotMethod::Rtsp,
            rtsp_uri: Some("rtsp://192.168.1.77:554/stream1".to_string()),
            multi_channel_detection: false,
            timelapse_enabled: true,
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
                event_subscription_failures: 0,
                api_snapshot_failures: 0,
            },
        })
        .await
        .unwrap();

        let factory = Arc::new(CustomFrameFactory { frame });
        let stream_manager = Arc::new(StreamManager::with_factory(
            repo.clone(),
            streaming_config,
            factory,
            Duration::from_millis(80),
        ));
        let auth_service = Arc::new(AuthService::new(AuthConfig {
            enabled: false,
            username: "admin".to_string(),
            password: "admin".to_string(),
            jwt_secret: "test-jwt-secret".to_string(),
            token_expiration_hours: 1,
        }));

        let media_service = Arc::new(MediaService::new(repo.clone(), detector));
        let timelapse_service = Arc::new(app_services::TimelapseService::new(
            repo.clone(),
            media_service.clone(),
            std::env::temp_dir().join("oet_http_stream_test_tl3"),
        ));

        AppState {
            auth_service,
            camera_service: Arc::new(CameraService::new(repo.clone())),
            media_service,
            config_service: Arc::new(ConfigService::new(repo)),
            stream_manager,
            event_service,
            timelapse_service,
        }
    }

    #[test]
    fn test_parse_jpeg_dimensions() {
        let jpeg = minimal_jpeg_with_dimensions(1280, 720);
        assert_eq!(parse_jpeg_dimensions(&jpeg), Some((1280, 720)));
        assert_eq!(parse_jpeg_dimensions(&[0x00, 0x01, 0x02]), None);
    }

    #[tokio::test]
    async fn test_ws_live_yolo_detections_filtering_and_schema() {
        use app_core::domain::object::BoundingBox;

        let calls = Arc::new(AtomicUsize::new(0));
        let detector: Arc<Mutex<dyn ObjectDetector>> = Arc::new(Mutex::new(MockYoloDetector {
            calls: calls.clone(),
            objects: vec![
                Object {
                    class: ObjectClass::Person,
                    confidence: 0.91,
                    bbox: BoundingBox {
                        x1: 10.0,
                        y1: 20.0,
                        x2: 110.0,
                        y2: 220.0,
                    },
                },
                Object {
                    class: ObjectClass::Car,
                    confidence: 0.85,
                    bbox: BoundingBox {
                        x1: 0.0,
                        y1: 0.0,
                        x2: 50.0,
                        y2: 50.0,
                    },
                },
                Object {
                    class: ObjectClass::Person,
                    confidence: 0.30,
                    bbox: BoundingBox {
                        x1: 5.0,
                        y1: 5.0,
                        x2: 15.0,
                        y2: 15.0,
                    },
                },
            ],
        }));

        let bot_config = BotConfig {
            polling_seconds: 1,
            between_seconds: 600,
            send_errors: false,
            auto_renewal: false,
            recording_clip: 10,
            detector: DetectorConfig {
                enable: true,
                min_confidence: 0.60,
                types: vec![ObjectClass::Person],
            },
            manual_detection: Default::default(),
            events: Default::default(),
            timelapse: Default::default(),
        };

        let state = build_yolo_test_state(
            detector,
            bot_config,
            StreamingConfig::default(),
            minimal_jpeg_with_dimensions(1280, 720),
        )
        .await;
        let app = create_router(state);
        let mut ws = connect_in_memory_ws(app, "/api/v1/stream/ws").await;

        ws.send(TungsteniteMsg::Text(
            r#"{"type":"play","camera_id":7,"quality":"hd","yolo":false}"#.into(),
        ))
        .await
        .unwrap();

        // Wait for at least one binary frame while YOLO is OFF, ensuring no detections arrive.
        let mut saw_frame = false;
        for _ in 0..15 {
            match ws.next().await {
                Some(Ok(TungsteniteMsg::Binary(_))) => {
                    saw_frame = true;
                    break;
                }
                Some(Ok(TungsteniteMsg::Text(txt))) => {
                    let val: serde_json::Value = serde_json::from_str(&txt).unwrap();
                    assert_ne!(val["type"], "detections", "YOLO should be OFF initially");
                }
                _ => break,
            }
        }
        assert!(saw_frame, "expected binary frame before enabling YOLO");
        assert_eq!(calls.load(Ordering::SeqCst), 0);

        // Enable Live YOLO via set_yolo
        ws.send(TungsteniteMsg::Text(
            r#"{"type":"set_yolo","camera_id":7,"quality":"hd","enabled":true}"#.into(),
        ))
        .await
        .unwrap();

        let detection_json = tokio::time::timeout(Duration::from_secs(2), async {
            while let Some(Ok(msg)) = ws.next().await {
                if let TungsteniteMsg::Text(txt) = msg {
                    let val: serde_json::Value = serde_json::from_str(&txt).unwrap();
                    if val["type"] == "detections" {
                        return Some(val);
                    }
                }
            }
            None
        })
        .await
        .expect("timed out waiting for detections event")
        .expect("stream closed before detections event");

        assert_eq!(detection_json["camera_id"], 7);
        assert_eq!(detection_json["quality"], "hd");
        assert_eq!(detection_json["frame_width"], 1280);
        assert_eq!(detection_json["frame_height"], 720);
        let objects = detection_json["objects"].as_array().unwrap();
        assert_eq!(objects.len(), 1);
        assert_eq!(objects[0]["label"], "person");
        assert!((objects[0]["confidence"].as_f64().unwrap() - 0.91).abs() < 1e-4);
        assert_eq!(objects[0]["bbox"], serde_json::json!([10.0, 20.0, 110.0, 220.0]));
    }

    #[tokio::test]
    async fn test_ws_live_yolo_enforces_minimum_500ms_interval() {
        let calls = Arc::new(AtomicUsize::new(0));
        let detector: Arc<Mutex<dyn ObjectDetector>> = Arc::new(Mutex::new(MockYoloDetector {
            calls: calls.clone(),
            objects: vec![],
        }));

        let bot_config = BotConfig {
            polling_seconds: 1,
            between_seconds: 600,
            send_errors: false,
            auto_renewal: false,
            recording_clip: 10,
            detector: DetectorConfig {
                enable: true,
                min_confidence: 0.5,
                types: vec![ObjectClass::Person],
            },
            manual_detection: Default::default(),
            events: Default::default(),
            timelapse: Default::default(),
        };

        let streaming_config = StreamingConfig {
            live_yolo_interval_ms: 50,
            ..StreamingConfig::default()
        };

        let state = build_yolo_test_state(
            detector,
            bot_config,
            streaming_config,
            minimal_jpeg_with_dimensions(640, 360),
        )
        .await;
        let app = create_router(state);
        let mut ws = connect_in_memory_ws(app, "/api/v1/stream/ws").await;

        ws.send(TungsteniteMsg::Text(
            r#"{"type":"play","camera_id":7,"quality":"grid","yolo":true}"#.into(),
        ))
        .await
        .unwrap();

        let _ = tokio::time::timeout(Duration::from_millis(650), async {
            while let Some(Ok(_)) = ws.next().await {}
        })
        .await;

        let count = calls.load(Ordering::SeqCst);
        assert!(
            count <= 2,
            "500ms floor must limit calls over 650ms to at most 2, got {count}"
        );
    }

    #[tokio::test]
    async fn test_ws_live_yolo_skips_immediately_when_detector_mutex_held() {
        let calls = Arc::new(AtomicUsize::new(0));
        let detector: Arc<Mutex<dyn ObjectDetector>> = Arc::new(Mutex::new(MockYoloDetector {
            calls: calls.clone(),
            objects: vec![],
        }));

        let bot_config = BotConfig {
            polling_seconds: 1,
            between_seconds: 600,
            send_errors: false,
            auto_renewal: false,
            recording_clip: 10,
            detector: DetectorConfig {
                enable: true,
                min_confidence: 0.5,
                types: vec![ObjectClass::Person],
            },
            manual_detection: Default::default(),
            events: Default::default(),
            timelapse: Default::default(),
        };

        let state = build_yolo_test_state(
            detector.clone(),
            bot_config,
            StreamingConfig {
                live_yolo_interval_ms: 500,
                ..StreamingConfig::default()
            },
            minimal_jpeg_with_dimensions(640, 360),
        )
        .await;

        // Hold the ObjectDetector mutex externally (simulating ONVIF alert classification).
        let _external_guard = detector.lock().await;

        let app = create_router(state);
        let mut ws = connect_in_memory_ws(app, "/api/v1/stream/ws").await;

        ws.send(TungsteniteMsg::Text(
            r#"{"type":"play","camera_id":7,"quality":"grid","yolo":true}"#.into(),
        ))
        .await
        .unwrap();

        let mut frame_count = 0usize;
        let _ = tokio::time::timeout(Duration::from_millis(650), async {
            while let Some(Ok(msg)) = ws.next().await {
                match msg {
                    TungsteniteMsg::Binary(_) => frame_count += 1,
                    TungsteniteMsg::Text(txt) => {
                        let val: serde_json::Value = serde_json::from_str(&txt).unwrap();
                        assert_ne!(
                            val["type"], "detections",
                            "no detections should be emitted while detector mutex is held"
                        );
                    }
                    _ => {}
                }
            }
        })
        .await;

        assert!(frame_count > 0, "video frames must continue flowing");
        assert_eq!(
            calls.load(Ordering::SeqCst),
            0,
            "detector must be skipped via try_lock without blocking"
        );
    }

    #[tokio::test]
    async fn test_ws_stream_stop_then_play_switches_quality_without_concurrent_rtsp_overlap() {
        struct SessionDropGuard(Arc<AtomicUsize>);
        impl Drop for SessionDropGuard {
            fn drop(&mut self) {
                self.0.fetch_sub(1, Ordering::SeqCst);
            }
        }

        struct SingleSessionFactory {
            active_sessions: Arc<AtomicUsize>,
            max_seen_sessions: Arc<AtomicUsize>,
        }

        #[async_trait]
        impl FrameSourceFactory for SingleSessionFactory {
            async fn open(&self, _: &str, _: &StreamProfileConfig) -> anyhow::Result<FrameSource> {
                let current = self.active_sessions.fetch_add(1, Ordering::SeqCst) + 1;
                self.max_seen_sessions.fetch_max(current, Ordering::SeqCst);
                if current > 1 {
                    self.active_sessions.fetch_sub(1, Ordering::SeqCst);
                    anyhow::bail!(
                        "ffmpeg exited with status exit code: 0xffffffff: Error opening input: Operation not permitted"
                    );
                }

                let (tx, rx) = mpsc::channel(8);
                tokio::spawn(async move {
                    let frame = Bytes::from_static(&[0xFF, 0xD8, 0x11, 0x22, 0xFF, 0xD9]);
                    loop {
                        if tx.send(Ok(frame.clone())).await.is_err() {
                            break;
                        }
                        tokio::time::sleep(Duration::from_millis(10)).await;
                    }
                });

                Ok(FrameSource {
                    frames: rx,
                    _guard: Some(Box::new(SessionDropGuard(self.active_sessions.clone()))),
                })
            }
        }

        let (mut state, _) = build_test_state(false).await;
        let active_sessions = Arc::new(AtomicUsize::new(0));
        let max_seen_sessions = Arc::new(AtomicUsize::new(0));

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
            timelapse_enabled: true,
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
                event_subscription_failures: 0,
                api_snapshot_failures: 0,
            },
        })
        .await
        .unwrap();

        state.stream_manager = Arc::new(StreamManager::with_factory(
            repo,
            StreamingConfig::default(),
            Arc::new(SingleSessionFactory {
                active_sessions: active_sessions.clone(),
                max_seen_sessions: max_seen_sessions.clone(),
            }),
            Duration::from_secs(5),
        ));

        let app = create_router(state);
        let mut ws = connect_in_memory_ws(app, "/api/v1/stream/ws").await;

        ws.send(TungsteniteMsg::Text(
            r#"{"type":"play","camera_id":7,"quality":"grid"}"#.into(),
        ))
        .await
        .unwrap();

        let mut got_grid_frame = false;
        for _ in 0..15 {
            if let Some(Ok(TungsteniteMsg::Binary(bytes))) = ws.next().await
                && bytes[8] == 0
            {
                got_grid_frame = true;
                break;
            }
        }
        assert!(got_grid_frame, "should receive grid frame first");

        ws.send(TungsteniteMsg::Text(
            r#"{"type":"stop","camera_id":7,"quality":"grid"}"#.into(),
        ))
        .await
        .unwrap();
        ws.send(TungsteniteMsg::Text(
            r#"{"type":"play","camera_id":7,"quality":"hd"}"#.into(),
        ))
        .await
        .unwrap();

        let mut got_hd_frame = false;
        for _ in 0..30 {
            match ws.next().await {
                Some(Ok(TungsteniteMsg::Binary(bytes))) if bytes[8] == 1 => {
                    got_hd_frame = true;
                    break;
                }
                Some(Ok(TungsteniteMsg::Text(txt))) if txt.contains("\"error\"") => {
                    panic!("unexpected error status during non-overlapping quality switch: {txt}");
                }
                _ => {}
            }
        }
        assert!(got_hd_frame, "should receive hd frame without overlap");
        assert_eq!(max_seen_sessions.load(Ordering::SeqCst), 1);
    }
}
