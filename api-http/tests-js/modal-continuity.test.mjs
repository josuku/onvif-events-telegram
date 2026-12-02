import test from 'node:test';
import assert from 'node:assert/strict';
import {
  LiveStreamClient,
  ModalContinuityCoordinator,
  STREAM_QUALITY,
} from '../web/js/live-stream.js';

function createHarness({ cardStates = {}, activeGrid = [], canResumeGrid = true } = {}) {
  const events = [];
  const gridStreams = new Map(activeGrid.map((s) => [s.cameraId, { ...s }]));
  const cards = new Map(Object.entries(cardStates).map(([id, state]) => [Number(id), state]));

  const coordinator = new ModalContinuityCoordinator({
    getCardState: (cameraId) => cards.get(Number(cameraId)) || 'snapshot',
    getActiveGridStreams: () => Array.from(gridStreams.values(), (s) => ({ ...s })),
    startModalStream: (cameraId, quality = STREAM_QUALITY.GRID, opts = {}) => {
      const yolo = Boolean(opts.yolo);
      events.push(`startModal:${cameraId}:${quality}:yolo=${yolo}`);
    },
    stopModalStream: (cameraId, quality = STREAM_QUALITY.GRID) => {
      events.push(`stopModal:${cameraId}:${quality}`);
      if (quality === STREAM_QUALITY.GRID) {
        gridStreams.delete(Number(cameraId));
        cards.set(Number(cameraId), 'snapshot');
      }
    },
    switchStreamQuality: (cameraId, fromQuality, toQuality, opts = {}) => {
      const yolo = Boolean(opts.yolo);
      events.push(`switchQuality:${cameraId}:${fromQuality}->${toQuality}:yolo=${yolo}`);
      if (fromQuality === STREAM_QUALITY.GRID) {
        gridStreams.delete(Number(cameraId));
      }
      if (toQuality === STREAM_QUALITY.GRID) {
        gridStreams.set(Number(cameraId), { cameraId: Number(cameraId), yolo });
        cards.set(Number(cameraId), 'connecting');
      }
    },
    pauseGridStream: (cameraId) => {
      events.push(`pauseGrid:${cameraId}`);
      gridStreams.delete(Number(cameraId));
      cards.set(Number(cameraId), 'snapshot');
    },
    startGridStream: (cameraId, opts = {}) => {
      const yolo = Boolean(opts.yolo);
      events.push(`startGrid:${cameraId}:yolo=${yolo}`);
      gridStreams.set(Number(cameraId), { cameraId: Number(cameraId), yolo });
      cards.set(Number(cameraId), 'connecting');
    },
    setStreamYolo: (cameraId, quality, enabled) => {
      events.push(`setYolo:${cameraId}:${quality}:${Boolean(enabled)}`);
    },
    canResumeGrid: () => canResumeGrid,
  });

  return { coordinator, events, gridStreams, cards };
}

test('preview-click on a live card reuses its active grid stream with zero reconnects and pauses only other grid cameras', () => {
  const { coordinator, events, gridStreams } = createHarness({
    cardStates: { 1: 'live', 2: 'connecting' },
    activeGrid: [
      { cameraId: 1, yolo: false },
      { cameraId: 2, yolo: true },
    ],
  });

  const result = coordinator.openModal({ cameraId: 1, intent: 'preview-click' });

  assert.deepEqual(result, {
    mode: 'live',
    quality: STREAM_QUALITY.GRID,
    initialState: 'live',
    bridgeFromCard: true,
  });
  assert.equal(gridStreams.has(1), true);
  assert.equal(gridStreams.has(2), false);
  assert.deepEqual(events, ['pauseGrid:2']);
});

test('preview-click on a connecting card reuses its pending grid stream and pauses only other grid cameras', () => {
  const { coordinator, events, gridStreams } = createHarness({
    cardStates: { 1: 'connecting', 2: 'live' },
    activeGrid: [
      { cameraId: 1, yolo: false },
      { cameraId: 2, yolo: false },
    ],
  });

  const result = coordinator.openModal({ cameraId: 1, intent: 'preview-click' });

  assert.deepEqual(result, {
    mode: 'live',
    quality: STREAM_QUALITY.GRID,
    initialState: 'connecting',
    bridgeFromCard: true,
  });
  assert.equal(gridStreams.has(1), true);
  assert.deepEqual(events, ['pauseGrid:2']);
});

test('preview-click on a snapshot card opens Snapshot mode without pausing Grid streams', () => {
  const { coordinator, events, gridStreams } = createHarness({
    cardStates: { 1: 'snapshot', 2: 'live' },
    activeGrid: [{ cameraId: 2, yolo: false }],
  });

  const result = coordinator.openModal({ cameraId: 1, intent: 'preview-click' });

  assert.deepEqual(result, {
    mode: 'snapshot',
    quality: STREAM_QUALITY.GRID,
    bridgeFromCard: false,
  });
  assert.equal(gridStreams.size, 1);
  assert.deepEqual(events, []);
});

test('explicit snapshot and detect intents on a live card honor their modes without pausing Grid', () => {
  const { coordinator: c1, events: e1, gridStreams: g1 } = createHarness({
    cardStates: { 1: 'live', 2: 'live' },
    activeGrid: [
      { cameraId: 1, yolo: false },
      { cameraId: 2, yolo: false },
    ],
  });
  assert.deepEqual(c1.openModal({ cameraId: 1, intent: 'snapshot' }), {
    mode: 'snapshot',
    quality: STREAM_QUALITY.GRID,
    bridgeFromCard: false,
  });
  assert.equal(g1.size, 2);
  assert.deepEqual(e1, []);

  const { coordinator: c2, events: e2, gridStreams: g2 } = createHarness({
    cardStates: { 1: 'live', 2: 'live' },
    activeGrid: [
      { cameraId: 1, yolo: false },
      { cameraId: 2, yolo: false },
    ],
  });
  assert.deepEqual(c2.openModal({ cameraId: 1, intent: 'detect' }), {
    mode: 'detect',
    quality: STREAM_QUALITY.GRID,
    bridgeFromCard: false,
  });
  assert.equal(g2.size, 2);
  assert.deepEqual(e2, []);
});

test('closing modal while live on grid keeps camera 1 running uninterrupted, resets modal YOLO, and resumes other grid cameras', () => {
  const { coordinator, events } = createHarness({
    cardStates: { 1: 'live', 2: 'live' },
    activeGrid: [
      { cameraId: 1, yolo: false },
      { cameraId: 2, yolo: true },
    ],
  });

  coordinator.openModal({ cameraId: 1, intent: 'preview-click' });
  events.length = 0;

  const closed = coordinator.closeModal({ modalState: 'live', modalYoloEnabled: true });

  assert.deepEqual(closed, {
    keptGridCameraId: 1,
    resumedCameras: [{ cameraId: 2, yolo: true }],
  });
  assert.deepEqual(events, [
    'startGrid:2:yolo=true',
    'setYolo:1:grid:false',
  ]);
});

test('starting live inside a snapshot modal defaults to grid quality and keeps camera live in grid on close without reconnects', () => {
  const { coordinator, events } = createHarness({
    cardStates: { 1: 'snapshot', 2: 'live' },
    activeGrid: [{ cameraId: 2, yolo: false }],
  });

  coordinator.openModal({ cameraId: 1, intent: 'preview-click' });
  coordinator.startModalLive();
  assert.deepEqual(events, [
    'startModal:1:grid:yolo=false',
    'pauseGrid:2',
  ]);

  events.length = 0;
  const closed = coordinator.closeModal({ modalState: 'live', modalYoloEnabled: false });

  assert.deepEqual(closed, {
    keptGridCameraId: 1,
    resumedCameras: [{ cameraId: 2, yolo: false }],
  });
  assert.deepEqual(events, ['startGrid:2:yolo=false']);
});

test('switching quality inside modal uses non-overlapping switchQuality and hands back hd->grid on close', () => {
  const { coordinator, events } = createHarness({
    cardStates: { 1: 'live', 2: 'live' },
    activeGrid: [
      { cameraId: 1, yolo: false },
      { cameraId: 2, yolo: true },
    ],
  });

  coordinator.openModal({ cameraId: 1, intent: 'preview-click' });
  events.length = 0;

  assert.equal(coordinator.switchModalQuality(STREAM_QUALITY.HD, { yolo: true }), true);
  assert.deepEqual(events, ['switchQuality:1:grid->hd:yolo=true']);

  events.length = 0;
  const closed = coordinator.closeModal({ modalState: 'live', modalYoloEnabled: true });
  assert.deepEqual(closed, {
    keptGridCameraId: 1,
    resumedCameras: [{ cameraId: 2, yolo: true }],
  });
  assert.deepEqual(events, [
    'startGrid:2:yolo=true',
    'switchQuality:1:hd->grid:yolo=false',
  ]);
});

test('switching grid->hd->grid inside modal then closing keeps camera 1 running without extra restart', () => {
  const { coordinator, events } = createHarness({
    cardStates: { 1: 'live', 2: 'live' },
    activeGrid: [
      { cameraId: 1, yolo: false },
      { cameraId: 2, yolo: false },
    ],
  });

  coordinator.openModal({ cameraId: 1, intent: 'preview-click' });
  coordinator.switchModalQuality(STREAM_QUALITY.HD, { yolo: false });
  coordinator.switchModalQuality(STREAM_QUALITY.GRID, { yolo: false });
  events.length = 0;

  const closed = coordinator.closeModal({ modalState: 'live', modalYoloEnabled: false });
  assert.deepEqual(closed, {
    keptGridCameraId: 1,
    resumedCameras: [{ cameraId: 2, yolo: false }],
  });
  assert.deepEqual(events, ['startGrid:2:yolo=false']);
});

test('explicit stop inside modal stops active quality and prevents keeping modal camera on close while resuming others', () => {
  const { coordinator, events } = createHarness({
    cardStates: { 1: 'live', 2: 'live' },
    activeGrid: [
      { cameraId: 1, yolo: false },
      { cameraId: 2, yolo: true },
    ],
  });

  coordinator.openModal({ cameraId: 1, intent: 'preview-click' });
  events.length = 0;

  coordinator.stopModalLive({ explicit: true });
  assert.deepEqual(events, ['stopModal:1:grid']);

  events.length = 0;
  const closed = coordinator.closeModal({ modalState: 'snapshot' });

  assert.deepEqual(closed, {
    keptGridCameraId: null,
    resumedCameras: [{ cameraId: 2, yolo: true }],
  });
  assert.deepEqual(events, ['startGrid:2:yolo=true']);
});

test('restarting live inside modal after explicit stop clears explicit stop flag for close', () => {
  const { coordinator, events } = createHarness({
    cardStates: { 1: 'live', 2: 'live' },
    activeGrid: [
      { cameraId: 1, yolo: false },
      { cameraId: 2, yolo: false },
    ],
  });

  coordinator.openModal({ cameraId: 1, intent: 'preview-click' });
  coordinator.stopModalLive({ explicit: true });
  coordinator.startModalLive();
  events.length = 0;

  const closed = coordinator.closeModal({ modalState: 'live' });

  assert.deepEqual(closed, {
    keptGridCameraId: 1,
    resumedCameras: [{ cameraId: 2, yolo: false }],
  });
  assert.deepEqual(events, ['startGrid:2:yolo=false']);
});

test('closing modal when canResumeGrid is false stops modal stream and does not resume paused grid cameras', () => {
  let resumeAllowed = true;
  const events = [];
  const coordinator = new ModalContinuityCoordinator({
    getCardState: () => 'live',
    getActiveGridStreams: () => [{ cameraId: 1, yolo: false }, { cameraId: 2, yolo: false }],
    startModalStream: (id, q) => events.push(`startModal:${id}:${q}`),
    stopModalStream: (id, q) => events.push(`stopModal:${id}:${q}`),
    switchStreamQuality: (id, fromQ, toQ) => events.push(`switchQuality:${id}:${fromQ}->${toQ}`),
    pauseGridStream: (id) => events.push(`pauseGrid:${id}`),
    startGridStream: (id) => events.push(`startGrid:${id}`),
    canResumeGrid: () => resumeAllowed,
  });

  coordinator.openModal({ cameraId: 1, intent: 'preview-click' });
  coordinator.switchModalQuality(STREAM_QUALITY.HD, { yolo: false });
  resumeAllowed = false;
  events.length = 0;

  const closed = coordinator.closeModal({ modalState: 'live' });
  assert.deepEqual(closed, { keptGridCameraId: null, resumedCameras: [] });
  assert.deepEqual(events, ['stopModal:1:hd']);
});

test('reset clears paused Grid and modal state', () => {
  const { coordinator, events } = createHarness({
    cardStates: { 1: 'live' },
    activeGrid: [{ cameraId: 1, yolo: false }],
  });

  coordinator.openModal({ cameraId: 1, intent: 'preview-click' });
  coordinator.reset();
  events.length = 0;

  const closed = coordinator.closeModal({ modalState: 'snapshot' });
  assert.deepEqual(closed, { keptGridCameraId: null, resumedCameras: [] });
  assert.deepEqual(events, []);
});

test('LiveStreamClient.switchQuality keeps WebSocket open and sends stop before play', () => {
  const sent = [];
  let closedCount = 0;

  class FakeWebSocket {
    static CONNECTING = 0;
    static OPEN = 1;
    static CLOSING = 2;
    static CLOSED = 3;

    constructor(url) {
      this.url = url;
      this.readyState = FakeWebSocket.OPEN;
      this.binaryType = 'arraybuffer';
      this.listeners = new Map();
    }

    addEventListener(type, fn) {
      if (!this.listeners.has(type)) this.listeners.set(type, []);
      this.listeners.get(type).push(fn);
    }

    send(data) {
      sent.push(JSON.parse(data));
    }

    close() {
      closedCount += 1;
      this.readyState = FakeWebSocket.CLOSED;
    }
  }

  const prevWebSocket = globalThis.WebSocket;
  globalThis.WebSocket = FakeWebSocket;
  try {
    const client = new LiveStreamClient({
      buildUrl: () => 'ws://localhost/api/v1/stream/ws',
    });

    client.play(1, STREAM_QUALITY.GRID, { yolo: false });
    sent.length = 0;

    client.switchQuality(1, STREAM_QUALITY.GRID, STREAM_QUALITY.HD, { yolo: true });

    assert.equal(closedCount, 0);
    assert.equal(client.isActive(1, STREAM_QUALITY.GRID), false);
    assert.equal(client.isActive(1, STREAM_QUALITY.HD), true);
    assert.deepEqual(sent, [
      { type: 'stop', camera_id: 1, quality: 'grid' },
      { type: 'play', camera_id: 1, quality: 'hd', yolo: true },
    ]);
  } finally {
    globalThis.WebSocket = prevWebSocket;
  }
});
