import test from 'node:test';
import assert from 'node:assert/strict';
import { ModalContinuityCoordinator } from '../web/js/live-stream.js';

function createHarness({ cardStates = {}, activeGrid = [], canResumeGrid = true } = {}) {
  const events = [];
  const gridStreams = new Map(activeGrid.map((s) => [s.cameraId, { ...s }]));
  const cards = new Map(Object.entries(cardStates).map(([id, state]) => [Number(id), state]));

  const coordinator = new ModalContinuityCoordinator({
    getCardState: (cameraId) => cards.get(Number(cameraId)) || 'snapshot',
    getActiveGridStreams: () => Array.from(gridStreams.values(), (s) => ({ ...s })),
    startModalHd: (cameraId) => {
      events.push(`startHd:${cameraId}`);
    },
    stopModalHd: (cameraId) => {
      events.push(`stopHd:${cameraId}`);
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
    canResumeGrid: () => canResumeGrid,
  });

  return { coordinator, events, gridStreams, cards };
}

test('preview-click on a live card opens Hd mode, pauses Grid streams, and starts Hd before stopping Grid', () => {
  const { coordinator, events, gridStreams } = createHarness({
    cardStates: { 1: 'live', 2: 'connecting' },
    activeGrid: [
      { cameraId: 1, yolo: false },
      { cameraId: 2, yolo: true },
    ],
  });

  const result = coordinator.openModal({ cameraId: 1, intent: 'preview-click' });

  assert.deepEqual(result, { mode: 'hd', bridgeFromCard: true });
  assert.equal(gridStreams.size, 0);
  assert.deepEqual(events, [
    'startHd:1',
    'pauseGrid:1',
    'pauseGrid:2',
  ]);
});

test('preview-click on a connecting card opens Hd mode and pauses background Grid streams', () => {
  const { coordinator, events } = createHarness({
    cardStates: { 1: 'connecting', 2: 'live' },
    activeGrid: [
      { cameraId: 1, yolo: false },
      { cameraId: 2, yolo: false },
    ],
  });

  const result = coordinator.openModal({ cameraId: 1, intent: 'preview-click' });

  assert.deepEqual(result, { mode: 'hd', bridgeFromCard: true });
  assert.deepEqual(events, [
    'startHd:1',
    'pauseGrid:1',
    'pauseGrid:2',
  ]);
});

test('preview-click on a snapshot card opens Snapshot mode without pausing Grid streams', () => {
  const { coordinator, events, gridStreams } = createHarness({
    cardStates: { 1: 'snapshot', 2: 'live' },
    activeGrid: [{ cameraId: 2, yolo: false }],
  });

  const result = coordinator.openModal({ cameraId: 1, intent: 'preview-click' });

  assert.deepEqual(result, { mode: 'snapshot', bridgeFromCard: false });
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
    bridgeFromCard: false,
  });
  assert.equal(g2.size, 2);
  assert.deepEqual(e2, []);
});

test('closing modal while live or connecting restores paused Grid streams before stopping Hd', () => {
  const { coordinator, events } = createHarness({
    cardStates: { 1: 'live', 2: 'live' },
    activeGrid: [
      { cameraId: 1, yolo: false },
      { cameraId: 2, yolo: true },
    ],
  });

  coordinator.openModal({ cameraId: 1, intent: 'preview-click' });
  events.length = 0;

  const restored = coordinator.closeModal({ modalState: 'connecting' });

  assert.deepEqual(restored, [
    { cameraId: 1, yolo: false },
    { cameraId: 2, yolo: true },
  ]);
  assert.deepEqual(events, [
    'startGrid:1:yolo=false',
    'startGrid:2:yolo=true',
    'stopHd:1',
  ]);
});

test('closing modal keeps modal camera streaming in Grid even if live was started inside modal', () => {
  const { coordinator, events } = createHarness({
    cardStates: { 1: 'snapshot', 2: 'live' },
    activeGrid: [{ cameraId: 2, yolo: false }],
  });

  coordinator.openModal({ cameraId: 1, intent: 'preview-click' });
  coordinator.startModalLive();
  assert.deepEqual(events, [
    'startHd:1',
    'pauseGrid:2',
  ]);

  events.length = 0;
  const restored = coordinator.closeModal({ modalState: 'live' });

  assert.deepEqual(restored, [
    { cameraId: 2, yolo: false },
    { cameraId: 1, yolo: false },
  ]);
  assert.deepEqual(events, [
    'startGrid:2:yolo=false',
    'startGrid:1:yolo=false',
    'stopHd:1',
  ]);
});

test('explicit stop inside modal prevents restarting modal camera in Grid while resuming other paused Grid cameras', () => {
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
  assert.deepEqual(events, ['stopHd:1']);

  events.length = 0;
  const restored = coordinator.closeModal({ modalState: 'snapshot' });

  assert.deepEqual(restored, [{ cameraId: 2, yolo: true }]);
  assert.deepEqual(events, [
    'startGrid:2:yolo=true',
    'stopHd:1',
  ]);
});

test('restarting live inside modal after an explicit stop clears explicit stop flag for close', () => {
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

  const restored = coordinator.closeModal({ modalState: 'live' });

  assert.deepEqual(restored, [
    { cameraId: 1, yolo: false },
    { cameraId: 2, yolo: false },
  ]);
  assert.deepEqual(events, [
    'startGrid:1:yolo=false',
    'startGrid:2:yolo=false',
    'stopHd:1',
  ]);
});

test('closing modal does not resume Grid streams when canResumeGrid is false', () => {
  let resumeAllowed = true;
  const events = [];
  const coordinator = new ModalContinuityCoordinator({
    getCardState: () => 'live',
    getActiveGridStreams: () => [{ cameraId: 1, yolo: false }, { cameraId: 2, yolo: false }],
    startModalHd: (id) => events.push(`startHd:${id}`),
    stopModalHd: (id) => events.push(`stopHd:${id}`),
    pauseGridStream: (id) => events.push(`pauseGrid:${id}`),
    startGridStream: (id) => events.push(`startGrid:${id}`),
    canResumeGrid: () => resumeAllowed,
  });

  coordinator.openModal({ cameraId: 1, intent: 'preview-click' });
  resumeAllowed = false;
  events.length = 0;

  coordinator.closeModal({ modalState: 'live' });
  assert.deepEqual(events, ['stopHd:1']);
});

test('reset clears paused Grid and modal state', () => {
  const { coordinator, events } = createHarness({
    cardStates: { 1: 'live' },
    activeGrid: [{ cameraId: 1, yolo: false }],
  });

  coordinator.openModal({ cameraId: 1, intent: 'preview-click' });
  coordinator.reset();
  events.length = 0;

  const restored = coordinator.closeModal({ modalState: 'snapshot' });
  assert.deepEqual(restored, []);
  assert.deepEqual(events, []);
});
