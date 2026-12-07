pub mod auth_service;
pub mod camera_service;
pub mod config_service;
pub mod daily_report_service;
pub mod dtos;
pub mod event_persister;
pub mod event_service;
pub mod media_service;
pub mod playback_cache;
pub mod stream_manager;
pub mod timelapse_service;

pub use auth_service::{AuthError, AuthService};
pub use camera_service::CameraService;
pub use config_service::ConfigService;
pub use daily_report_service::DailyReportService;
pub use dtos::*;
pub use event_persister::EventPersister;
pub use event_service::{EventService, EventServiceError};
pub use media_service::{
    DetectionOutcome, ExportedClip, MAX_TIMELINE_SPAN_HOURS, MediaService, MediaServiceError,
    PlaybackWindowFile, PlaybackWindowRequest, clamp_playback_window,
};
pub use playback_cache::{FfmpegMediaTranscoder, MediaTranscoder, PlaybackCache};
pub use stream_manager::{
    FfmpegFrameSourceFactory, FrameSource, FrameSourceFactory, StreamKey, StreamManager,
    StreamQuality, StreamStatusEvent, StreamStatusState, StreamSubscription,
};
pub use timelapse_service::{
    FfmpegTimelapseEncoder, TimelapseCameraInput, TimelapseCaptureSummary, TimelapseEncodeResult,
    TimelapseEncoder, TimelapseFrameInput, TimelapseRetentionResult, TimelapseService,
};
