import test from 'node:test';
import assert from 'node:assert/strict';
import {
  TIMELAPSE_LIMITS,
  normalizeTimelapseConfig,
  validateTimelapseSettings,
} from '../web/js/timelapse-settings-helpers.js';

test('normalizeTimelapseConfig applies ADR-012 defaults when fields are absent', () => {
  assert.deepEqual(normalizeTimelapseConfig(), {
    enable: false,
    send_in_daily_report: true,
    interval_minutes: 30,
    target_duration_per_camera_seconds: 10,
    retention_days: 7,
  });

  assert.deepEqual(
    normalizeTimelapseConfig({
      enable: true,
      send_in_daily_report: false,
      interval_minutes: 15,
      target_duration_per_camera_seconds: 20,
      retention_days: 0,
    }),
    {
      enable: true,
      send_in_daily_report: false,
      interval_minutes: 15,
      target_duration_per_camera_seconds: 20,
      retention_days: 0,
    }
  );
});

test('validateTimelapseSettings enforces interval (5..=180), duration (3..=60), and retention (>=0)', () => {
  assert.deepEqual(TIMELAPSE_LIMITS.intervalPresets, [15, 30, 60]);

  const ok = validateTimelapseSettings({
    enable: true,
    send_in_daily_report: false,
    interval_minutes: 15,
    target_duration_per_camera_seconds: 10,
    retention_days: 0,
  });
  assert.equal(ok.valid, true);
  assert.equal(ok.value.interval_minutes, 15);
  assert.equal(ok.value.retention_days, 0);

  const lowInterval = validateTimelapseSettings({
    enable: true,
    send_in_daily_report: true,
    interval_minutes: 4,
    target_duration_per_camera_seconds: 10,
    retention_days: 7,
  });
  assert.equal(lowInterval.valid, false);
  assert.equal(lowInterval.field, 'interval_minutes');

  const highInterval = validateTimelapseSettings({
    enable: true,
    send_in_daily_report: true,
    interval_minutes: 181,
    target_duration_per_camera_seconds: 10,
    retention_days: 7,
  });
  assert.equal(highInterval.valid, false);
  assert.equal(highInterval.field, 'interval_minutes');

  const lowDuration = validateTimelapseSettings({
    enable: true,
    send_in_daily_report: true,
    interval_minutes: 30,
    target_duration_per_camera_seconds: 2,
    retention_days: 7,
  });
  assert.equal(lowDuration.valid, false);
  assert.equal(lowDuration.field, 'target_duration_per_camera_seconds');

  const highDuration = validateTimelapseSettings({
    enable: true,
    send_in_daily_report: true,
    interval_minutes: 30,
    target_duration_per_camera_seconds: 61,
    retention_days: 7,
  });
  assert.equal(highDuration.valid, false);
  assert.equal(highDuration.field, 'target_duration_per_camera_seconds');

  const negativeRetention = validateTimelapseSettings({
    enable: true,
    send_in_daily_report: true,
    interval_minutes: 30,
    target_duration_per_camera_seconds: 10,
    retention_days: -1,
  });
  assert.equal(negativeRetention.valid, false);
  assert.equal(negativeRetention.field, 'retention_days');
});
