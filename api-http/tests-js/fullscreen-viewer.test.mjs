import test from 'node:test';
import assert from 'node:assert/strict';
import { AutoPauseController, FullscreenViewerController } from '../web/js/live-stream.js';

function createFakeTimers() {
  let nextId = 1;
  const timers = new Map();
  return {
    setTimer(fn, ms) {
      const id = nextId++;
      timers.set(id, { fn, ms });
      return id;
    },
    clearTimer(id) {
      timers.delete(id);
    },
    runAll() {
      for (const [id, entry] of Array.from(timers.entries())) {
        timers.delete(id);
        entry.fn();
      }
    },
    pendingCount() {
      return timers.size;
    },
  };
}

function createHarness(overrides = {}) {
  const events = [];
  const stateSnapshots = [];
  const timers = createFakeTimers();
  let fullscreenEl = null;
  let portrait = overrides.portrait ?? true;

  const targetEl = { id: 'viewport' };

  const controller = new FullscreenViewerController({
    isFullscreenSupported: overrides.isFullscreenSupported ?? (() => true),
    requestFullscreen:
      overrides.requestFullscreen ??
      (async (el) => {
        events.push(`requestFullscreen:${el.id}`);
        fullscreenEl = el;
      }),
    exitFullscreen:
      overrides.exitFullscreen ??
      (async () => {
        events.push('exitFullscreen');
        fullscreenEl = null;
      }),
    getFullscreenElement: overrides.getFullscreenElement ?? (() => fullscreenEl),
    shouldLockOrientation: overrides.shouldLockOrientation ?? (() => true),
    lockOrientation:
      overrides.lockOrientation ??
      (async (mode) => {
        events.push(`lockOrientation:${mode}`);
      }),
    unlockOrientation:
      overrides.unlockOrientation ??
      (() => {
        events.push('unlockOrientation');
      }),
    isPortraitViewport: () => portrait,
    setScrollLock: (locked) => {
      events.push(`scrollLock:${locked}`);
    },
    onStateChange: (state) => {
      stateSnapshots.push({ ...state });
    },
    onExternalExit: ({ origin }) => {
      events.push(`externalExit:${origin}`);
    },
    hudHideDelayMs: overrides.hudHideDelayMs ?? 3000,
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
  });

  return {
    controller,
    events,
    stateSnapshots,
    timers,
    targetEl,
    setPortrait(val) {
      portrait = val;
    },
    simulateExternalFullscreenExit() {
      fullscreenEl = null;
      controller.handleFullscreenChange();
    },
  };
}

test('enters native fullscreen, locks landscape on small/coarse viewport, and unlocks on exit', async () => {
  const { controller, events, targetEl } = createHarness({
    lockOrientation: async (mode) => {
      events.push(`lockOrientation:${mode}`);
      throw new Error('NotSupportedError');
    },
  });

  const entered = await controller.enter({
    element: targetEl,
    origin: 'modal',
    liveState: 'snapshot',
  });

  assert.equal(entered.active, true);
  assert.equal(entered.mode, 'native');
  assert.equal(entered.rotated, false);
  assert.equal(entered.origin, 'modal');
  assert.deepEqual(events, ['requestFullscreen:viewport', 'lockOrientation:landscape']);

  events.length = 0;
  const exited = await controller.exit();
  assert.deepEqual(exited, { exited: true, origin: 'modal' });
  assert.equal(controller.active, false);
  assert.equal(controller.mode, 'none');
  assert.deepEqual(events, ['unlockOrientation', 'exitFullscreen']);
});

test('skips orientation lock on desktop viewports', async () => {
  const { controller, events, targetEl } = createHarness({
    shouldLockOrientation: () => false,
  });

  await controller.enter({ element: targetEl, origin: 'modal', liveState: 'snapshot' });
  assert.deepEqual(events, ['requestFullscreen:viewport']);
});

test('syncs cleanly on external fullscreenchange exit (Escape / OS back) with origin', async () => {
  const { controller, events, targetEl, simulateExternalFullscreenExit } = createHarness();

  await controller.enter({
    element: targetEl,
    origin: 'card-fullscreen',
    liveState: 'live',
  });
  events.length = 0;

  simulateExternalFullscreenExit();

  assert.equal(controller.active, false);
  assert.equal(controller.mode, 'none');
  assert.deepEqual(events, ['unlockOrientation', 'externalExit:card-fullscreen']);
});

test('falls back to CSS fullscreen with 90deg portrait rotation when Fullscreen API is unavailable or rejected', async () => {
  const { controller, events, targetEl, setPortrait } = createHarness({
    isFullscreenSupported: () => false,
    portrait: true,
  });

  const entered = await controller.enter({
    element: targetEl,
    origin: 'card-fullscreen',
    liveState: 'live',
  });

  assert.equal(entered.active, true);
  assert.equal(entered.mode, 'css');
  assert.equal(entered.rotated, true);
  assert.deepEqual(events, ['scrollLock:true']);

  // Physical rotation to landscape resets rotation to 0deg
  setPortrait(false);
  controller.handleViewportResize();
  assert.equal(controller.rotated, false);

  // Rotating back to portrait re-applies 90deg rotation
  setPortrait(true);
  controller.handleViewportResize();
  assert.equal(controller.rotated, true);

  events.length = 0;
  const exited = await controller.exit();
  assert.deepEqual(exited, { exited: true, origin: 'card-fullscreen' });
  assert.equal(controller.active, false);
  assert.equal(controller.rotated, false);
  assert.deepEqual(events, ['scrollLock:false']);
});

test('falls back to CSS fullscreen when requestFullscreen rejects', async () => {
  const { controller, events, targetEl } = createHarness({
    isFullscreenSupported: () => true,
    requestFullscreen: async () => {
      throw new Error('Fullscreen disallowed');
    },
    portrait: false,
  });

  const entered = await controller.enter({
    element: targetEl,
    origin: 'modal',
    liveState: 'snapshot',
  });

  assert.equal(entered.active, true);
  assert.equal(entered.mode, 'css');
  assert.equal(entered.rotated, false);
  assert.deepEqual(events, ['scrollLock:true']);
});

test('auto-hides HUD after 3s during live playback, reveals on interaction, and stays visible in non-live states', async () => {
  const { controller, timers, targetEl } = createHarness({ hudHideDelayMs: 3000 });

  // Snapshot mode: HUD stays visible, no timer scheduled
  await controller.enter({ element: targetEl, origin: 'modal', liveState: 'snapshot' });
  assert.equal(controller.hudVisible, true);
  assert.equal(timers.pendingCount(), 0);

  // Transition to live: HUD timer starts and hides HUD after 3s
  controller.setLiveState('live');
  assert.equal(controller.hudVisible, true);
  assert.equal(timers.pendingCount(), 1);
  timers.runAll();
  assert.equal(controller.hudVisible, false);

  // Tap / pointer / focus reveals HUD and restarts timer
  controller.notifyHudInteraction();
  assert.equal(controller.hudVisible, true);
  assert.equal(timers.pendingCount(), 1);

  // Error or stopped state cancels timer and keeps HUD visible
  timers.runAll();
  assert.equal(controller.hudVisible, false);
  controller.setLiveState('error');
  assert.equal(controller.hudVisible, true);
  assert.equal(timers.pendingCount(), 0);
});

test('exit() is a no-op when fullscreen is inactive', async () => {
  const { controller, events } = createHarness();
  const res = await controller.exit();
  assert.deepEqual(res, { exited: false, origin: 'modal' });
  assert.deepEqual(events, []);
});

test('enter() invokes requestFullscreen synchronously before yielding to microtasks', async () => {
  const callOrder = [];
  const { controller, targetEl } = createHarness({
    requestFullscreen: async (el) => {
      callOrder.push(`sync-requestFullscreen:${el.id}`);
    },
  });

  const enterPromise = controller.enter({
    element: targetEl,
    origin: 'card-fullscreen',
    liveState: 'snapshot',
  });
  callOrder.push('after-sync-call');
  assert.deepEqual(callOrder, ['sync-requestFullscreen:viewport', 'after-sync-call']);

  await enterPromise;
});

test('AutoPauseController pauses active non-grid session (e.g. fullscreen/HD) after visibility grace period', () => {
  const timers = createFakeTimers();
  let pausedCount = 0;
  let resumedIds = null;
  let activeSession = true;

  const autoPause = new AutoPauseController({
    graceMs: 10000,
    getCurrentTab: () => 'cameras',
    getActiveGridCameraIds: () => [],
    hasActiveSession: () => activeSession,
    pauseAll: () => {
      pausedCount += 1;
      activeSession = false;
    },
    resumeCameras: (ids) => {
      resumedIds = ids;
    },
    setTimer: timers.setTimer,
    clearTimer: timers.clearTimer,
  });

  autoPause.handleVisibilityChange('hidden');
  assert.equal(timers.pendingCount(), 1);
  assert.equal(pausedCount, 0);

  // Returning to visible before grace period cancels timer
  autoPause.handleVisibilityChange('visible');
  assert.equal(timers.pendingCount(), 0);
  assert.equal(pausedCount, 0);

  // Staying hidden past grace period triggers pauseAll without marking grid cameras to auto-resume
  autoPause.handleVisibilityChange('hidden');
  assert.equal(timers.pendingCount(), 1);
  timers.runAll();
  assert.equal(pausedCount, 1);

  autoPause.handleVisibilityChange('visible');
  assert.equal(resumedIds, null);
});

test('setScrubbing keeps HUD visible during active playback and resumes inactivity timer on release', async () => {
  const { controller, timers, targetEl } = createHarness({ hudHideDelayMs: 3000 });

  await controller.enter({ element: targetEl, origin: 'recordings', liveState: 'live' });
  assert.equal(controller.hudVisible, true);
  assert.equal(timers.pendingCount(), 1);

  // Scrubbing while playing cancels timer and keeps HUD visible
  controller.setScrubbing(true);
  assert.equal(timers.pendingCount(), 0);
  assert.equal(controller.hudVisible, true);

  // Releasing scrub restarts the 3s inactivity timer and auto-hides after timeout
  controller.setScrubbing(false);
  assert.equal(timers.pendingCount(), 1);
  timers.runAll();
  assert.equal(controller.hudVisible, false);

  // Starting scrub while HUD is hidden reveals HUD immediately
  controller.setScrubbing(true);
  assert.equal(controller.hudVisible, true);
  assert.equal(timers.pendingCount(), 0);

  // Exiting fullscreen resets scrubbing flag cleanly
  await controller.exit();
  assert.equal(controller.scrubbing, false);
});


