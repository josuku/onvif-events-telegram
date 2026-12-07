use app_core::{
    domain::{
        camera::{CameraData, SnapshotMethod},
        object::{object_classes_to_string, ObjectClass},
    },
    helpers::network::is_reachable,
    make_caption,
    traits::{
        api_camera_client::ApiCameraClient, command_processor::CommandProcessor,
        command_processor::DownloadRecordingError, discovery_client::OnvifRsDiscoveryClient,
        notifier::Notifier,
    },
    CameraId, ChatId, MessageId,
};
use app_services::{CameraService, ConfigService, MediaService, TimelapseService};
use async_trait::async_trait;
use chrono::{DateTime, Duration, Local, NaiveDate, Utc};
use onvif::onvif_rs_discovery_client::OnvifDiscoveryClient;
use repository::memory_repository::MemoryRepository;
use std::sync::Arc;
use tracing::{error, info};

pub struct AppCommandProcessor {
    repository: Arc<MemoryRepository>,
    notifier: Arc<dyn Notifier>,
    pub camera_service: Arc<CameraService>,
    pub media_service: Arc<MediaService>,
    pub config_service: Arc<ConfigService>,
    pub timelapse_service: Arc<TimelapseService>,
}

impl AppCommandProcessor {
    pub fn new(
        repository: Arc<MemoryRepository>,
        notifier: Arc<dyn Notifier>,
        camera_service: Arc<CameraService>,
        media_service: Arc<MediaService>,
        config_service: Arc<ConfigService>,
        timelapse_service: Arc<TimelapseService>,
    ) -> Self {
        Self {
            repository,
            notifier,
            camera_service,
            media_service,
            config_service,
            timelapse_service,
        }
    }

    async fn send_error(&self, error: &str, chat_id: ChatId) {
        error!("{}", error);
        let _ = self
            .notifier
            .send_text_message(format!("❌ {}", error), vec![chat_id])
            .await;
    }

    async fn send_success(&self, message: &str, chat_id: ChatId) {
        info!("{}", message);
        let _ = self
            .notifier
            .send_text_message(format!("✅ {}", message), vec![chat_id])
            .await;
    }

    async fn get_snapshot_of_camera_id(&self, chat_id: ChatId, camera_id: CameraId) {
        let media_service = self.media_service.clone();
        let camera_service = self.camera_service.clone();
        let notifier = self.notifier.clone();

        tokio::spawn(async move {
            let camera = match camera_service.get_camera(camera_id).await {
                Ok(camera) => camera,
                Err(err) => {
                    let error = format!("❌ cannot find camera with id:{}", camera_id);
                    error!("{}. {}", error, err);
                    notifier
                        .send_text_message(error.clone(), vec![chat_id])
                        .await;
                    tracing::error!(error);
                    return;
                }
            };

            let snapshot = match media_service.get_snapshot(camera_id).await {
                Ok(snapshot) => snapshot,
                Err(err) => {
                    let error = format!(
                        "❌ error getting snapshot from camera:{:?} err:{}",
                        camera.name, err
                    );
                    notifier
                        .send_text_message(error.clone(), vec![chat_id])
                        .await;
                    tracing::error!(error);
                    return;
                }
            };

            _ = notifier
                .send_picture_message(
                    &make_caption(
                        "Snapshot",
                        &camera.name,
                        &camera.id,
                        &chrono::Utc::now(),
                        None,
                        &Vec::new(),
                    ),
                    snapshot.clone(),
                    chat_id,
                    camera_id,
                    &chrono::Utc::now(),
                )
                .await;
        });
    }

    async fn get_api_camera_client(
        &self,
        camera_id: CameraId,
        chat_id: ChatId,
    ) -> Option<(CameraData, Arc<dyn ApiCameraClient>)> {
        match self.media_service.get_api_camera_client(camera_id).await {
            Ok(res) => Some(res),
            Err(err) => {
                self.send_error(&err.to_string(), chat_id).await;
                None
            }
        }
    }

    async fn resolve_clip_duration(&self, clip_seconds: Option<Duration>) -> Duration {
        match clip_seconds {
            Some(d) => d,
            None => {
                let config = self.repository.get_config().await;
                Duration::seconds(config.recording_clip as i64)
            }
        }
    }

    async fn detect_of_camera_id(&self, chat_id: ChatId, camera_id: CameraId) {
        let media_service = self.media_service.clone();
        let notifier = self.notifier.clone();

        tokio::spawn(async move {
            match media_service.detect_objects(camera_id).await {
                Ok(outcome) => {
                    let caption = if outcome.objects.is_empty() {
                        format!(
                            "MANUAL DETECTION\nCamera: {} (id:{})\nTime: {}\nNo objects detected",
                            outcome.camera_name,
                            outcome.camera_id,
                            chrono::Local::now().format("%Y-%m-%d %H:%M:%S %:z")
                        )
                    } else {
                        make_caption(
                            "Manual Detection",
                            &outcome.camera_name,
                            &outcome.camera_id,
                            &chrono::Utc::now(),
                            None,
                            &outcome.objects,
                        )
                    };

                    let _ = notifier
                        .send_picture_message(
                            &caption,
                            outcome.snapshot,
                            chat_id,
                            camera_id,
                            &chrono::Utc::now(),
                        )
                        .await;
                }
                Err(err) => {
                    let error = format!("❌ error during detection for camera: {}", camera_id);
                    error!("{}. {}", error, err);
                    notifier
                        .send_text_message(error.clone(), vec![chat_id])
                        .await;
                    tracing::error!(error);
                }
            };
        });
    }
}

#[async_trait]
impl CommandProcessor for AppCommandProcessor {
    async fn help_cmd(&self, chat_id: ChatId, help_text: &str) -> anyhow::Result<()> {
        info!("command Help - chat_id:{}", chat_id);
        self.notifier
            .send_text_message(help_text.to_owned(), vec![chat_id])
            .await;
        Ok(())
    }

    async fn get_cameras_cmd(&self, chat_id: ChatId, extended: bool) -> anyhow::Result<()> {
        info!("command GetCameras - chat_id:{}", chat_id);

        self.notifier
            .send_text_message("⏳ Start devices discovery".to_string(), vec![chat_id])
            .await;

        let discovered_devices = OnvifDiscoveryClient::camera_discovery().await;

        self.notifier
            .send_text_message(
                format!("💡 Discovered {} devices", discovered_devices.len()),
                vec![chat_id],
            )
            .await;

        if let Err(err) = self
            .repository
            .update_repository_cameras(&discovered_devices)
            .await
        {
            error!("cannot update cameras: {}", err);
        }

        let mut cameras = self.repository.get_cameras().await;
        if cameras.is_empty() {
            self.notifier
                .send_text_message("No available cameras".to_string(), vec![chat_id])
                .await;
        } else {
            cameras.sort_by_key(|a| a.id);
            let mut lines = vec!["Available cameras:".to_string()];
            for camera in cameras {
                let reachable = is_reachable(&camera.onvif_client.get_connection_data().uri).await;
                let has_error = camera.status.last_error.is_some();
                let status = if reachable && !has_error {
                    "🟢"
                } else if !reachable {
                    "🔴"
                } else {
                    "🟠"
                };
                let camera_info = if extended {
                    camera.display_full().await
                } else {
                    camera.display_short()
                };
                lines.push(format!("{status} {camera_info}"));
            }
            self.notifier
                .send_text_message(lines.join("\n"), vec![chat_id])
                .await;
        }
        Ok(())
    }

    async fn set_camera_name_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        camera_name: &str,
    ) -> anyhow::Result<()> {
        info!(
            "command SubsSetCameraName - chat id:{} camera_id:{} camera_name:{}",
            chat_id, camera_id, camera_name
        );
        match self
            .camera_service
            .set_camera_name(camera_id, camera_name)
            .await
        {
            Ok(_) => {
                self.send_success("Camera name updated successfully", chat_id)
                    .await
            }
            Err(err) => self.send_error(&err.to_string(), chat_id).await,
        };
        Ok(())
    }

    async fn subscribe_cmd(&self, chat_id: ChatId, camera_id: CameraId) -> anyhow::Result<()> {
        info!(
            "command SubscribeToCamera - chat id:{} camera_id:{}",
            chat_id, camera_id
        );
        let _ = match self
            .repository
            .subscribe_to_camera(camera_id, chat_id, true)
            .await
        {
            Ok(_) => self.send_success("Subscribed successfully", chat_id).await,
            Err(err) => self.send_error(&err.to_string(), chat_id).await,
        };
        Ok(())
    }

    async fn unsubscribe_cmd(&self, chat_id: ChatId, camera_id: CameraId) -> anyhow::Result<()> {
        info!(
            "command UnsubscribeFromCamera - chat id:{} camera_id:{}",
            chat_id, camera_id
        );
        let _ = match self
            .repository
            .unsubscribe_from_camera(camera_id, chat_id, true)
            .await
        {
            Ok(_) => {
                self.send_success("Unsubscribed successfully", chat_id)
                    .await
            }
            Err(err) => self.send_error(&err.to_string(), chat_id).await,
        };
        Ok(())
    }

    async fn get_snapshot_cmd(
        &self,
        chat_id: ChatId,
        camera_id: Option<CameraId>,
    ) -> anyhow::Result<()> {
        info!(
            "command GetSnapshotOfCamera - chat id:{} camera_id:{:?}",
            chat_id, camera_id
        );

        if let Some(camera_id) = camera_id {
            let _ = self.get_snapshot_of_camera_id(chat_id, camera_id).await;
        } else {
            for camera in self.camera_service.get_cameras().await.iter() {
                let _ = self.get_snapshot_of_camera_id(chat_id, camera.id).await;
            }
        }

        Ok(())
    }

    async fn config_polling_time_cmd(&self, chat_id: ChatId, seconds: u64) -> anyhow::Result<()> {
        info!(
            "command ConfigPollingTime - chat id:{} seconds:{}",
            chat_id, seconds
        );
        self.config_service.set_polling_seconds(seconds).await.ok();
        self.send_success("Polling time config updated successfully", chat_id)
            .await;
        Ok(())
    }

    async fn config_between_time_cmd(&self, chat_id: ChatId, seconds: u64) -> anyhow::Result<()> {
        info!(
            "command ConfigBetweenTime - chat id:{} seconds:{}",
            chat_id, seconds
        );
        self.config_service.set_between_seconds(seconds).await.ok();
        self.send_success("Between time config updated successfully", chat_id)
            .await;
        Ok(())
    }

    async fn config_send_errors_cmd(
        &self,
        chat_id: ChatId,
        send_errors: bool,
    ) -> anyhow::Result<()> {
        info!("command ConfigSendErrors - send_errors:{}", send_errors);
        self.config_service.set_send_errors(send_errors).await.ok();
        self.send_success("Send errors config updated successfully", chat_id)
            .await;
        Ok(())
    }

    async fn config_auto_renewal_cmd(&self, chat_id: ChatId, enable: bool) -> anyhow::Result<()> {
        info!("command ConfigAutoRenewal - enable:{}", enable);
        self.config_service.set_auto_renewal(enable).await.ok();
        self.send_success("Auto renewal config updated successfully", chat_id)
            .await;
        Ok(())
    }

    async fn config_recording_clip_cmd(&self, chat_id: ChatId, seconds: u64) -> anyhow::Result<()> {
        info!("command ConfiRecordingClip - seconds:{}", seconds);
        self.config_service.set_recording_clip(seconds).await.ok();
        self.send_success("Recording clip config updated successfully", chat_id)
            .await;
        Ok(())
    }

    async fn config_detector_enable_cmd(
        &self,
        chat_id: ChatId,
        enable: bool,
    ) -> anyhow::Result<()> {
        info!("command ConfigDetectorEnable - enable:{}", enable);
        self.config_service.set_detector_enable(enable).await.ok();
        self.send_success("Detector enable config updated successfully", chat_id)
            .await;
        Ok(())
    }

    async fn config_detector_min_confidence_cmd(
        &self,
        chat_id: ChatId,
        confidence: f32,
    ) -> anyhow::Result<()> {
        info!(
            "command ConfigDetectorMinConfidence - min_confidence:{}",
            confidence
        );
        self.config_service
            .set_detector_min_confidence(confidence)
            .await
            .ok();
        self.send_success(
            "Detector min confidence config updated successfully",
            chat_id,
        )
        .await;
        Ok(())
    }

    async fn config_detector_types_cmd(
        &self,
        chat_id: ChatId,
        types: Vec<ObjectClass>,
    ) -> anyhow::Result<()> {
        info!(
            "command ConfigDetectorTypes - types:{}",
            object_classes_to_string(&types),
        );
        self.config_service.set_detector_types(types).await.ok();
        self.send_success("Detector types config updated successfully", chat_id)
            .await;
        Ok(())
    }

    async fn set_multi_channel_detection_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        enable: bool,
    ) -> anyhow::Result<()> {
        info!(
            "command SetMultiChannelDetection - chat_id:{} camera_id:{} enable:{}",
            chat_id, camera_id, enable
        );

        match self
            .camera_service
            .set_multi_channel_detection(camera_id, enable)
            .await
        {
            Ok(_) => {
                self.send_success(
                    &format!(
                        "Multi-channel detection set to '{}' for camera {}",
                        enable, camera_id
                    ),
                    chat_id,
                )
                .await
            }
            Err(err) => self.send_error(&err.to_string(), chat_id).await,
        };
        Ok(())
    }

    async fn get_config(&self, chat_id: ChatId) {
        info!("command GetConfig");
        let config = self.config_service.get_config().await;
        let available_types = self.config_service.get_available_detector_types().await;
        let message = format!(
            r#"
CURRENT CONFIG
🔄 Polling seconds: {}
📢 Between seconds: {}
🚨 Send sync errors: {}
🔄 Auto renewal: {}
🎞️ Recording clip seconds: {}
🕵🏽 Detector enabled: {}
🎯 Detector min confidence: {}
🔎 Detection types: {}
👁️ Manual detection enabled: {} (every {}s, types: {})
🎞️ Daily timelapse: enabled={}, send_in_daily_report={}, interval={}m, target={}s/cam, retention={}d
* available types: {}
"#,
            config.polling_seconds,
            config.between_seconds,
            config.send_errors,
            config.auto_renewal,
            config.recording_clip,
            config.detector.enable,
            config.detector.min_confidence,
            object_classes_to_string(&config.detector.types),
            config.manual_detection.enable,
            config.manual_detection.interval_seconds,
            object_classes_to_string(&config.manual_detection.types),
            config.timelapse.enable,
            config.timelapse.send_in_daily_report,
            config.timelapse.interval_minutes,
            config.timelapse.target_duration_per_camera_seconds,
            config.timelapse.retention_days,
            object_classes_to_string(&available_types),
        );
        self.notifier
            .send_text_message(message, vec![chat_id])
            .await;
    }

    async fn reset_config(&self, chat_id: ChatId) {
        info!("command ResetConfig");
        self.config_service.reset_config().await;
        self.get_config(chat_id).await;
    }

    async fn set_snapshot_method_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        method: &str,
    ) -> anyhow::Result<()> {
        info!(
            "command SetSnapshotMethod - chat id:{} camera_id:{} method:{}",
            chat_id, camera_id, method
        );

        let snapshot_method: SnapshotMethod = match method.parse() {
            Ok(m) => m,
            Err(err) => {
                self.send_error(&err, chat_id).await;
                anyhow::bail!(err);
            }
        };

        match self
            .camera_service
            .set_snapshot_method(camera_id, snapshot_method)
            .await
        {
            Ok(_) => {
                self.send_success(
                    &format!(
                        "Snapshot method set to '{}' for camera {}",
                        snapshot_method, camera_id
                    ),
                    chat_id,
                )
                .await
            }
            Err(err) => self.send_error(&err.to_string(), chat_id).await,
        };
        Ok(())
    }

    async fn fix_snapshot_uri_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
    ) -> anyhow::Result<()> {
        info!(
            "command FixSnapshotCmd - chat id:{} camera_id:{}",
            chat_id, camera_id
        );
        match self.camera_service.fix_snapshot_uri(camera_id).await {
            Ok(uri) => {
                let message = format!("Camera snapshot uri fixed: {}", uri);
                self.send_success(&message, chat_id).await;
            }
            Err(err) => {
                self.send_error(&err.to_string(), chat_id).await;
                anyhow::bail!(err.to_string());
            }
        }
        Ok(())
    }

    async fn enable_daily_report_cmd(&self, chat_id: ChatId, enable: bool) -> anyhow::Result<()> {
        if enable {
            self.send_success("Subscribed to daily report", chat_id)
                .await;
            self.repository
                .subscribe_to_daily_report(chat_id, true)
                .await;
        } else {
            self.send_success("Unsubscribed from daily report", chat_id)
                .await;
            self.repository
                .unsubscribe_from_daily_report(chat_id, true)
                .await;
        }
        Ok(())
    }

    async fn add_camera_cmd(
        &self,
        chat_id: ChatId,
        uri: &str,
        username: &str,
        password: &str,
    ) -> anyhow::Result<()> {
        info!(
            "command AddCamera - chat_id:{} uri:{} username:{}",
            chat_id, uri, username
        );

        match self
            .camera_service
            .add_camera(uri, username, password)
            .await
        {
            Ok(camera_id) => {
                let message = format!("Camera {camera_id} added successfully. Use /getcameras /setcameraname or /setcredentials.");
                self.send_success(&message, chat_id).await;
            }
            Err(err) => {
                self.send_error(&err.to_string(), chat_id).await;
                anyhow::bail!(err.to_string());
            }
        }

        Ok(())
    }

    async fn delete_camera_cmd(&self, chat_id: ChatId, camera_id: CameraId) -> anyhow::Result<()> {
        info!(
            "command DeleteCamera - chat_id:{} camera_id:{}",
            chat_id, camera_id
        );

        match self.camera_service.delete_camera(camera_id).await {
            Ok(_) => {
                self.send_success("Camera deleted successfully", chat_id)
                    .await
            }
            Err(err) => {
                self.send_error(&err.to_string(), chat_id).await;
                anyhow::bail!(err.to_string());
            }
        }
        Ok(())
    }

    async fn set_credentials_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        username: &str,
        password: &str,
    ) -> anyhow::Result<()> {
        info!(
            "command SetCredentials - chat_id:{} camera_id:{} username:{}",
            chat_id, camera_id, username
        );

        match self
            .camera_service
            .set_credentials(camera_id, username, password)
            .await
        {
            Ok(_) => {
                self.send_success("Credentials updated successfully", chat_id)
                    .await
            }
            Err(err) => {
                self.send_error(&err.to_string(), chat_id).await;
                anyhow::bail!(err.to_string());
            }
        }
        Ok(())
    }

    async fn download_recording(
        &self,
        chat_id: ChatId,
        message_id: MessageId,
        camera_id: CameraId,
        event_time: DateTime<Utc>,
        clip_seconds: Duration,
    ) -> Result<(), DownloadRecordingError> {
        info!(
            "command Download - chat_id:{} camera_id:{} time:{}",
            chat_id, camera_id, event_time
        );

        if self.repository.get_camera(camera_id).await.is_none() {
            let error = format!("camera {} not found", camera_id);
            self.send_error(&error, chat_id).await;
            return Err(DownloadRecordingError::CameraNotFound);
        }

        let (_, api_camera_client) = match self.media_service.get_api_camera_client(camera_id).await
        {
            Ok(res) => res,
            Err(err) => {
                tracing::error!("no api camera client available: {}", err);
                return Err(DownloadRecordingError::RecordingDownloadNotAvailable);
            }
        };

        {
            let recordings = match api_camera_client
                .get_recordings(event_time, clip_seconds)
                .await
            {
                Ok(recordings) => recordings,
                Err(err) => {
                    tracing::error!("error getting recordings. {}", err);
                    if event_time + clip_seconds + chrono::Duration::minutes(5) > Utc::now() {
                        return Err(DownloadRecordingError::NoRecordingsYet);
                    }
                    return Err(DownloadRecordingError::NoRecordings);
                }
            };

            if recordings.is_empty() {
                tracing::error!("no recordings");
                return Err(DownloadRecordingError::NoRecordings);
            }

            tracing::info!("Found {} recording files:", recordings.len());
            recordings.iter().for_each(|rec| {
                tracing::info!(
                    " - {} ({:.2} Mb) from {} to {}",
                    rec.name,
                    rec.size_mb,
                    rec.begin,
                    rec.end
                )
            });

            let target_name = format!(
                "{}_{}_{}",
                camera_id,
                event_time.timestamp_millis(),
                rand::random::<u32>()
            );
            match api_camera_client
                .download_recording(&recordings, event_time, clip_seconds, target_name)
                .await
            {
                Ok(file_path) => {
                    let parts =
                        match api_camera::split_video_if_needed(std::path::Path::new(&file_path))
                            .await
                        {
                            Ok(p) => p,
                            Err(err) => {
                                tracing::warn!("split failed, sending original: {err}");
                                vec![std::path::PathBuf::from(&file_path)]
                            }
                        };
                    let total_parts = parts.len();
                    for (i, part_path) in parts.iter().enumerate() {
                        let part_str = part_path.to_string_lossy().to_string();
                        let label = if total_parts > 1 {
                            format!("📹 Part {}/{}", i + 1, total_parts)
                        } else {
                            String::new()
                        };
                        if !label.is_empty() {
                            self.notifier.send_text_message(label, vec![chat_id]).await;
                        }
                        match self
                            .notifier
                            .send_video_message(&part_str, chat_id, Some(message_id), None)
                            .await
                        {
                            Ok(_) => {
                                tracing::info!("deleting file {part_str:?} after send");
                                tokio::fs::remove_file(&part_str).await.ok();
                            }
                            Err(err) => {
                                tracing::error!("cannot send video message. {}", err);
                                // cleanup remaining parts
                                for remaining in &parts[i..] {
                                    tokio::fs::remove_file(remaining).await.ok();
                                }
                                // cleanup original if different from parts
                                if total_parts > 1 {
                                    tokio::fs::remove_file(&file_path).await.ok();
                                }
                                return Err(DownloadRecordingError::ErrorSendingVideo);
                            }
                        }
                    }
                    // cleanup original file if it was split into parts
                    if total_parts > 1 {
                        tokio::fs::remove_file(&file_path).await.ok();
                    }
                    return Ok(());
                }
                Err(err) => {
                    tracing::error!("cannot download recording. {}", err);
                    return Err(DownloadRecordingError::Other);
                }
            }
        }
    }

    async fn set_camera_zoom(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        zoom_level: u8,
    ) -> anyhow::Result<()> {
        info!(
            "command Zoom - chat_id:{} camera_id:{} zoom:{}",
            chat_id, camera_id, zoom_level
        );

        match self
            .media_service
            .set_optical_zoom(camera_id, zoom_level)
            .await
        {
            Ok(_) => {
                self.send_success(
                    &format!("camera {} zoomed successfully", camera_id),
                    chat_id,
                )
                .await;
                Ok(())
            }
            Err(err) => {
                let error = format!("cannot zoom on camera {}: {}", camera_id, err);
                self.send_error(&error, chat_id).await;
                anyhow::bail!("{err}")
            }
        }
    }

    async fn reboot_camera_cmd(&self, chat_id: ChatId, camera_id: CameraId) -> anyhow::Result<()> {
        info!("rebooting camera {}", camera_id);

        let (camera_name, camera_uri) = match self.media_service.reboot_camera(camera_id).await {
            Ok(info) => info,
            Err(err) => {
                let error = format!("failed to issue reboot command to camera {camera_id}");
                self.send_error(&error, chat_id).await;
                anyhow::bail!("{}. {}", error, err);
            }
        };

        // pool connection to verify reboot
        let check_duration = std::time::Duration::from_secs(30);
        let start = std::time::Instant::now();
        let mut reboot_detected = false;

        while start.elapsed() < check_duration {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            if !is_reachable(&camera_uri).await {
                reboot_detected = true;
                break;
            }
        }

        if reboot_detected {
            let msg = format!("Camera {camera_id} ({camera_name}) rebooted successfully ");
            self.send_success(&msg, chat_id).await;
            Ok(())
        } else {
            let error = format!(
                "Camera {camera_id} ({camera_name}) still responding to network after {}s; reboot might have failed or not taken effect.",
                check_duration.as_secs()
            );
            self.send_error(&error, chat_id).await;
            anyhow::bail!(error);
        }
    }

    async fn get_recording_summary_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        days: Option<u32>,
    ) -> anyhow::Result<()> {
        let days_count = days.unwrap_or(30) as i64;
        info!(
            "command GetRecordingSummary - chat_id:{chat_id} camera_id:{camera_id} days:{days_count}"
        );

        let (camera_data, api_client) = match self.get_api_camera_client(camera_id, chat_id).await {
            Some(res) => res,
            None => return Ok(()),
        };

        let now = chrono::Utc::now();
        let start_time = now - chrono::Duration::days(days_count);

        let summary = match api_client
            .get_recording_summary(Some(start_time), Some(now))
            .await
        {
            Ok(sum) => sum,
            Err(err) => {
                let error = format!("cannot get recording summary for camera {camera_id}: {err}");
                self.send_error(&error, chat_id).await;
                return Ok(());
            }
        };

        if summary.total_files == 0 {
            self.notifier
                .send_text_message(
                    format!(
                        "📹 RECORDINGS SUMMARY\nCamera: {} (id:{})\nPeriod queried: last {} days\nResult: No recordings found",
                        camera_data.name, camera_id, days_count,
                    ),
                    vec![chat_id],
                )
                .await;
            return Ok(());
        }

        let first_begin = summary.first_begin.as_deref().unwrap_or("-");
        let last_end = summary.last_end.as_deref().unwrap_or("-");

        let size_display = if summary.total_size_mb >= 1024.0 {
            format!("{:.2} GB", summary.total_size_mb / 1024.0)
        } else {
            format!("{:.2} MB", summary.total_size_mb)
        };

        let msg = format!(
            "📹 RECORDINGS SUMMARY\nCamera: {} (id:{})\nFrom: {}\nTo: {}\nTotal files: {}\nStorage used: {}",
            camera_data.name,
            camera_id,
            first_begin,
            last_end,
            summary.total_files,
            size_display,
        );

        self.notifier.send_text_message(msg, vec![chat_id]).await;
        Ok(())
    }

    async fn get_recording_list_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        date: DateTime<Utc>,
        clip_seconds: Option<Duration>,
        page: usize,
    ) -> anyhow::Result<()> {
        info!("command GetRecordingList - chat_id:{chat_id} camera_id:{camera_id} date:{date} page:{page}");

        let (camera_data, api_client) = match self.get_api_camera_client(camera_id, chat_id).await {
            Some(res) => res,
            None => return Ok(()),
        };

        let clip = self.resolve_clip_duration(clip_seconds).await;
        let recordings = match api_client.get_recording_list(date, clip).await {
            Ok(rec) => rec,
            Err(err) => {
                let error = format!("cannot get recording list for camera {camera_id}: {err}");
                self.send_error(&error, chat_id).await;
                return Ok(());
            }
        };

        let local_date: DateTime<chrono::Local> = DateTime::from(date);
        if recordings.is_empty() {
            self.notifier
                .send_text_message(
                    format!(
                        "📹 RECORDING FILES\nCamera: {} (id:{})\nDate: {}\nResult: No recordings found in this interval",
                        camera_data.name,
                        camera_id,
                        local_date.format("%Y-%m-%d %H:%M:%S"),
                    ),
                    vec![chat_id],
                )
                .await;
            return Ok(());
        }

        let total_items = recordings.len();
        let page_size = 10;
        let total_pages = total_items.div_ceil(page_size);
        let current_page = page.max(1).min(total_pages);
        let start_index = (current_page - 1) * page_size;
        let end_index = (start_index + page_size).min(total_items);

        let page_items = &recordings[start_index..end_index];

        let mut lines = vec![format!(
            "📹 RECORDING FILES\nCamera: {} (id:{})\nShowing: {}-{} of {} file(s) (Page {}/{})",
            camera_data.name,
            camera_id,
            start_index + 1,
            end_index,
            total_items,
            current_page,
            total_pages
        )];

        let mut buttons: Vec<Vec<(String, String)>> = Vec::new();

        for (idx_offset, r) in page_items.iter().enumerate() {
            let item_num = start_index + idx_offset + 1;
            let size_text = if r.size_mb >= 1024.0 {
                format!("{:.2} GB", r.size_mb / 1024.0)
            } else {
                format!("{:.2} MB", r.size_mb)
            };

            lines.push(format!(
                "{}. `{}`\n- From: {}\n- To: {}\n- Size: {}\n",
                item_num, r.name, r.begin, r.end, size_text,
            ));

            // Try to get rfc3339 timestamp from r.begin.
            // Dahua and most camera APIs return begin/end formatted as local camera time ("%Y-%m-%d %H:%M:%S").
            // We must convert it from Local timezone to Utc so that subsequent queries look for the proper time window.
            let ts_rfc3339 = if let Ok(parsed) = DateTime::parse_from_rfc3339(&r.begin) {
                parsed.with_timezone(&Utc).to_rfc3339()
            } else if let Ok(naive) =
                chrono::NaiveDateTime::parse_from_str(&r.begin, "%Y-%m-%d %H:%M:%S")
            {
                use chrono::TimeZone;
                match chrono::Local.from_local_datetime(&naive).single() {
                    Some(local_dt) => local_dt.with_timezone(&Utc).to_rfc3339(),
                    None => DateTime::<Utc>::from_naive_utc_and_offset(naive, Utc).to_rfc3339(),
                }
            } else {
                date.to_rfc3339()
            };

            // Calculate duration of the file if begin and end can be parsed
            let file_duration_secs = if let (Ok(b_naive), Ok(e_naive)) = (
                chrono::NaiveDateTime::parse_from_str(&r.begin, "%Y-%m-%d %H:%M:%S"),
                chrono::NaiveDateTime::parse_from_str(&r.end, "%Y-%m-%d %H:%M:%S"),
            ) {
                Some((e_naive - b_naive).num_seconds().max(1))
            } else if let (Ok(b_dt), Ok(e_dt)) = (
                DateTime::parse_from_rfc3339(&r.begin),
                DateTime::parse_from_rfc3339(&r.end),
            ) {
                Some((e_dt - b_dt).num_seconds().max(1))
            } else {
                None
            };

            let label = format!("⬇️ #{} ({})", item_num, size_text);
            let callback_data = match file_duration_secs {
                Some(dur) => format!("recording|{}|{}|{}", camera_id, ts_rfc3339, dur),
                None => format!("recording|{}|{}", camera_id, ts_rfc3339),
            };
            buttons.push(vec![(label, callback_data)]);
        }

        // Add pagination navigation row if there's more than 1 page
        if total_pages > 1 {
            let mut nav_row: Vec<(String, String)> = Vec::new();
            let date_rfc = date.to_rfc3339();
            let clip_str = clip_seconds
                .map(|c| c.num_seconds().to_string())
                .unwrap_or_default();

            // First page button
            if current_page > 1 {
                nav_row.push((
                    "⏮️ 1".to_string(),
                    format!("recpage|{}|{}|{}|1", camera_id, date_rfc, clip_str),
                ));
                nav_row.push((
                    format!("◀️ Prev ({})", current_page - 1),
                    format!(
                        "recpage|{}|{}|{}|{}",
                        camera_id,
                        date_rfc,
                        clip_str,
                        current_page - 1
                    ),
                ));
            }

            // Next & Last buttons
            if current_page < total_pages {
                nav_row.push((
                    format!("Next ({}) ▶️", current_page + 1),
                    format!(
                        "recpage|{}|{}|{}|{}",
                        camera_id,
                        date_rfc,
                        clip_str,
                        current_page + 1
                    ),
                ));
                nav_row.push((
                    format!("⏭️ {}", total_pages),
                    format!(
                        "recpage|{}|{}|{}|{}",
                        camera_id, date_rfc, clip_str, total_pages
                    ),
                ));
            }

            if !nav_row.is_empty() {
                buttons.push(nav_row);
            }
        }

        let text = lines.join("\n");
        if !buttons.is_empty() {
            if let Err(err) = self
                .notifier
                .send_text_message_with_buttons(text.clone(), buttons, chat_id)
                .await
            {
                tracing::warn!("could not send with buttons: {err}, falling back to plain text");
                self.notifier.send_text_message(text, vec![chat_id]).await;
            }
        } else {
            self.notifier.send_text_message(text, vec![chat_id]).await;
        }

        Ok(())
    }

    async fn download_recording_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        date: DateTime<Utc>,
        clip_seconds: Option<Duration>,
    ) -> anyhow::Result<()> {
        info!("command DownloadRecording - chat_id:{chat_id} camera_id:{camera_id} date:{date}");

        let (_, api_client) = match self.get_api_camera_client(camera_id, chat_id).await {
            Some(res) => res,
            None => return Ok(()),
        };

        let clip = self.resolve_clip_duration(clip_seconds).await;

        self.notifier
            .send_text_message(
                format!("⏳ Searching and downloading recording for camera {camera_id}..."),
                vec![chat_id],
            )
            .await;

        let notifier = self.notifier.clone();
        tokio::spawn(async move {
            let recordings = match api_client.get_recordings(date, clip).await {
                Ok(rec) => rec,
                Err(err) => {
                    let err_msg =
                        format!("❌ Error getting recordings for camera {camera_id}: {err}");
                    notifier.send_text_message(err_msg, vec![chat_id]).await;
                    return;
                }
            };

            if recordings.is_empty() {
                let msg =
                    format!("❌ No recordings found for camera {camera_id} at requested date");
                notifier.send_text_message(msg, vec![chat_id]).await;
                return;
            }

            let target_name = format!(
                "{}_{}_{}",
                camera_id,
                date.timestamp_millis(),
                rand::random::<u32>()
            );

            match api_client
                .download_recording(&recordings, date, clip, target_name)
                .await
            {
                Ok(file_path) => {
                    let parts =
                        match api_camera::split_video_if_needed(std::path::Path::new(&file_path))
                            .await
                        {
                            Ok(p) => p,
                            Err(err) => {
                                tracing::warn!("split failed, sending original: {err}");
                                vec![std::path::PathBuf::from(&file_path)]
                            }
                        };
                    let total_parts = parts.len();
                    for (i, part_path) in parts.iter().enumerate() {
                        let part_str = part_path.to_string_lossy().to_string();
                        if total_parts > 1 {
                            notifier
                                .send_text_message(
                                    format!("📹 Part {}/{}", i + 1, total_parts),
                                    vec![chat_id],
                                )
                                .await;
                        }
                        match notifier
                            .send_video_message(&part_str, chat_id, None, None)
                            .await
                        {
                            Ok(_) => {
                                tracing::info!("deleting file {part_str:?} after send");
                                tokio::fs::remove_file(&part_str).await.ok();
                            }
                            Err(err) => {
                                tracing::error!("cannot send video message: {err}");
                                notifier
                                    .send_text_message(
                                        format!("❌ Error sending video part {}: {err}", i + 1),
                                        vec![chat_id],
                                    )
                                    .await;
                                // cleanup remaining
                                for remaining in &parts[i..] {
                                    tokio::fs::remove_file(remaining).await.ok();
                                }
                                break;
                            }
                        }
                    }
                    if total_parts > 1 {
                        tokio::fs::remove_file(&file_path).await.ok();
                    }
                }
                Err(err) => {
                    tracing::error!("cannot download recording: {err}");
                    notifier
                        .send_text_message(
                            format!("❌ Error downloading recording: {err}"),
                            vec![chat_id],
                        )
                        .await;
                }
            }
        });

        Ok(())
    }

    async fn manual_detection_cmd(
        &self,
        chat_id: ChatId,
        camera_id: Option<CameraId>,
    ) -> anyhow::Result<()> {
        info!("command Detect - chat_id:{chat_id} camera_id:{camera_id:?}");

        if let Some(camera_id) = camera_id {
            self.detect_of_camera_id(chat_id, camera_id).await;
        } else {
            let cameras = self.repository.get_sorted_cameras().await;
            if cameras.is_empty() {
                self.notifier
                    .send_text_message("No available cameras".to_string(), vec![chat_id])
                    .await;
                return Ok(());
            }
            for camera in cameras {
                self.detect_of_camera_id(chat_id, camera.id).await;
            }
        }
        Ok(())
    }

    async fn config_manual_detection_cmd(
        &self,
        chat_id: ChatId,
        enable: bool,
        interval_seconds: Option<u64>,
        types: Option<Vec<ObjectClass>>,
    ) -> anyhow::Result<()> {
        info!(
            "command ConfigManualDetection - chat_id:{chat_id} enable:{enable} interval:{interval_seconds:?} types:{types:?}"
        );

        self.repository
            .config_manual_detection(enable, interval_seconds, types, chat_id)
            .await;

        let config = self.repository.get_config().await;
        if enable {
            let types_str = if config.manual_detection.types.is_empty() {
                if config.detector.types.is_empty() {
                    "all configured objects".to_string()
                } else {
                    object_classes_to_string(&config.detector.types)
                }
            } else {
                object_classes_to_string(&config.manual_detection.types)
            };

            self.send_success(
                &format!(
                    "Manual background detection ENABLED (every {}s, watching: {})",
                    config.manual_detection.interval_seconds, types_str
                ),
                chat_id,
            )
            .await;
        } else {
            self.send_success("Manual background detection DISABLED", chat_id)
                .await;
        }
        Ok(())
    }

    async fn get_manual_detection_status_cmd(&self, chat_id: ChatId) -> anyhow::Result<()> {
        let config = self.repository.get_config().await;
        let status_str = if config.manual_detection.enable {
            "ENABLED ✅"
        } else {
            "DISABLED ❌"
        };
        let types_str = if config.manual_detection.types.is_empty() {
            if config.detector.types.is_empty() {
                "(defaults to all/detector types)".to_string()
            } else {
                format!(
                    "{} (inherited from detector)",
                    object_classes_to_string(&config.detector.types)
                )
            }
        } else {
            object_classes_to_string(&config.manual_detection.types)
        };

        let msg = format!(
            "🔍 MANUAL BACKGROUND DETECTION STATUS\n• Status: {}\n• Interval: {} seconds\n• Target objects: {}\n\nUsage:\n/manualdetection enable 30s person car dog\n/manualdetection disable",
            status_str, config.manual_detection.interval_seconds, types_str
        );
        self.notifier.send_text_message(msg, vec![chat_id]).await;
        Ok(())
    }

    async fn timelapse_status_cmd(&self, chat_id: ChatId) -> anyhow::Result<()> {
        let cfg = self.config_service.get_config().await.timelapse;
        let status = self.timelapse_service.get_today_status().await?;
        let next_slot = status
            .next_capture_at
            .map(|dt| {
                dt.with_timezone(&chrono::Local)
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string()
            })
            .unwrap_or_else(|| "disabled".to_string());

        let camera_lines: Vec<String> = if status.cameras.is_empty() {
            vec!["  (no cameras registered)".to_string()]
        } else {
            status
                .cameras
                .iter()
                .map(|c| {
                    let state = if c.timelapse_enabled { "on" } else { "off" };
                    format!(
                        "  • {} ({}): {} ({} frames today)",
                        c.camera_id, c.camera_name, state, c.frame_count
                    )
                })
                .collect()
        };

        let msg = format!(
            "🎞️ DAILY TIMELAPSE STATUS\n• Enabled: {}\n• Send in Daily Report: {}\n• Interval: {} min (next slot: {})\n• Target duration: {}s per camera\n• Retention: {} days\n• Today's frames: {}\n• Cameras:\n{}\n\nCommands:\n/timelapse enable <true|false>\n/timelapse send <true|false>\n/timelapse interval <5-180>\n/timelapse duration <3-60>\n/timelapse retention <days>\n/timelapse camera <id> <true|false>\n/timelapse generate [YYYY-MM-DD]",
            status.enabled,
            cfg.send_in_daily_report,
            status.interval_minutes,
            next_slot,
            cfg.target_duration_per_camera_seconds,
            cfg.retention_days,
            status.total_frames,
            camera_lines.join("\n"),
        );
        self.notifier.send_text_message(msg, vec![chat_id]).await;
        Ok(())
    }

    async fn config_timelapse_cmd(
        &self,
        chat_id: ChatId,
        update: app_core::domain::config::TimelapseConfigUpdate,
    ) -> anyhow::Result<()> {
        match self.config_service.set_timelapse_config(update).await {
            Ok(updated) => {
                self.send_success(
                    &format!(
                        "Timelapse config updated: enable={}, send_in_daily_report={}, interval={}m, duration={}s/cam, retention={}d",
                        updated.enable,
                        updated.send_in_daily_report,
                        updated.interval_minutes,
                        updated.target_duration_per_camera_seconds,
                        updated.retention_days,
                    ),
                    chat_id,
                )
                .await;
            }
            Err(err) => {
                self.send_error(&err.to_string(), chat_id).await;
            }
        }
        Ok(())
    }

    async fn set_camera_timelapse_cmd(
        &self,
        chat_id: ChatId,
        camera_id: CameraId,
        enable: bool,
    ) -> anyhow::Result<()> {
        match self
            .camera_service
            .set_timelapse_enabled(camera_id, enable)
            .await
        {
            Ok(_) => {
                self.send_success(
                    &format!("Timelapse set to '{}' for camera {}", enable, camera_id),
                    chat_id,
                )
                .await;
            }
            Err(err) => {
                self.send_error(&err.to_string(), chat_id).await;
            }
        }
        Ok(())
    }

    async fn generate_timelapse_cmd(
        &self,
        chat_id: ChatId,
        date: Option<String>,
    ) -> anyhow::Result<()> {
        let target_date = match date {
            Some(ref raw) => match app_core::domain::timelapse::parse_timelapse_date(raw) {
                Ok(parsed) => parsed,
                Err(_) => {
                    self.send_error("Invalid date format. Use YYYY-MM-DD.", chat_id)
                        .await;
                    return Ok(());
                }
            },
            None => Local::now().date_naive(),
        };

        let handle = self.spawn_generate_timelapse(chat_id, target_date);
        if cfg!(test) {
            let _ = handle.await;
        }
        Ok(())
    }
}

impl AppCommandProcessor {
    fn spawn_generate_timelapse(
        &self,
        chat_id: ChatId,
        target_date: NaiveDate,
    ) -> tokio::task::JoinHandle<()> {
        let timelapse_service = self.timelapse_service.clone();
        let config_service = self.config_service.clone();
        let notifier = self.notifier.clone();
        let date_str = target_date.format("%Y-%m-%d").to_string();

        tokio::spawn(async move {
            notifier
                .send_text_message(
                    format!("⏳ Generating daily timelapse for {date_str}..."),
                    vec![chat_id],
                )
                .await;

            match timelapse_service.generate_timelapse(target_date).await {
                Ok(None) => {
                    notifier
                        .send_text_message(
                            format!("ℹ️ No timelapse frames captured for {date_str}."),
                            vec![chat_id],
                        )
                        .await;
                }
                Ok(Some(record)) => {
                    let retention_days = config_service.get_config().await.timelapse.retention_days;
                    if let Err(err) = timelapse_service
                        .deliver_timelapse_video(&*notifier, &record, &[chat_id], retention_days)
                        .await
                    {
                        notifier
                            .send_text_message(
                                format!("❌ Failed delivering timelapse for {date_str}: {err}"),
                                vec![chat_id],
                            )
                            .await;
                    }
                }
                Err(err) => {
                    notifier
                        .send_text_message(
                            format!("❌ Failed generating timelapse for {date_str}: {err}"),
                            vec![chat_id],
                        )
                        .await;
                }
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use app_core::{
        domain::{
            camera::{
                CameraConnectionData, CameraStatus, DeviceInfo, OnvifCameraEvent, SnapshotMethod,
            },
            config::{BotConfig, DetectorConfig, TimelapseConfig},
            object::Object,
        },
        traits::{object_detector::ObjectDetector, onvif_camera_client::OnvifCameraClient},
    };
    use app_services::TimelapseEncoder;
    use repository::db_store::DbStore;
    use std::collections::HashMap;
    use tokio::sync::Mutex;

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
                uri: "http://127.0.0.1/onvif".to_string(),
                username: String::new(),
                password: String::new(),
            }
        }
        async fn create_user_and_fix_snapshot_uri(&self, _: &str, _: &str) -> anyhow::Result<String> {
            Ok(String::new())
        }
        async fn unsubscribe(&self) {}
        async fn renew_subscription(&self, _: &str) {}
        async fn get_device_info(&self) -> anyhow::Result<DeviceInfo> {
            anyhow::bail!("unused")
        }
    }

    #[derive(Default)]
    struct MockNotifier {
        texts: Mutex<Vec<String>>,
        videos: Mutex<Vec<(String, Option<String>)>>,
    }

    #[async_trait]
    impl Notifier for MockNotifier {
        async fn send_text_message(&self, message: String, _chat_ids: Vec<ChatId>) {
            self.texts.lock().await.push(message);
        }
        async fn send_picture_message(
            &self,
            _: &str,
            _: Vec<u8>,
            _: ChatId,
            _: CameraId,
            _: &DateTime<Utc>,
        ) -> anyhow::Result<()> {
            Ok(())
        }
        async fn send_text_with_picture_message(
            &self,
            _: String,
            _: Vec<u8>,
            _: Vec<ChatId>,
            _: CameraId,
            _: &DateTime<Utc>,
        ) {
        }
        async fn send_video_message(
            &self,
            video_path: &str,
            _chat_id: ChatId,
            _message_id: Option<MessageId>,
            caption: Option<&str>,
        ) -> anyhow::Result<()> {
            self.videos
                .lock()
                .await
                .push((video_path.to_string(), caption.map(str::to_string)));
            Ok(())
        }
        async fn send_text_message_with_buttons(
            &self,
            _: String,
            _: Vec<Vec<(String, String)>>,
            _: ChatId,
        ) -> anyhow::Result<()> {
            Ok(())
        }
    }

    struct MockEncoder;
    #[async_trait]
    impl TimelapseEncoder for MockEncoder {
        async fn encode_timelapse(
            &self,
            cameras: &[api_camera::TimelapseCameraInput],
            output_path: &std::path::Path,
            _target_duration_per_camera_seconds: u64,
        ) -> anyhow::Result<api_camera::TimelapseEncodeResult> {
            if let Some(parent) = output_path.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            tokio::fs::write(output_path, b"mp4").await?;
            let frame_count: u32 = cameras.iter().map(|c| c.frames.len() as u32).sum();
            Ok(api_camera::TimelapseEncodeResult {
                video_path: output_path.to_path_buf(),
                camera_count: cameras.len() as u32,
                frame_count,
                duration_secs: 10.0,
                file_size_bytes: 3,
            })
        }
    }

    #[tokio::test]
    async fn generate_timelapse_cmd_validates_date_and_delivers_video() {
        let temp_dir = std::env::temp_dir().join(format!(
            "oet_cmd_tl_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let repo = Arc::new(MemoryRepository::new(
            BotConfig {
                polling_seconds: 1,
                between_seconds: 300,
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
                    retention_days: 7,
                    ..Default::default()
                },
            },
            store,
        ));
        repo.add_camera(CameraData {
            id: 1,
            name: "Front".to_string(),
            address: "uuid:1".to_string(),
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

        let notifier = Arc::new(MockNotifier::default());
        let camera_service = Arc::new(CameraService::new(repo.clone()));
        let media_service = Arc::new(MediaService::new(
            repo.clone(),
            Arc::new(Mutex::new(DummyDetector)),
        ));
        let config_service = Arc::new(ConfigService::new(repo.clone()));
        let timelapse_service = Arc::new(TimelapseService::with_encoder(
            repo.clone(),
            media_service.clone(),
            &temp_dir,
            Arc::new(MockEncoder),
        ));

        let processor = AppCommandProcessor::new(
            repo,
            notifier.clone(),
            camera_service,
            media_service,
            config_service,
            timelapse_service,
        );

        // Invalid date reports error without generating
        processor
            .generate_timelapse_cmd(100, Some("not-a-date".to_string()))
            .await
            .unwrap();
        assert!(notifier.texts.lock().await[0].contains("Invalid date format"));

        // Valid date with captured frame generates & sends video with caption
        let snap_dir = temp_dir.join("snapshots/2026-12-06/1");
        std::fs::create_dir_all(&snap_dir).unwrap();
        std::fs::write(snap_dir.join("120000.jpg"), b"jpg").unwrap();

        processor
            .generate_timelapse_cmd(100, Some("2026-12-06".to_string()))
            .await
            .unwrap();

        let videos = notifier.videos.lock().await;
        assert_eq!(videos.len(), 1);
        assert!(videos[0].1.as_deref().unwrap().contains("2026-12-06"));
        assert!(temp_dir.join("videos/2026-12-06.mp4").exists());

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[tokio::test]
    async fn timelapse_status_cmd_reports_today_status_and_frame_counts() {
        let temp_dir = std::env::temp_dir().join(format!(
            "oet_cmd_tl_status_test_{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let store = Arc::new(DbStore::new_in_memory().unwrap());
        let repo = Arc::new(MemoryRepository::new(
            BotConfig {
                polling_seconds: 1,
                between_seconds: 300,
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
            store,
        ));
        repo.add_camera(CameraData {
            id: 1,
            name: "Front".to_string(),
            address: "uuid:1".to_string(),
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

        let today_str = Local::now().format("%Y-%m-%d").to_string();
        let snap_dir = temp_dir.join("snapshots").join(&today_str).join("1");
        std::fs::create_dir_all(&snap_dir).unwrap();
        std::fs::write(snap_dir.join("080000.jpg"), b"jpg1").unwrap();
        std::fs::write(snap_dir.join("083000.jpg"), b"jpg2").unwrap();

        let notifier = Arc::new(MockNotifier::default());
        let camera_service = Arc::new(CameraService::new(repo.clone()));
        let media_service = Arc::new(MediaService::new(
            repo.clone(),
            Arc::new(Mutex::new(DummyDetector)),
        ));
        let config_service = Arc::new(ConfigService::new(repo.clone()));
        let timelapse_service = Arc::new(TimelapseService::with_encoder(
            repo.clone(),
            media_service.clone(),
            &temp_dir,
            Arc::new(MockEncoder),
        ));

        let processor = AppCommandProcessor::new(
            repo,
            notifier.clone(),
            camera_service,
            media_service,
            config_service,
            timelapse_service,
        );

        processor.timelapse_status_cmd(100).await.unwrap();
        let texts = notifier.texts.lock().await;
        assert_eq!(texts.len(), 1);
        assert!(texts[0].contains("Enabled: true"));
        assert!(texts[0].contains("Interval: 30 min (next slot:"));
        assert!(!texts[0].contains("next slot: disabled"));
        assert!(texts[0].contains("1 (Front): on (2 frames today)"));

        let _ = std::fs::remove_dir_all(&temp_dir);
    }
}
