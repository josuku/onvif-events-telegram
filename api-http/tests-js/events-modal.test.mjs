import test from 'node:test';
import assert from 'node:assert/strict';
import {
  buildRecordingQueryTimestamp,
  computeSummaryLookbackDays,
  extractObjectBbox,
  formatBoundingBox,
  isEventWithinRecordingSummary,
  parseRecordingTimestamp,
  toLocalDateKey,
  toLocalTimeString,
} from '../web/js/event-helpers.js';

test('isEventWithinRecordingSummary enables link only when total_files > 0 and local date is within [first_begin, last_end]', () => {
  const summary = {
    total_files: 12,
    total_size_mb: 245.5,
    first_begin: '2026-12-01 08:00:00',
    last_end: '2026-12-03 20:00:00',
  };

  // Construct an event on 2026-12-02 14:15:30 in local time, serialized as UTC ISO
  const inRangeLocal = new Date(2026, 11, 2, 14, 15, 30);
  assert.equal(
    isEventWithinRecordingSummary(inRangeLocal.toISOString(), summary).available,
    true
  );

  // Boundary start day (even earlier in the same local day)
  const startDayLocal = new Date(2026, 11, 1, 1, 0, 0);
  assert.equal(
    isEventWithinRecordingSummary(startDayLocal.toISOString(), summary).available,
    true
  );

  // Before first_begin date
  const beforeLocal = new Date(2026, 10, 30, 23, 59, 0);
  assert.equal(
    isEventWithinRecordingSummary(beforeLocal.toISOString(), summary).available,
    false
  );

  // After last_end date
  const afterLocal = new Date(2026, 11, 4, 0, 5, 0);
  assert.equal(
    isEventWithinRecordingSummary(afterLocal.toISOString(), summary).available,
    false
  );

  // Empty summary
  assert.equal(
    isEventWithinRecordingSummary(inRangeLocal.toISOString(), {
      total_files: 0,
      total_size_mb: 0,
      first_begin: null,
      last_end: null,
    }).available,
    false
  );
});

test('parseRecordingTimestamp supports both ISO8601 UTC and space-separated camera timestamps', () => {
  const iso = parseRecordingTimestamp('2026-12-03T18:30:00Z');
  assert.ok(iso instanceof Date && !Number.isNaN(iso.getTime()));
  assert.equal(iso.toISOString(), '2026-12-03T18:30:00.000Z');

  const space = parseRecordingTimestamp('2026-12-03 09:05:07');
  assert.ok(space instanceof Date && !Number.isNaN(space.getTime()));
  assert.equal(toLocalDateKey(space), '2026-12-03');
  assert.equal(toLocalTimeString(space), '09:05:07');
});

test('computeSummaryLookbackDays scales lookback to cover older events with minimum 7 days', () => {
  const nowMs = Date.UTC(2026, 11, 20, 12, 0, 0);
  const recent = new Date(nowMs - 2 * 86_400_000).toISOString();
  assert.equal(computeSummaryLookbackDays(recent, nowMs), 7);

  const older = new Date(nowMs - 14 * 86_400_000).toISOString();
  assert.equal(computeSummaryLookbackDays(older, nowMs), 15);
});

test('buildRecordingQueryTimestamp normalizes date and optional HH:MM / HH:MM:SS time', () => {
  assert.equal(buildRecordingQueryTimestamp('2026-12-03', ''), '2026-12-03');
  assert.equal(buildRecordingQueryTimestamp('2026-12-03', '14:05'), '2026-12-03T14:05:00');
  assert.equal(buildRecordingQueryTimestamp('2026-12-03', '14:05:29'), '2026-12-03T14:05:29');
});

test('formatBoundingBox formats object bbox coordinates cleanly', () => {
  assert.equal(
    formatBoundingBox({ x1: 10.4, y1: 20.6, x2: 200, y2: 180.1 }),
    '[10, 21, 200, 180]'
  );
  assert.equal(formatBoundingBox(null), '—');
});

test('extractObjectBbox normalizes flat, nested, and array bboxes and rejects invalid ones', () => {
  assert.deepEqual(
    extractObjectBbox({ class: 'person', confidence: 0.9, x1: 10, y1: 20, x2: 110, y2: 220 }),
    [10, 20, 110, 220]
  );
  assert.deepEqual(
    extractObjectBbox({ bbox: { x1: 5, y1: 15, x2: 55, y2: 95 } }),
    [5, 15, 55, 95]
  );
  assert.deepEqual(
    extractObjectBbox({ bbox: [1, 2, 30, 40] }),
    [1, 2, 30, 40]
  );
  assert.equal(extractObjectBbox({ x1: 100, y1: 20, x2: 50, y2: 220 }), null);
  assert.equal(extractObjectBbox({ x1: 10, y1: 20, x2: Number.NaN, y2: 50 }), null);
  assert.equal(extractObjectBbox(null), null);
});
