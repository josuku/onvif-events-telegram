import test from 'node:test';
import assert from 'node:assert/strict';
import { RecordingTimeline, resolveTimelinePointerRatio } from '../web/js/recording-timeline.js';
import {
  dockElementToSlot,
  formatRecordingFullscreenMeta,
  mapPlayerStateToFullscreenLiveState,
  restoreDockedElement,
} from '../web/js/recording-fullscreen.js';

test('resolveTimelinePointerRatio maps clientX in normal mode and clientY in 90deg rotated portrait mode', () => {
  const normalRect = { left: 100, top: 500, width: 400, height: 44 };
  assert.equal(resolveTimelinePointerRatio(100, 520, normalRect, false), 0);
  assert.equal(resolveTimelinePointerRatio(300, 520, normalRect, false), 0.5);
  assert.equal(resolveTimelinePointerRatio(500, 520, normalRect, false), 1);
  assert.equal(resolveTimelinePointerRatio(50, 520, normalRect, false), 0);
  assert.equal(resolveTimelinePointerRatio(600, 520, normalRect, false), 1);

  // When rotated 90deg clockwise in portrait CSS fallback, horizontal track runs top->bottom
  const rotatedRect = { left: 20, top: 100, width: 44, height: 600 };
  assert.equal(resolveTimelinePointerRatio(40, 100, rotatedRect, true), 0);
  assert.equal(resolveTimelinePointerRatio(40, 400, rotatedRect, true), 0.5);
  assert.equal(resolveTimelinePointerRatio(40, 700, rotatedRect, true), 1);
  assert.equal(resolveTimelinePointerRatio(40, 50, rotatedRect, true), 0);
  assert.equal(resolveTimelinePointerRatio(40, 900, rotatedRect, true), 1);

  assert.equal(resolveTimelinePointerRatio(0, 0, null, false), null);
  assert.equal(resolveTimelinePointerRatio(0, 0, { left: 0, top: 0, width: 0, height: 40 }, false), null);
  assert.equal(resolveTimelinePointerRatio(0, 0, { left: 0, top: 0, width: 40, height: 0 }, true), null);
});

test('mapPlayerStateToFullscreenLiveState enables auto-hide only during active playback', () => {
  assert.equal(mapPlayerStateToFullscreenLiveState('playing'), 'live');
  assert.equal(mapPlayerStateToFullscreenLiveState('paused'), 'paused');
  assert.equal(mapPlayerStateToFullscreenLiveState('loading'), 'paused');
  assert.equal(mapPlayerStateToFullscreenLiveState('error'), 'paused');
  assert.equal(mapPlayerStateToFullscreenLiveState('idle'), 'paused');
  assert.equal(mapPlayerStateToFullscreenLiveState(undefined), 'paused');
});

test('formatRecordingFullscreenMeta resolves camera name, date label, and HUD status badge', () => {
  const cameras = [
    { id: 1, name: 'Front Door' },
    { id: 2, name: 'Garage' },
  ];

  assert.deepEqual(
    formatRecordingFullscreenMeta({
      cameras,
      cameraId: '2',
      dateKey: '2026-12-05',
      playerState: 'playing',
    }),
    {
      cameraName: 'Garage',
      dateLabel: '2026-12-05',
      badgeState: 'live',
      badgeText: 'Playing',
    },
  );

  assert.deepEqual(
    formatRecordingFullscreenMeta({
      cameras,
      cameraId: '99',
      dateKey: '',
      playerState: 'loading',
    }),
    {
      cameraName: 'Recording',
      dateLabel: '',
      badgeState: 'connecting',
      badgeText: 'Loading...',
    },
  );

  assert.deepEqual(
    formatRecordingFullscreenMeta({
      cameras,
      cameraId: 1,
      dateKey: '2026-12-04',
      playerState: 'paused',
    }),
    {
      cameraName: 'Front Door',
      dateLabel: '2026-12-04',
      badgeState: 'snapshot',
      badgeText: 'Paused',
    },
  );

  assert.deepEqual(
    formatRecordingFullscreenMeta({
      cameras,
      cameraId: 1,
      dateKey: '2026-12-04',
      playerState: 'error',
    }),
    {
      cameraName: 'Front Door',
      dateLabel: '2026-12-04',
      badgeState: 'error',
      badgeText: 'Error',
    },
  );

  assert.deepEqual(
    formatRecordingFullscreenMeta({
      cameras,
      cameraId: 1,
      dateKey: '2026-12-04',
      playerState: 'idle',
    }),
    {
      cameraName: 'Front Door',
      dateLabel: '2026-12-04',
      badgeState: 'snapshot',
      badgeText: 'Ready',
    },
  );
});

function createMockContainer(name) {
  const children = [];
  const node = {
    name,
    children,
    parentElement: null,
    get nextSibling() {
      if (!this.parentElement) return null;
      const idx = this.parentElement.children.indexOf(this);
      return idx >= 0 && idx + 1 < this.parentElement.children.length
        ? this.parentElement.children[idx + 1]
        : null;
    },
    appendChild(child) {
      if (child.parentElement) {
        const oldIdx = child.parentElement.children.indexOf(child);
        if (oldIdx >= 0) child.parentElement.children.splice(oldIdx, 1);
      }
      child.parentElement = node;
      children.push(child);
      return child;
    },
    insertBefore(child, ref) {
      if (!ref) return node.appendChild(child);
      if (child.parentElement) {
        const oldIdx = child.parentElement.children.indexOf(child);
        if (oldIdx >= 0) child.parentElement.children.splice(oldIdx, 1);
      }
      const refIdx = children.indexOf(ref);
      child.parentElement = node;
      if (refIdx >= 0) {
        children.splice(refIdx, 0, child);
      } else {
        children.push(child);
      }
      return child;
    },
  };
  return node;
}

test('dockElementToSlot and restoreDockedElement preserve exact DOM order in timeline card', () => {
  const card = createMockContainer('timeline-card');
  const loadingBar = createMockContainer('loading');
  const timeline = createMockContainer('timeline');
  const clipBar = createMockContainer('clip-bar');
  const fullscreenSlot = createMockContainer('fullscreen-slot');

  card.appendChild(loadingBar);
  card.appendChild(timeline);
  card.appendChild(clipBar);

  const dockRecord = dockElementToSlot(timeline, fullscreenSlot);
  assert.equal(fullscreenSlot.children.includes(timeline), true);
  assert.equal(card.children.includes(timeline), false);
  assert.deepEqual(card.children, [loadingBar, clipBar]);

  // Idempotent second dock keeps original home parent/nextSibling
  const secondRecord = dockElementToSlot(timeline, fullscreenSlot, dockRecord);
  assert.equal(secondRecord, dockRecord);

  // Restoring returns timeline strictly before clipBar
  const restored = restoreDockedElement(dockRecord);
  assert.equal(restored, true);
  assert.deepEqual(card.children, [loadingBar, timeline, clipBar]);
  assert.equal(fullscreenSlot.children.length, 0);

  // Second restore is a safe no-op
  assert.equal(restoreDockedElement(null), false);
});

test('RecordingTimeline.bindClipHandleEvents notifies onScrubStart and onScrubEnd across drag lifecycle', () => {
  const listeners = new Map();
  const classes = new Set();
  const handleEl = {
    classList: {
      add: (c) => classes.add(c),
      remove: (c) => classes.delete(c),
    },
    addEventListener: (type, fn) => {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(fn);
    },
    setPointerCapture: () => {},
  };

  const scrubEvents = [];
  const timeline = Object.create(RecordingTimeline.prototype);
  timeline.clipMode = true;
  timeline.clipRange = { startMs: 1000, endMs: 5000 };
  timeline.activeDragEdge = null;
  timeline.activePointerId = null;
  timeline.hideTooltip = () => {};
  timeline.onScrubStart = (info) => scrubEvents.push({ type: 'start', ...info });
  timeline.onScrubEnd = (info) => scrubEvents.push({ type: 'end', ...info });

  timeline.bindClipHandleEvents(handleEl, 'start');

  for (const fn of listeners.get('pointerdown') || []) {
    fn({
      pointerType: 'mouse',
      button: 0,
      pointerId: 7,
      preventDefault: () => {},
      stopPropagation: () => {},
    });
  }
  assert.equal(classes.has('dragging'), true);
  assert.deepEqual(scrubEvents, [{ type: 'start', edge: 'start', pointerId: 7 }]);

  for (const fn of listeners.get('lostpointercapture') || []) {
    fn();
  }
  assert.equal(classes.has('dragging'), false);
  assert.deepEqual(scrubEvents, [
    { type: 'start', edge: 'start', pointerId: 7 },
    { type: 'end', edge: 'start' },
  ]);
});

