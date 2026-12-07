export const TIMELAPSE_LIMITS = {
  minIntervalMinutes: 5,
  maxIntervalMinutes: 180,
  minTargetDurationSeconds: 3,
  maxTargetDurationSeconds: 60,
  intervalPresets: [15, 30, 60],
};

function parseStrictInteger(value) {
  if (typeof value === 'number') {
    return Number.isInteger(value) ? value : Number.NaN;
  }
  if (typeof value === 'string') {
    const trimmed = value.trim();
    if (!/^-?\d+$/.test(trimmed)) {
      return Number.NaN;
    }
    const parsed = Number(trimmed);
    return Number.isSafeInteger(parsed) ? parsed : Number.NaN;
  }
  return Number.NaN;
}

export function normalizeTimelapseConfig(raw = {}) {
  const cfg = raw && typeof raw === 'object' ? raw : {};
  const interval = parseStrictInteger(cfg.interval_minutes);
  const targetDuration = parseStrictInteger(cfg.target_duration_per_camera_seconds);
  const retentionDays = parseStrictInteger(cfg.retention_days);
  return {
    enable: Boolean(cfg.enable ?? false),
    send_in_daily_report: cfg.send_in_daily_report === undefined ? true : Boolean(cfg.send_in_daily_report),
    interval_minutes: Number.isInteger(interval) ? interval : 30,
    target_duration_per_camera_seconds: Number.isInteger(targetDuration) ? targetDuration : 10,
    retention_days: Number.isInteger(retentionDays) ? retentionDays : 7,
  };
}

export function validateTimelapseSettings(input = {}) {
  const interval = parseStrictInteger(input.interval_minutes);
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

  const targetDuration = parseStrictInteger(input.target_duration_per_camera_seconds);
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

  const retentionDays = parseStrictInteger(input.retention_days);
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
