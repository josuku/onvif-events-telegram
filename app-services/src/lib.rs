pub mod auth_service;
pub mod camera_service;
pub mod config_service;
pub mod dtos;
pub mod event_persister;
pub mod event_service;
pub mod media_service;
pub mod stream_manager;

pub use auth_service::{AuthError, AuthService};
pub use camera_service::CameraService;
pub use config_service::ConfigService;
pub use dtos::*;
pub use event_persister::EventPersister;
pub use event_service::{EventService, EventServiceError};
pub use media_service::{
    DetectionOutcome, MAX_TIMELINE_SPAN_HOURS, MediaService, MediaServiceError,
};
pub use stream_manager::{
    FfmpegFrameSourceFactory, FrameSource, FrameSourceFactory, StreamKey, StreamManager,
    StreamQuality, StreamStatusEvent, StreamStatusState, StreamSubscription,
};
