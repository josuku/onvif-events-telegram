import test from 'node:test';
import assert from 'node:assert/strict';
import {
  RecordingSummaryCache,
  buildRecordingQueryTimestamp,
  computeSummaryLookbackDays,
  extractObjectBbox,
  formatBoundingBox,
  isEventWithinRecordingSummary,
  parseRecordingTimestamp,
  toLocalDateKey,
  toLocalTimeString,
} from '../web/js/event-helpers.js';
import {
  detectHorizontalSwipe,
  getAdjacentNavigation,
} from '../web/js/modal-nav.js';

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

test('RecordingSummaryCache caches per camera until cleared or wider lookback needed', async () => {
  const cache = new RecordingSummaryCache();
  let calls = 0;
  const fetcher = async (camId, days) => {
    calls += 1;
    return { cameraId: camId, days, total_files: 5 };
  };

  // Same lookback or narrower lookback hits cache
  const first = await cache.getOrFetch(1, 7, fetcher);
  const second = await cache.getOrFetch(1, 7, fetcher);
  assert.equal(calls, 1);
  assert.deepEqual(first, second);

  // Wider lookback triggers fresh fetch for that camera
  const wider = await cache.getOrFetch(1, 14, fetcher);
  assert.equal(calls, 2);
  assert.equal(wider.days, 14);

  // Narrower lookback after wider stays cached
  await cache.getOrFetch(1, 7, fetcher);
  assert.equal(calls, 2);

  // Clear invalidates cache
  cache.clear();
  await cache.getOrFetch(1, 7, fetcher);
  assert.equal(calls, 3);

  // Failures are also cached until cleared
  let failCalls = 0;
  const failingFetcher = async () => {
    failCalls += 1;
    throw new Error('Camera offline');
  };
  await assert.rejects(() => cache.getOrFetch(2, 7, failingFetcher), /Camera offline/);
  await assert.rejects(() => cache.getOrFetch(2, 7, failingFetcher), /Camera offline/);
  assert.equal(failCalls, 1);
});

test('getAdjacentNavigation and detectHorizontalSwipe handle list bounds and touch gestures', () => {
  const items = [{ id: 10 }, { id: 20 }, { id: 30 }];

  const first = getAdjacentNavigation(items, 0);
  assert.equal(first.hasPrev, false);
  assert.equal(first.hasNext, true);
  assert.equal(first.nextItem.id, 20);
  assert.equal(first.positionText, '1 / 3');

  const mid = getAdjacentNavigation(items, 1);
  assert.equal(mid.hasPrev, true);
  assert.equal(mid.hasNext, true);
  assert.equal(mid.prevItem.id, 10);
  assert.equal(mid.nextItem.id, 30);
  assert.equal(mid.positionText, '2 / 3');

  const last = getAdjacentNavigation(items, 2);
  assert.equal(last.hasPrev, true);
  assert.equal(last.hasNext, false);
  assert.equal(last.prevItem.id, 20);
  assert.equal(last.positionText, '3 / 3');

  assert.equal(getAdjacentNavigation([], 0).hasPrev, false);

  // Swiping left moves to next item; swiping right moves to prev item
  assert.equal(detectHorizontalSwipe(200, 100, 120, 110), 'next');
  assert.equal(detectHorizontalSwipe(120, 100, 210, 105), 'prev');
  // Small tap or vertical scroll ignored
  assert.equal(detectHorizontalSwipe(100, 100, 120, 105), null);
  assert.equal(detectHorizontalSwipe(100, 100, 160, 220), null);
});
