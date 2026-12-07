use app_services::{
    AuthService, CameraService, ConfigService, EventService, MediaService, StreamManager,
    TimelapseService,
};
use std::sync::Arc;

#[derive(Clone)]
pub struct AppState {
    pub auth_service: Arc<AuthService>,
    pub camera_service: Arc<CameraService>,
    pub media_service: Arc<MediaService>,
    pub config_service: Arc<ConfigService>,
    pub stream_manager: Arc<StreamManager>,
    pub event_service: Arc<EventService>,
    pub timelapse_service: Arc<TimelapseService>,
}
