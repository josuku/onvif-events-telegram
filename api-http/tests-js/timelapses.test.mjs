import test from 'node:test';
import assert from 'node:assert/strict';
import {
  buildTimelapseDownloadFilename,
  buildTimelapseVideoUrl,
  formatTimelapseDuration,
  formatTimelapseFileSize,
  formatTimelapseNextCapture,
  sortTimelapsesNewestFirst,
} from '../web/js/timelapse-helpers.js';
import { ApiClient } from '../web/js/api.js';
import { App } from '../web/js/app.js';
import { TimelapsesComponent } from '../web/js/components/timelapses.js';

function withMockGlobals(fn) {
  const prevStorage = globalThis.localStorage;
  const prevFetch = globalThis.fetch;
  const store = new Map();
  globalThis.localStorage = {
    getItem: (k) => (store.has(k) ? store.get(k) : null),
    setItem: (k, v) => store.set(k, String(v)),
    removeItem: (k) => store.delete(k),
  };
  return Promise.resolve()
    .then(fn)
    .finally(() => {
      globalThis.localStorage = prevStorage;
      globalThis.fetch = prevFetch;
    });
}

test('timelapse formatting helpers format duration, file size, next capture, and sort newest-first', () => {
  assert.equal(formatTimelapseDuration(0), '0s');
  assert.equal(formatTimelapseDuration(12.46), '12.5s');
  assert.equal(formatTimelapseDuration(65), '1m 5s');
  assert.equal(formatTimelapseDuration(120), '2m');

  assert.equal(formatTimelapseFileSize(0), '0 B');
  assert.equal(formatTimelapseFileSize(1024), '1.0 KB');
  assert.equal(formatTimelapseFileSize(3 * 1024 * 1024 + 524288), '3.5 MB');
  assert.equal(formatTimelapseFileSize(2 * 1024 * 1024 * 1024), '2.00 GB');

  assert.equal(formatTimelapseNextCapture(null, false), 'Paused (disabled)');
  assert.equal(formatTimelapseNextCapture(null, true), 'Pending schedule');
  const formattedSlot = formatTimelapseNextCapture('2026-12-07T14:30:00Z', true);
  assert.ok(formattedSlot.length > 0 && formattedSlot !== 'Pending schedule');

  const sorted = sortTimelapsesNewestFirst([
    { date: '2026-12-04', frame_count: 10 },
    { date: '2026-12-07', frame_count: 20 },
    { date: '2026-12-05', frame_count: 15 },
  ]);
  assert.deepEqual(sorted.map((x) => x.date), ['2026-12-07', '2026-12-05', '2026-12-04']);
});

test('buildTimelapseVideoUrl and ApiClient build streaming, download, and CRUD requests with JWT', async () => {
  assert.equal(buildTimelapseDownloadFilename('2026-12-06'), 'timelapse-2026-12-06.mp4');
  assert.equal(
    buildTimelapseVideoUrl('2026-12-06', { token: 'jwt-123' }),
    '/api/v1/timelapses/2026-12-06/video?token=jwt-123'
  );
  assert.equal(
    buildTimelapseVideoUrl('2026-12-06', { token: 'jwt-123', download: true, cacheBust: 42 }),
    '/api/v1/timelapses/2026-12-06/video?download=true&v=42&token=jwt-123'
  );

  await withMockGlobals(async () => {
    const calls = [];
    globalThis.fetch = async (path, options = {}) => {
      calls.push({ path, method: options.method || 'GET', body: options.body || null, headers: options.headers });
      return new Response(JSON.stringify({ ok: true }), {
        status: 200,
        headers: { 'content-type': 'application/json' },
      });
    };

    const client = new ApiClient();
    client.setToken('tok-abc', 'admin');

    assert.equal(
      client.getTimelapseVideoUrl('2026-12-07', { cacheBust: 99 }),
      '/api/v1/timelapses/2026-12-07/video?v=99&token=tok-abc'
    );
    assert.equal(
      client.getTimelapseDownloadUrl('2026-12-07'),
      '/api/v1/timelapses/2026-12-07/video?download=true&token=tok-abc'
    );

    await client.getTimelapses();
    await client.getTodayTimelapseStatus();
    await client.generateTimelapse();
    await client.generateTimelapse('2026-12-06');
    await client.deleteTimelapse('2026-12-06');

    assert.equal(calls[0].path, '/api/v1/timelapses');
    assert.equal(calls[0].method, 'GET');
    assert.equal(calls[1].path, '/api/v1/timelapses/today');
    assert.equal(calls[2].path, '/api/v1/timelapses/generate');
    assert.equal(calls[2].method, 'POST');
    assert.equal(calls[2].body, '{}');
    assert.equal(calls[3].body, JSON.stringify({ date: '2026-12-06' }));
    assert.equal(calls[4].path, '/api/v1/timelapses/2026-12-06');
    assert.equal(calls[4].method, 'DELETE');
  });
});

test('App.handleHashChange supports #timelapses tab switching', () => {
  const switched = [];
  const fakeApp = {
    currentTab: 'cameras',
    suppressHashTarget: null,
    switchTab(tabId, updateHash) {
      switched.push({ tabId, updateHash });
      this.currentTab = tabId;
    },
  };

  const prevWindow = globalThis.window;
  globalThis.window = { location: { hash: '#timelapses' } };
  try {
    App.prototype.handleHashChange.call(fakeApp);
    assert.deepEqual(switched, [{ tabId: 'timelapses', updateHash: false }]);
  } finally {
    globalThis.window = prevWindow;
  }
});

test('TimelapsesComponent renders progress, plays modal video, stops playback on close, and confirms delete', async () => {
  await withMockGlobals(async () => {
    const prevDocument = globalThis.document;
    const elements = new Map();
  const makeEl = (id, extra = {}) => {
    const listeners = new Map();
    const classes = new Set();
    const attrs = new Map();
    const el = {
      id,
      innerHTML: '',
      textContent: '',
      value: '',
      href: '',
      download: '',
      disabled: false,
      open: false,
      returnValue: '',
      src: '',
      paused: true,
      classList: {
        add: (...names) => names.forEach((n) => classes.add(n)),
        remove: (...names) => names.forEach((n) => classes.delete(n)),
        toggle: (name, force) => {
          if (force === undefined) {
            if (classes.has(name)) classes.delete(name);
            else classes.add(name);
          } else if (force) {
            classes.add(name);
          } else {
            classes.delete(name);
          }
        },
        contains: (name) => classes.has(name),
      },
      setAttribute: (k, v) => attrs.set(k, String(v)),
      getAttribute: (k) => attrs.get(k) ?? null,
      addEventListener: (type, fn) => {
        if (!listeners.has(type)) listeners.set(type, []);
        listeners.get(type).push(fn);
      },
      dispatch: (type, evt = {}) => {
        for (const fn of listeners.get(type) || []) fn(evt);
      },
      querySelectorAll: () => [],
      removeAttribute: (k) => attrs.delete(k),
      ...extra,
    };
    elements.set(id, el);
    return el;
  };

  const videoEl = makeEl('timelapse-modal-video', {
    loadCalls: 0,
    pauseCalls: 0,
    playCalls: 0,
    pause() {
      this.pauseCalls += 1;
      this.paused = true;
    },
    load() {
      this.loadCalls += 1;
    },
    async play() {
      this.playCalls += 1;
      this.paused = false;
    },
  });
  const modalEl = makeEl('timelapse-video-dialog', {
    showModal() {
      this.open = true;
    },
    close() {
      this.open = false;
      this.dispatch('close');
    },
  });

  [
    'refresh-timelapses-btn',
    'generate-today-timelapse-btn',
    'generate-today-timelapse-spinner',
    'generate-today-timelapse-label',
    'timelapse-today-enabled-badge',
    'timelapse-today-date',
    'timelapse-today-interval',
    'timelapse-today-next-capture',
    'timelapse-today-total-frames',
    'timelapse-today-cameras',
    'timelapses-grid',
    'timelapses-empty',
    'timelapse-modal-title',
    'timelapse-modal-subtitle',
    'timelapse-modal-close-btn',
    'timelapse-modal-footer-close-btn',
    'timelapse-modal-error',
    'timelapse-modal-error-msg',
    'timelapse-modal-cameras',
    'timelapse-modal-frames',
    'timelapse-modal-duration',
    'timelapse-modal-size',
    'timelapse-modal-report-status',
    'timelapse-modal-download-link',
    'timelapse-modal-delete-btn',
  ].forEach((id) => makeEl(id));

  globalThis.document = {
    getElementById: (id) => elements.get(id) || null,
  };

  try {
    const confirmCalls = [];
    const comp = new TimelapsesComponent({
      escapeHtml: (s) => String(s ?? ''),
      showToast: () => {},
      confirmAction: (title, message, cb) => confirmCalls.push({ title, message, cb }),
    });

    comp.renderTodayStatus({
      date: '2026-12-07',
      enabled: true,
      interval_minutes: 30,
      next_capture_at: '2026-12-07T15:00:00Z',
      total_frames: 5,
      cameras: [
        { camera_id: 1, camera_name: 'Porch', timelapse_enabled: true, frame_count: 5 },
      ],
    });
    assert.equal(elements.get('timelapse-today-enabled-badge').textContent, 'Enabled');
    assert.equal(elements.get('timelapse-today-total-frames').textContent, '5');
    assert.ok(elements.get('timelapse-today-cameras').innerHTML.includes('Porch'));

    const item = {
      date: '2026-12-06',
      camera_count: 2,
      frame_count: 48,
      duration_secs: 20,
      file_size_bytes: 2 * 1024 * 1024,
      report_sent_at: '2026-12-07T00:00:03Z',
    };
    comp.renderTimelapses([item]);
    assert.equal(elements.get('timelapses-empty').classList.contains('hidden'), true);
    assert.ok(elements.get('timelapses-grid').innerHTML.includes('2026-12-06'));

    // Open modal player -> sets video src and download href
    comp.openVideoModal(item);
    assert.equal(modalEl.open, true);
    assert.ok(videoEl.src.includes('/api/v1/timelapses/2026-12-06/video'));
    assert.ok(elements.get('timelapse-modal-download-link').href.includes('download=true'));

    // Closing modal pauses and clears video src cleanly
    modalEl.close();
    assert.equal(modalEl.open, false);
    assert.equal(videoEl.pauseCalls, 1);
    assert.equal(videoEl.getAttribute('src'), null);
    assert.equal(videoEl.loadCalls, 2);

    // Delete triggers confirmAction
    comp.confirmDelete(item);
    assert.equal(confirmCalls.length, 1);
    assert.ok(confirmCalls[0].message.includes('2026-12-06'));

    // Confirming delete invokes DELETE endpoint and removes card from list
    globalThis.fetch = async (path, options = {}) => {
      if (path === '/api/v1/timelapses/2026-12-06' && options.method === 'DELETE') {
        return new Response(JSON.stringify({ success: true, message: 'deleted' }), {
          status: 200,
          headers: { 'content-type': 'application/json' },
        });
      }
      if (path === '/api/v1/timelapses/generate' && options.method === 'POST') {
        return new Response(
          JSON.stringify({
            generated: true,
            date: '2026-12-07',
            message: 'Generated',
            timelapse: {
              date: '2026-12-07',
              camera_count: 1,
              frame_count: 5,
              duration_secs: 10,
              file_size_bytes: 512000,
              report_sent_at: null,
            },
          }),
          { status: 200, headers: { 'content-type': 'application/json' } }
        );
      }
      if (path === '/api/v1/timelapses/today') {
        return new Response(
          JSON.stringify({
            date: '2026-12-07',
            enabled: true,
            interval_minutes: 30,
            next_capture_at: '2026-12-07T15:00:00Z',
            total_frames: 5,
            cameras: [
              { camera_id: 1, camera_name: 'Porch', timelapse_enabled: true, frame_count: 5 },
            ],
          }),
          { status: 200, headers: { 'content-type': 'application/json' } }
        );
      }
      if (path === '/api/v1/timelapses') {
        return new Response(
          JSON.stringify([
            {
              date: '2026-12-07',
              camera_count: 1,
              frame_count: 5,
              duration_secs: 10,
              file_size_bytes: 512000,
              report_sent_at: null,
            },
          ]),
          { status: 200, headers: { 'content-type': 'application/json' } }
        );
      }
      throw new Error(`Unexpected fetch: ${options.method || 'GET'} ${path}`);
    };
    await confirmCalls[0].cb();
    assert.equal(elements.get('timelapses-empty').classList.contains('hidden'), false);
    assert.equal(elements.get('timelapses-grid').innerHTML, '');

    // Generate today refreshes list and resets button state
    await comp.generateToday();
    assert.equal(comp.generating, false);
    assert.equal(elements.get('generate-today-timelapse-btn').disabled, false);
    assert.ok(elements.get('timelapses-grid').innerHTML.includes('2026-12-07'));
  } finally {
    globalThis.document = prevDocument;
  }
  });
});
