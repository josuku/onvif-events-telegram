import test from 'node:test';
import assert from 'node:assert/strict';
import {
  MIN_VIEW_SPAN_MS,
  RecordingTimeline,
  buildAdaptiveTicks,
  computeClipFocusViewport,
  computePinchViewport,
  computeZoomedViewport,
  formatZoomSpanLabel,
  getLocalDayBounds,
  panViewportByRatioDelta,
} from '../web/js/recording-timeline.js';

const { viewStartMs: DAY_START, viewEndMs: DAY_END } = getLocalDayBounds('2026-12-05');
const DAY_SPAN = DAY_END - DAY_START;

test('computeZoomedViewport preserves anchor timestamp and clamps between MIN_VIEW_SPAN_MS and full day', () => {
  const anchorRatio = 0.25;
  const anchorMs = DAY_START + DAY_SPAN * anchorRatio;

  const zoomedIn = computeZoomedViewport({
    dayStartMs: DAY_START,
    dayEndMs: DAY_END,
    viewStartMs: DAY_START,
    viewEndMs: DAY_END,
    zoomFactor: 0.5,
    anchorRatio,
  });
  assert.equal(zoomedIn.viewEndMs - zoomedIn.viewStartMs, DAY_SPAN * 0.5);
  const newAnchorMs = zoomedIn.viewStartMs + (zoomedIn.viewEndMs - zoomedIn.viewStartMs) * anchorRatio;
  assert.ok(Math.abs(newAnchorMs - anchorMs) <= 2);
  assert.ok(zoomedIn.viewStartMs >= DAY_START);
  assert.ok(zoomedIn.viewEndMs <= DAY_END);

  // Clamp at minimum 1-minute span
  const deepZoom = computeZoomedViewport({
    dayStartMs: DAY_START,
    dayEndMs: DAY_END,
    viewStartMs: anchorMs - 40_000,
    viewEndMs: anchorMs + 40_000,
    zoomFactor: 0.25,
    anchorRatio: 0.5,
  });
  assert.equal(deepZoom.viewEndMs - deepZoom.viewStartMs, MIN_VIEW_SPAN_MS);

  // Clamp zoom-out at full day bounds
  const zoomedOut = computeZoomedViewport({
    dayStartMs: DAY_START,
    dayEndMs: DAY_END,
    viewStartMs: DAY_START + 3_600_000,
    viewEndMs: DAY_END - 3_600_000,
    zoomFactor: 5,
    anchorRatio: 0.5,
  });
  assert.equal(zoomedOut.viewStartMs, DAY_START);
  assert.equal(zoomedOut.viewEndMs, DAY_END);
});

test('panViewportByRatioDelta shifts viewport cleanly and clamps at day boundaries', () => {
  const viewStartMs = DAY_START + 6 * 3_600_000;
  const viewEndMs = DAY_START + 10 * 3_600_000; // 4h span
  const span = viewEndMs - viewStartMs;

  // Dragging pointer right by 25% of track pans timeline earlier (-1h)
  const pannedLeft = panViewportByRatioDelta({
    dayStartMs: DAY_START,
    dayEndMs: DAY_END,
    viewStartMs,
    viewEndMs,
    deltaRatio: 0.25,
  });
  assert.equal(pannedLeft.viewEndMs - pannedLeft.viewStartMs, span);
  assert.equal(pannedLeft.viewStartMs, viewStartMs - 3_600_000);

  // Over-panning past start clamps cleanly to DAY_START while keeping span
  const clampedStart = panViewportByRatioDelta({
    dayStartMs: DAY_START,
    dayEndMs: DAY_END,
    viewStartMs,
    viewEndMs,
    deltaRatio: 5,
  });
  assert.equal(clampedStart.viewStartMs, DAY_START);
  assert.equal(clampedStart.viewEndMs, DAY_START + span);

  // Over-panning past end clamps cleanly to DAY_END while keeping span
  const clampedEnd = panViewportByRatioDelta({
    dayStartMs: DAY_START,
    dayEndMs: DAY_END,
    viewStartMs,
    viewEndMs,
    deltaRatio: -10,
  });
  assert.equal(clampedEnd.viewEndMs, DAY_END);
  assert.equal(clampedEnd.viewStartMs, DAY_END - span);
});

test('computePinchViewport zooms and pans around pinch midpoint within day bounds', () => {
  const initialStart = DAY_START + 8 * 3_600_000;
  const initialEnd = DAY_START + 16 * 3_600_000; // 8h span
  const startMidRatio = 0.5; // 12:00
  const startMidMs = initialStart + (initialEnd - initialStart) * startMidRatio;

  // Fingers spread 2x -> span halves to 4h; midpoint moves from 0.5 to 0.75
  const pinched = computePinchViewport({
    dayStartMs: DAY_START,
    dayEndMs: DAY_END,
    initialViewStartMs: initialStart,
    initialViewEndMs: initialEnd,
    startDistance: 100,
    currentDistance: 200,
    startMidRatio,
    currentMidRatio: 0.75,
  });

  const newSpan = pinched.viewEndMs - pinched.viewStartMs;
  assert.equal(newSpan, 4 * 3_600_000);
  const pinnedMsAtCurrentMid = pinched.viewStartMs + newSpan * 0.75;
  assert.ok(Math.abs(pinnedMsAtCurrentMid - startMidMs) <= 2);

  // Fingers pinch closed far -> clamped to full day
  const pinchedOut = computePinchViewport({
    dayStartMs: DAY_START,
    dayEndMs: DAY_END,
    initialViewStartMs: initialStart,
    initialViewEndMs: initialEnd,
    startDistance: 200,
    currentDistance: 10,
    startMidRatio: 0.5,
    currentMidRatio: 0.5,
  });
  assert.equal(pinchedOut.viewStartMs, DAY_START);
  assert.equal(pinchedOut.viewEndMs, DAY_END);
});

test('computeClipFocusViewport frames clip range with comfortable mobile handle separation', () => {
  // 30s clip -> clamped to >= 5m focus window centered around clip
  const clipStart = DAY_START + 12 * 3_600_000;
  const clipEnd = clipStart + 30_000;
  const focusedShort = computeClipFocusViewport({
    dayStartMs: DAY_START,
    dayEndMs: DAY_END,
    startMs: clipStart,
    endMs: clipEnd,
  });
  assert.equal(focusedShort.viewEndMs - focusedShort.viewStartMs, 300_000);
  assert.ok(focusedShort.viewStartMs <= clipStart);
  assert.ok(focusedShort.viewEndMs >= clipEnd);

  // 10m clip -> 4x = 40m focus window
  const longStart = DAY_START + 23 * 3_600_000 + 55 * 60_000;
  const longEnd = longStart + 600_000; // crosses midnight past DAY_END
  const focusedMidnight = computeClipFocusViewport({
    dayStartMs: DAY_START,
    dayEndMs: DAY_END,
    startMs: longStart,
    endMs: longEnd,
  });
  assert.equal(focusedMidnight.viewEndMs, DAY_END);
  assert.ok(focusedMidnight.viewStartMs >= DAY_START);
  assert.ok(focusedMidnight.viewEndMs - focusedMidnight.viewStartMs >= 300_000);
});

test('buildAdaptiveTicks and formatZoomSpanLabel adapt cleanly from 24h down to 1m', () => {
  const dayTicks = buildAdaptiveTicks(DAY_START, DAY_END);
  assert.ok(dayTicks.length >= 6 && dayTicks.length <= 10);
  assert.equal(dayTicks[0].label, '00:00');
  assert.equal(dayTicks[dayTicks.length - 1].label, '24:00');

  // 2-minute zoomed window shows HH:MM:SS ticks
  const subStart = DAY_START + 14 * 3_600_000 + 5 * 60_000;
  const subEnd = subStart + 120_000;
  const fineTicks = buildAdaptiveTicks(subStart, subEnd);
  assert.ok(fineTicks.length >= 3);
  assert.match(fineTicks[0].label, /^\d{2}:\d{2}:\d{2}$/);

  assert.equal(formatZoomSpanLabel(DAY_SPAN, DAY_SPAN), '24h');
  assert.equal(formatZoomSpanLabel(4 * 3_600_000, DAY_SPAN), '4h');
  assert.equal(formatZoomSpanLabel(15 * 60_000, DAY_SPAN), '15m');
  assert.equal(formatZoomSpanLabel(90_000, DAY_SPAN), '1m 30s');
});

function makeEl(tagName = 'div') {
  const classes = new Set();
  const attrs = new Map();
  const listeners = new Map();
  const children = [];
  let _innerHTML = '';
  const el = {
    tagName: tagName.toUpperCase(),
    id: '',
    children,
    disabled: false,
    textContent: '',
    dataset: {},
    style: {
      values: new Map(),
      setProperty(k, v) { this.values.set(k, v); },
    },
    classList: {
      add(...names) { names.forEach((n) => classes.add(n)); },
      remove(...names) { names.forEach((n) => classes.delete(n)); },
      toggle(n, force) {
        if (force === undefined) {
          if (classes.has(n)) classes.delete(n); else classes.add(n);
          return classes.has(n);
        }
        if (force) classes.add(n); else classes.delete(n);
        return force;
      },
      contains(n) { return classes.has(n); },
    },
    setAttribute(k, v) { attrs.set(k, String(v)); },
    getAttribute(k) { return attrs.get(k) ?? null; },
    addEventListener(type, fn) {
      if (!listeners.has(type)) listeners.set(type, []);
      listeners.get(type).push(fn);
    },
    dispatchEvent(evt) {
      for (const fn of listeners.get(evt.type) || []) fn(evt);
    },
    appendChild(child) { children.push(child); return child; },
    closest() { return null; },
    getBoundingClientRect() { return { left: 0, top: 0, width: 400, height: 44 }; },
    setPointerCapture() {},
    releasePointerCapture() {},
    querySelector(sel) {
      if (sel.startsWith('#')) return byId.get(sel.slice(1)) || null;
      if (sel.startsWith('.')) return byClass.get(sel.slice(1)) || null;
      return null;
    },
    set innerHTML(val) {
      _innerHTML = val;
      if (val === '') children.length = 0;
    },
    get innerHTML() { return _innerHTML; },
  };
  return el;
}

const byId = new Map();
const byClass = new Map();

test('RecordingTimeline zooming keeps full-day bounds and day summary intact and resets on setViewport', () => {
  const prevDoc = globalThis.document;
  byId.clear();
  byClass.clear();

  const register = (el, id, cls) => {
    if (id) { el.id = id; byId.set(id, el); }
    if (cls) {
      cls.split(/\s+/).forEach((c) => {
        el.classList.add(c);
        byClass.set(c, el);
      });
    }
    return el;
  };

  globalThis.document = { createElement: (t) => makeEl(t) };
  try {
    const container = makeEl('div');
    register(makeEl('span'), 'timeline-recorded-summary');
    register(makeEl('div'), 'timeline-feedback', 'timeline-feedback');
    register(makeEl('div'), null, 'timeline-viewport');
    register(makeEl('div'), null, 'timeline-track');
    register(makeEl('div'), null, 'timeline-segments-layer');
    register(makeEl('div'), null, 'timeline-clip-overlay');
    register(makeEl('div'), null, 'timeline-clip-window');
    register(makeEl('button'), null, 'timeline-clip-handle-start');
    register(makeEl('button'), null, 'timeline-clip-handle-end');
    register(makeEl('div'), null, 'timeline-playhead');
    register(makeEl('div'), null, 'timeline-hover-line');
    register(makeEl('div'), null, 'timeline-tooltip');
    register(makeEl('div'), null, 'timeline-ticks');
    register(makeEl('button'), null, 'timeline-zoom-out-btn');
    register(makeEl('button'), null, 'timeline-zoom-in-btn');
    register(makeEl('button'), null, 'timeline-zoom-reset-btn');
    register(makeEl('span'), null, 'timeline-zoom-label');

    // Override container.innerHTML setter so our stub elements remain queryable
    Object.defineProperty(container, 'innerHTML', {
      set() {},
      get() { return ''; },
    });

    const timeline = new RecordingTimeline(container);
    timeline.setViewport(DAY_START, DAY_END);

    const morningStart = DAY_START + 2 * 3_600_000;
    const afternoonStart = DAY_START + 14 * 3_600_000;
    timeline.setSegments([
      {
        name: 'morning.dav',
        begin: new Date(morningStart).toISOString(),
        end: new Date(morningStart + 600_000).toISOString(),
        duration_secs: 600,
        size_mb: 10,
      },
      {
        name: 'afternoon.dav',
        begin: new Date(afternoonStart).toISOString(),
        end: new Date(afternoonStart + 60_000).toISOString(),
        duration_secs: 60,
        size_mb: 2,
      },
    ]);

    assert.equal(timeline.isZoomed(), false);
    assert.deepEqual(timeline.getDayBounds(), { dayStartMs: DAY_START, dayEndMs: DAY_END });
    assert.match(timeline.summaryEl.textContent, /^2 segments/);

    // Focus/zoom strictly around the afternoon clip -> summary MUST still reflect both day segments
    timeline.focusRange(afternoonStart, afternoonStart + 60_000);
    assert.equal(timeline.isZoomed(), true);
    assert.ok(timeline.viewStartMs >= DAY_START && timeline.viewEndMs <= DAY_END);
    assert.ok(timeline.viewEndMs - timeline.viewStartMs < DAY_SPAN);
    assert.deepEqual(timeline.getDayBounds(), { dayStartMs: DAY_START, dayEndMs: DAY_END });
    assert.match(timeline.summaryEl.textContent, /^2 segments/);

    timeline.resetZoom();
    assert.equal(timeline.isZoomed(), false);
    assert.equal(timeline.viewStartMs, DAY_START);
    assert.equal(timeline.viewEndMs, DAY_END);
  } finally {
    globalThis.document = prevDoc;
  }
});

function createGestureHarness() {
  const prevDoc = globalThis.document;
  const prevWin = globalThis.window;
  byId.clear();
  byClass.clear();

  const windowListeners = new Map();
  const mockWindow = {
    addEventListener(type, fn) {
      if (!windowListeners.has(type)) windowListeners.set(type, []);
      windowListeners.get(type).push(fn);
    },
    dispatchEvent(evt) {
      for (const fn of windowListeners.get(evt.type) || []) fn(evt);
    },
  };

  const makeBubblingEl = (tag = 'div') => {
    const el = makeEl(tag);
    el.parentElement = null;
    el.capturedPointers = new Set();
    el.setPointerCapture = (id) => el.capturedPointers.add(id);
    el.hasPointerCapture = (id) => el.capturedPointers.has(id);
    el.releasePointerCapture = (id) => el.capturedPointers.delete(id);
    const origAppend = el.appendChild.bind(el);
    el.appendChild = (child) => {
      child.parentElement = el;
      return origAppend(child);
    };
    const origDispatch = el.dispatchEvent.bind(el);
    el.dispatchEvent = (evt) => {
      const eventObj = {
        target: el,
        preventDefault() {},
        stopPropagation() { this._stopped = true; },
        ...evt,
      };
      let cursor = el;
      while (cursor && !eventObj._stopped) {
        if (cursor === el) {
          origDispatch(eventObj);
        } else {
          cursor._listenersDispatch?.(eventObj);
        }
        cursor = cursor.parentElement;
      }
      if (!eventObj._stopped && evt.bubbles !== false) {
        mockWindow.dispatchEvent(eventObj);
      }
    };
    // Expose internal listener dispatch so parent bubbling works cleanly
    const listenersMap = new Map();
    el.addEventListener = (type, fn) => {
      if (!listenersMap.has(type)) listenersMap.set(type, []);
      listenersMap.get(type).push(fn);
    };
    el._listenersDispatch = (evt) => {
      for (const fn of listenersMap.get(evt.type) || []) fn(evt);
    };
    el.dispatchEvent = (evt) => {
      const eventObj = {
        target: el,
        preventDefault() {},
        stopPropagation() { this._stopped = true; },
        ...evt,
      };
      let cursor = el;
      while (cursor && !eventObj._stopped) {
        cursor._listenersDispatch(eventObj);
        cursor = cursor.parentElement;
      }
      if (!eventObj._stopped && evt.bubbles !== false) {
        mockWindow.dispatchEvent(eventObj);
      }
    };
    return el;
  };

  const reg = (el, id, cls) => {
    if (id) { el.id = id; byId.set(id, el); }
    if (cls) {
      cls.split(/\s+/).forEach((c) => {
        el.classList.add(c);
        byClass.set(c, el);
      });
    }
    return el;
  };

  globalThis.document = { createElement: (t) => makeBubblingEl(t) };
  globalThis.window = mockWindow;

  const container = makeBubblingEl('div');
  reg(makeBubblingEl('span'), 'timeline-recorded-summary');
  reg(makeBubblingEl('div'), 'timeline-feedback', 'timeline-feedback');
  const viewport = reg(makeBubblingEl('div'), null, 'timeline-viewport');
  const track = reg(makeBubblingEl('div'), null, 'timeline-track');
  const ticks = reg(makeBubblingEl('div'), null, 'timeline-ticks');
  viewport.appendChild(track);
  viewport.appendChild(ticks);
  reg(makeBubblingEl('div'), null, 'timeline-segments-layer');
  reg(makeBubblingEl('div'), null, 'timeline-clip-overlay');
  reg(makeBubblingEl('div'), null, 'timeline-clip-window');
  reg(makeBubblingEl('button'), null, 'timeline-clip-handle-start');
  reg(makeBubblingEl('button'), null, 'timeline-clip-handle-end');
  reg(makeBubblingEl('div'), null, 'timeline-playhead');
  reg(makeBubblingEl('div'), null, 'timeline-hover-line');
  reg(makeBubblingEl('div'), null, 'timeline-tooltip');
  reg(makeBubblingEl('button'), null, 'timeline-zoom-out-btn');
  reg(makeBubblingEl('button'), null, 'timeline-zoom-in-btn');
  reg(makeBubblingEl('button'), null, 'timeline-zoom-reset-btn');
  reg(makeBubblingEl('span'), null, 'timeline-zoom-label');

  Object.defineProperty(container, 'innerHTML', { set() {}, get() { return ''; } });
  const timeline = new RecordingTimeline(container);
  timeline.setViewport(DAY_START, DAY_END);

  return {
    timeline,
    viewport,
    track,
    mockWindow,
    restore() {
      globalThis.document = prevDoc;
      globalThis.window = prevWin;
    },
  };
}

test('after 2-finger pinch where a finger lifts off-track, 1-finger drag pans at constant zoom span instead of zooming', () => {
  const h = createGestureHarness();
  try {
    const { timeline, track, mockWindow } = h;
    // 2-finger pinch zoom in (distance 100 -> 200 => 12h span)
    track.dispatchEvent({ type: 'pointerdown', pointerId: 1, pointerType: 'touch', clientX: 150, clientY: 28 });
    track.dispatchEvent({ type: 'pointerdown', pointerId: 2, pointerType: 'touch', clientX: 250, clientY: 28 });
    track.dispatchEvent({ type: 'pointermove', pointerId: 1, pointerType: 'touch', clientX: 100, clientY: 28 });
    track.dispatchEvent({ type: 'pointermove', pointerId: 2, pointerType: 'touch', clientX: 300, clientY: 28 });
    // Finger 1 lifts on track; finger 2 drifted vertically and lifts directly on window (off-track)
    track.dispatchEvent({ type: 'pointerup', pointerId: 1, pointerType: 'touch', clientX: 100, clientY: 28 });
    mockWindow.dispatchEvent({ type: 'pointerup', pointerId: 2, pointerType: 'touch', clientX: 300, clientY: 90 });

    const spanAfterPinch = timeline.viewEndMs - timeline.viewStartMs;
    const startAfterPinch = timeline.viewStartMs;
    assert.equal(spanAfterPinch, DAY_SPAN * 0.5);
    assert.equal(timeline.activePointers.size, 0);

    // 1-finger drag left by 25% of track (100px of 400px) -> must pan forward +3h with EXACT SAME zoom span
    track.dispatchEvent({ type: 'pointerdown', pointerId: 3, pointerType: 'touch', clientX: 250, clientY: 28 });
    track.dispatchEvent({ type: 'pointermove', pointerId: 3, pointerType: 'touch', clientX: 150, clientY: 28 });
    track.dispatchEvent({ type: 'pointerup', pointerId: 3, pointerType: 'touch', clientX: 150, clientY: 28 });

    assert.equal(timeline.viewEndMs - timeline.viewStartMs, spanAfterPinch);
    assert.equal(timeline.viewStartMs - startAfterPinch, spanAfterPinch * 0.25);
    assert.equal(timeline.activePointers.size, 0);
  } finally {
    h.restore();
  }
});

test('fresh 1-finger touchstart purges any stale pointer left by a dropped pointerup so drag still pans', () => {
  const h = createGestureHarness();
  try {
    const { timeline, track } = h;
    // Pinch zoom in
    track.dispatchEvent({ type: 'pointerdown', pointerId: 1, pointerType: 'touch', clientX: 150, clientY: 28 });
    track.dispatchEvent({ type: 'pointerdown', pointerId: 2, pointerType: 'touch', clientX: 250, clientY: 28 });
    track.dispatchEvent({ type: 'pointermove', pointerId: 1, pointerType: 'touch', clientX: 100, clientY: 28 });
    track.dispatchEvent({ type: 'pointermove', pointerId: 2, pointerType: 'touch', clientX: 300, clientY: 28 });
    track.dispatchEvent({ type: 'pointerup', pointerId: 1, pointerType: 'touch', clientX: 100, clientY: 28 });
    // Simulate browser dropping pointerup for pointerId=2 completely!
    const spanAfterPinch = timeline.viewEndMs - timeline.viewStartMs;
    const startAfterPinch = timeline.viewStartMs;

    // Now OS reports touchstart with touches.length === 1 before pointerdown for finger 3
    track.dispatchEvent({ type: 'touchstart', touches: [{ identifier: 3 }] });
    track.dispatchEvent({ type: 'pointerdown', pointerId: 3, pointerType: 'touch', clientX: 200, clientY: 28 });
    track.dispatchEvent({ type: 'pointermove', pointerId: 3, pointerType: 'touch', clientX: 100, clientY: 28 });
    track.dispatchEvent({ type: 'pointerup', pointerId: 3, pointerType: 'touch', clientX: 100, clientY: 28 });
    track.dispatchEvent({ type: 'touchend', touches: [] });

    assert.equal(timeline.viewEndMs - timeline.viewStartMs, spanAfterPinch);
    assert.equal(timeline.viewStartMs - startAfterPinch, spanAfterPinch * 0.25);
    assert.equal(timeline.activePointers.size, 0);
  } finally {
    h.restore();
  }
});

test('1-finger pan tracks unclamped finger motion smoothly even when sliding past track edges to 00:00 or 24:00', () => {
  const h = createGestureHarness();
  try {
    const { timeline, track } = h;
    // Zoom to 4h window centered around 12:00 (10:00..14:00)
    timeline.setZoomViewport(DAY_START + 10 * 3_600_000, DAY_START + 14 * 3_600_000);

    // Start 1-finger drag near left edge (clientX = 40) and slide far left outside track (clientX = -360, i.e. -400px = -100% of track)
    track.dispatchEvent({ type: 'pointerdown', pointerId: 10, pointerType: 'touch', clientX: 40, clientY: 28 });
    track.dispatchEvent({ type: 'pointermove', pointerId: 10, pointerType: 'touch', clientX: -360, clientY: 28 });
    track.dispatchEvent({ type: 'pointerup', pointerId: 10, pointerType: 'touch', clientX: -360, clientY: 28 });

    // Moving finger left by 100% of track width must shift window +4h -> 14:00..18:00 (unclamped delta)
    assert.equal(timeline.viewStartMs, DAY_START + 14 * 3_600_000);
    assert.equal(timeline.viewEndMs, DAY_START + 18 * 3_600_000);
  } finally {
    h.restore();
  }
});
