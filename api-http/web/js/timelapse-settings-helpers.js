export const TIMELAPSE_LIMITS = {
  minIntervalMinutes: 5,
  maxIntervalMinutes: 180,
  minTargetDurationSeconds: 3,
  maxTargetDurationSeconds: 60,
  intervalPresets: [15, 30, 60],
};

export function normalizeTimelapseConfig(raw = {}) {
  const cfg = raw && typeof raw === 'object' ? raw : {};
  return {
    enable: Boolean(cfg.enable ?? false),
    send_in_daily_report: cfg.send_in_daily_report === undefined ? true : Boolean(cfg.send_in_daily_report),
    interval_minutes: Number.isFinite(Number(cfg.interval_minutes))
      ? Number(cfg.interval_minutes)
      : 30,
    target_duration_per_camera_seconds: Number.isFinite(Number(cfg.target_duration_per_camera_seconds))
      ? Number(cfg.target_duration_per_camera_seconds)
      : 10,
    retention_days: Number.isFinite(Number(cfg.retention_days))
      ? Number(cfg.retention_days)
      : 7,
  };
}

export function validateTimelapseSettings(input = {}) {
  const interval = Number(input.interval_minutes);
  if (
    !Number.isInteger(interval) ||
    interval < TIMELAPSE_LIMITS.minIntervalMinutes ||
    interval > TIMELAPSE_LIMITS.maxIntervalMinutes
  ) {
    return {
      valid: false,
      field: 'interval_minutes',
      error: `Capture interval must be an integer between ${TIMELAPSE_LIMITS.minIntervalMinutes} and ${TIMELAPSE_LIMITS.maxIntervalMinutes} minutes.`,
    };
  }

  const targetDuration = Number(input.target_duration_per_camera_seconds);
  if (
    !Number.isInteger(targetDuration) ||
    targetDuration < TIMELAPSE_LIMITS.minTargetDurationSeconds ||
    targetDuration > TIMELAPSE_LIMITS.maxTargetDurationSeconds
  ) {
    return {
      valid: false,
      field: 'target_duration_per_camera_seconds',
      error: `Target duration per camera must be an integer between ${TIMELAPSE_LIMITS.minTargetDurationSeconds} and ${TIMELAPSE_LIMITS.maxTargetDurationSeconds} seconds.`,
    };
  }

  const retentionDays = Number(input.retention_days);
  if (!Number.isInteger(retentionDays) || retentionDays < 0) {
    return {
      valid: false,
      field: 'retention_days',
      error: 'Timelapse retention days must be a non-negative integer (0 = delete after Telegram delivery).',
    };
  }

  return {
    valid: true,
    value: {
      enable: Boolean(input.enable),
      send_in_daily_report: Boolean(input.send_in_daily_report),
      interval_minutes: interval,
      target_duration_per_camera_seconds: targetDuration,
      retention_days: retentionDays,
    },
  };
}
