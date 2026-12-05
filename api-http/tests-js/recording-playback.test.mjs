import test from 'node:test';
import assert from 'node:assert/strict';
import {
  DEFAULT_PREFETCH_LEAD_SECONDS,
  DEFAULT_WINDOW_SECONDS,
  RecordingPlayer,
  computeNextPlaybackTarget,
  computePlaybackWindow,
  resolveEventPlaybackTarget,
  shouldTriggerPrefetch,
} from '../web/js/recording-player.js';
import { ApiClient, parsePlaybackTimingHeaders } from '../web/js/api.js';
import { App } from '../web/js/app.js';
import { executeEventDeepLink } from '../web/js/components/recordings.js';
import {
  getLocalDayBounds,
  resolveManualClipRange,
} from '../web/js/recording-timeline.js';

function createMockVideo() {
  const listeners = new Map();
  let srcAttr = '';
  const video = {
    playbackRate: 1,
    volume: 1,
    muted: false,
    currentTime: 0,
    paused: true,
    ended: false,
    readyState: 0,
    error: null,
    loadCalls: 0,
    playCalls: 0,
    pauseCalls: 0,
    addEventListener(type, fn, opts = {}) {
      if (opts.signal?.aborted) return;
      if (!listeners.has(type)) listeners.set(type, new Set());
      listeners.get(type).add(fn);
      if (opts.signal) {
        opts.signal.addEventListener('abort', () => {
          listeners.get(type)?.delete(fn);
        });
      }
    },
    dispatch(type) {
      for (const fn of Array.from(listeners.get(type) || [])) {
        fn();
      }
    },
    getAttribute(name) {
      if (name === 'src') return srcAttr || null;
      return null;
    },
    removeAttribute(name) {
      if (name === 'src') {
        srcAttr = '';
        this.src = '';
      }
    },
    set src(val) {
      srcAttr = val || '';
    },
    get src() {
      return srcAttr;
    },
    load() {
      this.loadCalls += 1;
      this.readyState = 1;
      this.ended = false;
    },
    async play() {
      this.playCalls += 1;
      this.paused = false;
      this.ended = false;
      this.dispatch('playing');
    },
    pause() {
      this.pauseCalls += 1;
      this.paused = true;
      this.dispatch('pause');
    },
  };
  return video;
}

test('computeNextPlaybackTarget advances across consecutive 120s windows, then across segments, then stops at day end', () => {
  const seg1 = {
    name: '/mnt/sd/seg1.dav',
    begin: '2026-12-04T10:00:00.000Z',
    end: '2026-12-04T10:05:00.000Z',
  };
  const seg2 = {
    name: '/mnt/sd/seg2.dav',
    begin: '2026-12-04T10:15:00.000Z',
    end: '2026-12-04T10:16:00.000Z',
  };
  const segments = [seg1, seg2];

  // Window 1 inside seg1: [10:00, 10:02) -> next is [10:02, 10:04)
  const w1 = computePlaybackWindow(seg1, Date.parse(seg1.begin), 120);
  const next1 = computeNextPlaybackTarget(segments, seg1, w1, 120);
  assert.ok(next1);
  assert.equal(next1.isSegmentTransition, false);
  assert.equal(next1.segment, seg1);
  assert.equal(next1.targetMs, Date.parse('2026-12-04T10:02:00.000Z'));
  assert.equal(next1.window.windowEndMs, Date.parse('2026-12-04T10:04:00.000Z'));

  // Window 3 at tail of seg1: [10:04, 10:05) -> transitions to seg2 [10:15, 10:16)
  const w3 = computePlaybackWindow(seg1, Date.parse('2026-12-04T10:04:00.000Z'), 120);
  const next2 = computeNextPlaybackTarget(segments, seg1, w3, 120);
  assert.ok(next2);
  assert.equal(next2.isSegmentTransition, true);
  assert.equal(next2.segment, seg2);
  assert.equal(next2.targetMs, Date.parse('2026-12-04T10:15:00.000Z'));
  assert.equal(next2.window.windowEndMs, Date.parse('2026-12-04T10:16:00.000Z'));

  // Sub-second remaining tail (< 1000ms) inside seg1 advances to seg2 instead of seeking backwards
  const segOdd = {
    name: '/mnt/sd/odd.dav',
    begin: '2026-12-04T10:00:00.000Z',
    end: '2026-12-04T10:02:00.500Z',
  };
  const wOdd = computePlaybackWindow(segOdd, Date.parse(segOdd.begin), 120);
  const nextFromOdd = computeNextPlaybackTarget([segOdd, seg2], segOdd, wOdd, 120);
  assert.ok(nextFromOdd);
  assert.equal(nextFromOdd.isSegmentTransition, true);
  assert.equal(nextFromOdd.segment, seg2);

  // Final segment of the day -> returns null
  const wLast = computePlaybackWindow(seg2, Date.parse(seg2.begin), 120);
  assert.equal(computeNextPlaybackTarget(segments, seg2, wLast, 120), null);
});

test('shouldTriggerPrefetch fires only while playing within prefetchLeadSeconds and when nextTarget exists', () => {
  const nextTarget = { targetMs: 120_000 };
  assert.equal(DEFAULT_PREFETCH_LEAD_SECONDS, 20);
  assert.equal(
    shouldTriggerPrefetch({
      state: 'playing',
      remainingWindowSecs: 25,
      prefetchLeadSeconds: 20,
      alreadyPrefetched: false,
      nextTarget,
    }),
    false,
  );
  assert.equal(
    shouldTriggerPrefetch({
      state: 'paused',
      remainingWindowSecs: 10,
      prefetchLeadSeconds: 20,
      alreadyPrefetched: false,
      nextTarget,
    }),
    false,
  );
  assert.equal(
    shouldTriggerPrefetch({
      state: 'playing',
      remainingWindowSecs: 19.5,
      prefetchLeadSeconds: 20,
      alreadyPrefetched: false,
      nextTarget,
    }),
    true,
  );
  assert.equal(
    shouldTriggerPrefetch({
      state: 'playing',
      remainingWindowSecs: 10,
      prefetchLeadSeconds: 20,
      alreadyPrefetched: true,
      nextTarget,
    }),
    false,
  );
  assert.equal(
    shouldTriggerPrefetch({
      state: 'playing',
      remainingWindowSecs: 10,
      prefetchLeadSeconds: 20,
      alreadyPrefetched: false,
      nextTarget: null,
    }),
    false,
  );
});

test('RecordingPlayer prefetches ~20s before window end, transitions across windows & segments, and stops after final interval', async () => {
  const seg1 = {
    name: '/mnt/sd/seg1.dav',
    begin: '2026-12-04T10:00:00.000Z',
    end: '2026-12-04T10:03:00.000Z', // 180s -> 120s + 60s
  };
  const seg2 = {
    name: '/mnt/sd/seg2.dav',
    begin: '2026-12-04T10:10:00.000Z',
    end: '2026-12-04T10:10:15.000Z', // 15s short interval
  };

  const video = createMockVideo();
  const playbackUrls = [];
  const prefetchCalls = [];
  const endedEvents = [];

  const player = new RecordingPlayer({
    videoEl: video,
    cameraId: '1',
    segments: [seg1, seg2],
    windowSeconds: DEFAULT_WINDOW_SECONDS,
    prefetchLeadSeconds: DEFAULT_PREFETCH_LEAD_SECONDS,
    buildPlaybackUrl: (camId, params) => {
      playbackUrls.push({ camId, ...params });
      return `/playback?start=${params.start}&end=${params.end}`;
    },
    prefetchWindow: async (camId, params, reqOpts) => {
      prefetchCalls.push({ camId, ...params, signal: reqOpts?.signal });
      return { success: true };
    },
    onWindowEnded: (info) => endedEvents.push(info),
  });

  player.setPlaybackRate(2);
  player.setVolume(0.4);
  player.setMuted(true);

  await player.seekTo(Date.parse(seg1.begin), seg1, { autoplay: true });
  assert.equal(playbackUrls.length, 1);
  assert.equal(playbackUrls[0].start, '2026-12-04T10:00:00.000Z');
  assert.equal(playbackUrls[0].end, '2026-12-04T10:02:00.000Z');

  // Early in window (95s remaining) -> no prefetch yet
  video.currentTime = 25;
  video.dispatch('timeupdate');
  assert.equal(prefetchCalls.length, 0);

  // Within 20s of window end (19s remaining) -> prefetches [10:02, 10:03) once
  video.currentTime = 101;
  video.dispatch('timeupdate');
  video.currentTime = 110;
  video.dispatch('timeupdate');
  assert.equal(prefetchCalls.length, 1);
  assert.equal(prefetchCalls[0].start, '2026-12-04T10:02:00.000Z');
  assert.equal(prefetchCalls[0].end, '2026-12-04T10:03:00.000Z');
  assert.equal(prefetchCalls[0].segmentName, '/mnt/sd/seg1.dav');
  assert.equal(prefetchCalls[0].signal.aborted, false);

  // Window 1 ends -> auto-advances to window 2 inside seg1, preserving rate/volume/mute
  video.ended = true;
  video.paused = true;
  video.dispatch('ended');
  await Promise.resolve();

  assert.equal(playbackUrls.length, 2);
  assert.equal(playbackUrls[1].start, '2026-12-04T10:02:00.000Z');
  assert.equal(playbackUrls[1].end, '2026-12-04T10:03:00.000Z');
  assert.equal(video.playbackRate, 2);
  assert.equal(video.volume, 0.4);
  assert.equal(video.muted, true);

  // Window 2 (60s): at 45s (15s remaining), prefetches seg2 [10:10:00, 10:10:15)
  video.currentTime = 45;
  video.dispatch('timeupdate');
  assert.equal(prefetchCalls.length, 2);
  assert.equal(prefetchCalls[1].segmentBegin, seg2.begin);
  assert.equal(prefetchCalls[1].start, seg2.begin);
  assert.equal(prefetchCalls[1].end, seg2.end);

  // Window 2 ends -> auto-advances to seg2
  video.ended = true;
  video.paused = true;
  video.dispatch('ended');
  await Promise.resolve();

  assert.equal(playbackUrls.length, 3);
  assert.equal(playbackUrls[2].start, seg2.begin);
  assert.equal(playbackUrls[2].end, seg2.end);

  // Inside final segment seg2: no next segment, so timeupdate does NOT prefetch
  video.currentTime = 5;
  video.dispatch('timeupdate');
  assert.equal(prefetchCalls.length, 2);

  // Final segment ends -> stops cleanly without starting a new load
  video.ended = true;
  video.paused = true;
  video.dispatch('ended');
  await Promise.resolve();

  assert.equal(playbackUrls.length, 3);
  assert.equal(player.getState().state, 'paused');
  assert.equal(endedEvents[endedEvents.length - 1].reachedDayEnd, true);
});

test('RecordingPlayer aborts pending prefetch request on seekTo and stop', async () => {
  const seg1 = {
    name: '/mnt/sd/seg1.dav',
    begin: '2026-12-04T10:00:00.000Z',
    end: '2026-12-04T10:10:00.000Z',
  };
  const video = createMockVideo();
  const signals = [];

  const player = new RecordingPlayer({
    videoEl: video,
    cameraId: '1',
    segments: [seg1],
    buildPlaybackUrl: (_camId, params) => `/playback?start=${params.start}&end=${params.end}`,
    prefetchWindow: async (_camId, _params, reqOpts) => {
      signals.push(reqOpts.signal);
    },
  });

  await player.seekTo(Date.parse(seg1.begin), seg1, { autoplay: true });
  video.currentTime = 105;
  video.dispatch('timeupdate');
  assert.equal(signals.length, 1);
  assert.equal(signals[0].aborted, false);

  // Seeking to another timestamp aborts pending prefetch
  await player.seekTo(Date.parse('2026-12-04T10:03:00.000Z'), seg1, { autoplay: true });
  assert.equal(signals[0].aborted, true);

  video.currentTime = 105;
  video.dispatch('timeupdate');
  assert.equal(signals.length, 2);
  assert.equal(signals[1].aborted, false);

  player.stop();
  assert.equal(signals[1].aborted, true);
});

test('resolveEventPlaybackTarget seeks to event_timestamp - 5s clamped to matching segment start', () => {
  const segA = {
    name: 'a.dav',
    begin: '2026-12-04T09:59:40.000Z',
    end: '2026-12-04T09:59:59.000Z',
  };
  const segB = {
    name: 'b.dav',
    begin: '2026-12-04T10:00:00.000Z',
    end: '2026-12-04T10:05:00.000Z',
  };
  const segments = [segA, segB];

  // Event well inside segB -> target is event - 5s
  const mid = resolveEventPlaybackTarget(segments, '2026-12-04T10:01:12.000Z');
  assert.equal(mid.segment, segB);
  assert.equal(mid.targetMs, Date.parse('2026-12-04T10:01:07.000Z'));

  // Event 2s after segB.begin (even though segA ended 1s earlier) -> stays in segB and clamps to segB.begin
  const nearStart = resolveEventPlaybackTarget(segments, '2026-12-04T10:00:02.000Z');
  assert.equal(nearStart.segment, segB);
  assert.equal(nearStart.targetMs, Date.parse(segB.begin));

  // Event at exact segB.end -> falls back to event - 5s inside segB
  const atEnd = resolveEventPlaybackTarget(segments, '2026-12-04T10:05:00.000Z');
  assert.equal(atEnd.segment, segB);
  assert.equal(atEnd.targetMs, Date.parse('2026-12-04T10:04:55.000Z'));

  // Event in empty gap -> returns null
  const inGap = resolveEventPlaybackTarget(segments, '2026-12-04T11:00:00.000Z');
  assert.equal(inGap, null);
});

test('executeEventDeepLink loads timeline once for event camera/day, seeks to event - 5s, and starts playback without timeline markers', async () => {
  const seg = {
    name: '/mnt/sd/ev.dav',
    begin: '2026-12-04T14:20:00.000Z',
    end: '2026-12-04T14:30:00.000Z',
  };
  const calls = [];
  const feedback = [];
  const playheads = [];
  let timelineLoadCount = 0;

  const evTimestamp = new Date(2026, 11, 4, 14, 21, 0).toISOString();
  const expectedDateKey = '2026-12-04';

  const result = await executeEventDeepLink(
    {
      ensureCamerasLoaded: async () => {
        calls.push('ensureCameras');
      },
      selectCamera: (cameraId) => {
        calls.push(`selectCamera:${cameraId}`);
      },
      selectDate: (dateKey) => {
        calls.push(`selectDate:${dateKey}`);
      },
      setTimeInput: (timeStr) => {
        calls.push(`setTime:${timeStr}`);
      },
      loadTimeline: async () => {
        timelineLoadCount += 1;
        calls.push('loadTimeline');
        return [seg];
      },
      setPlayhead: (ms) => {
        playheads.push(ms);
      },
      setFeedback: (msg, tone) => {
        feedback.push({ msg, tone });
      },
      seekAndPlay: async (targetMs, targetSeg) => {
        calls.push(`seekAndPlay:${targetMs}:${targetSeg.name}`);
        return true;
      },
    },
    {
      camera_id: 7,
      timestamp: evTimestamp,
    },
  );

  // Align seg with the local-time event created above for deterministic assertion
  assert.equal(timelineLoadCount, 1);
  assert.equal(calls[0], 'ensureCameras');
  assert.equal(calls[1], 'selectCamera:7');
  assert.equal(calls[2], `selectDate:${expectedDateKey}`);
  assert.equal(calls[4], 'loadTimeline');
  assert.equal(result.matched, false); // seg is UTC 14:20 while local event may differ by TZ; verified below with matching UTC seg

  // Now verify with exact UTC-aligned event timestamp inside seg
  calls.length = 0;
  playheads.length = 0;
  feedback.length = 0;
  timelineLoadCount = 0;
  const matchedResult = await executeEventDeepLink(
    {
      ensureCamerasLoaded: async () => {},
      selectCamera: (cameraId) => calls.push(`selectCamera:${cameraId}`),
      selectDate: (dateKey) => calls.push(`selectDate:${dateKey}`),
      setTimeInput: () => {},
      loadTimeline: async () => {
        timelineLoadCount += 1;
        return [seg];
      },
      setPlayhead: (ms) => playheads.push(ms),
      setFeedback: (msg, tone) => feedback.push({ msg, tone }),
      seekAndPlay: async (targetMs, targetSeg) => {
        calls.push(`seekAndPlay:${targetMs}:${targetSeg.name}`);
        return true;
      },
    },
    {
      camera_id: 7,
      timestamp: '2026-12-04T14:21:00.000Z',
    },
  );

  const expectedTargetMs = Date.parse('2026-12-04T14:20:55.000Z');
  assert.equal(timelineLoadCount, 1);
  assert.equal(matchedResult.matched, true);
  assert.equal(matchedResult.targetMs, expectedTargetMs);
  assert.deepEqual(playheads, [expectedTargetMs]);
  assert.ok(calls.includes(`seekAndPlay:${expectedTargetMs}:${seg.name}`));
  assert.equal(feedback[0].tone, 'info');
});

test('ApiClient.getRecordingTimeline attaches playback timing headers without breaking array contract and RecordingPlayer.setTimingConfig applies them', async () => {
  const seg = {
    name: '/mnt/sd/a.dav',
    begin: '2026-12-04T10:00:00.000Z',
    end: '2026-12-04T10:10:00.000Z',
  };
  const origFetch = globalThis.fetch;
  const origLocalStorage = globalThis.localStorage;
  const storage = new Map([['oet_auth_token', 'jwt-abc']]);
  globalThis.localStorage = {
    getItem: (k) => storage.get(k) ?? null,
    setItem: (k, v) => storage.set(k, v),
    removeItem: (k) => storage.delete(k),
  };

  let fetchedUrls = [];
  globalThis.fetch = async (url) => {
    fetchedUrls.push(String(url));
    if (String(url).includes('/recordings/timeline')) {
      return new Response(JSON.stringify([seg]), {
        status: 200,
        headers: {
          'Content-Type': 'application/json',
          'X-Playback-Window-Seconds': '60',
          'X-Playback-Prefetch-Lead-Seconds': '10',
        },
      });
    }
    return new Response(new Blob(['MP4'], { type: 'video/mp4' }), {
      status: 200,
      headers: {
        'Content-Type': 'video/mp4',
        'Content-Disposition': 'attachment; filename="clip_test.mp4"',
      },
    });
  };

  try {
    const client = new ApiClient();
    const segments = await client.getRecordingTimeline(
      1,
      '2026-12-04T00:00:00Z',
      '2026-12-05T00:00:00Z',
    );
    assert.equal(Array.isArray(segments), true);
    assert.equal(segments.length, 1);
    assert.deepEqual(segments[0], seg);
    assert.deepEqual(segments.timing, {
      windowSeconds: 60,
      prefetchLeadSeconds: 10,
    });
    assert.deepEqual(parsePlaybackTimingHeaders(new Headers()), {
      windowSeconds: undefined,
      prefetchLeadSeconds: undefined,
    });

    const video = createMockVideo();
    const playbackUrls = [];
    const prefetchCalls = [];
    const player = new RecordingPlayer({
      videoEl: video,
      cameraId: '1',
      segments,
      buildPlaybackUrl: (_camId, params) => {
        playbackUrls.push(params);
        return `/playback?start=${params.start}&end=${params.end}`;
      },
      prefetchWindow: async (_camId, params) => {
        prefetchCalls.push(params);
      },
    });
    assert.equal(player.windowSeconds, DEFAULT_WINDOW_SECONDS);
    assert.equal(player.prefetchLeadSeconds, DEFAULT_PREFETCH_LEAD_SECONDS);

    player.setTimingConfig(segments.timing);
    assert.equal(player.windowSeconds, 60);
    assert.equal(player.prefetchLeadSeconds, 10);

    await player.seekTo(Date.parse(seg.begin), seg, { autoplay: true });
    assert.equal(playbackUrls[0].start, '2026-12-04T10:00:00.000Z');
    assert.equal(playbackUrls[0].end, '2026-12-04T10:01:00.000Z');

    // With 10s lead on a 60s window: at 45s (15s left) no prefetch; at 51s (9s left) prefetches [10:01, 10:02)
    video.currentTime = 45;
    video.dispatch('timeupdate');
    assert.equal(prefetchCalls.length, 0);
    video.currentTime = 51;
    video.dispatch('timeupdate');
    assert.equal(prefetchCalls.length, 1);
    assert.equal(prefetchCalls[0].start, '2026-12-04T10:01:00.000Z');
    assert.equal(prefetchCalls[0].end, '2026-12-04T10:02:00.000Z');

    // Empty timing resets back to 120 / 20 defaults
    player.setTimingConfig({});
    assert.equal(player.windowSeconds, 120);
    assert.equal(player.prefetchLeadSeconds, 20);

    // downloadRecordingClip uses clip endpoint cleanly
    const clipRes = await client.downloadRecordingClip(
      1,
      '2026-12-04T10:00:00.000Z',
      '2026-12-04T10:01:00.000Z',
    );
    assert.equal(clipRes.filename, 'clip_test.mp4');
    assert.ok(fetchedUrls.some((u) => u.startsWith('/api/v1/cameras/1/recordings/clip?')));
  } finally {
    globalThis.fetch = origFetch;
    globalThis.localStorage = origLocalStorage;
  }
});

test('App.openRecordingsForEvent suppresses async hashchange so recordingsComp.load() is not triggered mid-deep-link', async () => {
  const origWindow = globalThis.window;
  const origDocument = globalThis.document;

  const hashListeners = [];
  const locationState = { _hash: '#events' };
  Object.defineProperty(locationState, 'hash', {
    get() {
      return this._hash;
    },
    set(val) {
      this._hash = val;
      queueMicrotask(() => {
        for (const fn of hashListeners) fn();
      });
    },
  });

  globalThis.window = {
    location: locationState,
    addEventListener(type, fn) {
      if (type === 'hashchange') hashListeners.push(fn);
    },
  };
  globalThis.document = {
    querySelectorAll: () => [],
  };

  try {
    const calls = [];
    const app = Object.create(App.prototype);
    app.currentTab = 'events';
    app.camerasComp = {
      cameras: [{ id: 1, name: 'Cam1' }],
      loadCameras: () => calls.push('cameras.load'),
      handleTabLeave: () => {},
    };
    app.eventsComp = { load: () => calls.push('events.load') };
    app.detectorComp = { load: () => calls.push('detector.load') };
    app.settingsComp = { load: () => calls.push('settings.load') };
    app.recordingsComp = {
      handleTabLeave: () => {},
      load: () => {
        calls.push('recordings.load');
      },
      openForEvent: async (ev) => {
        calls.push(`openForEvent:start:${ev.camera_id}`);
        await Promise.resolve();
        await Promise.resolve();
        calls.push(`openForEvent:end:${ev.camera_id}`);
      },
    };
    app.initHashChangeListener();

    await app.openRecordingsForEvent({ camera_id: 1, timestamp: '2026-12-04T10:00:00Z' });
    // Flush any remaining microtasks
    await Promise.resolve();

    assert.equal(locationState.hash, '#recordings');
    assert.equal(app.currentTab, 'recordings');
    assert.deepEqual(calls, ['openForEvent:start:1', 'openForEvent:end:1']);

    // Browser Back/Forward hashchange to a different tab still switches properly
    locationState._hash = '#events';
    for (const fn of hashListeners) fn();
    assert.equal(app.currentTab, 'events');
    assert.ok(calls.includes('events.load'));
  } finally {
    globalThis.window = origWindow;
    globalThis.document = origDocument;
  }
});

test('resolveManualClipRange resolves post-midnight end/start times on midnight-crossing segments without false Start>=End error', () => {
  const bounds = getLocalDayBounds('2026-12-04');
  const segStart = new Date(2026, 11, 4, 23, 50, 0, 0);
  const segEnd = new Date(2026, 11, 5, 0, 10, 0, 0);
  const midnightSeg = {
    name: '/mnt/sd/midnight.dav',
    begin: segStart.toISOString(),
    end: segEnd.toISOString(),
  };

  // Start before midnight (23:58:00), End after midnight (00:05:00) -> resolves End on next day
  const crossRes = resolveManualClipRange({
    segments: [midnightSeg],
    activeSegment: midnightSeg,
    startRaw: '23:58:00',
    endRaw: '00:05:00',
    viewStartMs: bounds.viewStartMs,
    viewEndMs: bounds.viewEndMs,
    movedEdge: 'end',
  });
  assert.ok(crossRes.range, `expected valid range, got error: ${crossRes.error}`);
  assert.equal(crossRes.range.startMs, new Date(2026, 11, 4, 23, 58, 0, 0).getTime());
  assert.equal(crossRes.range.endMs, new Date(2026, 11, 5, 0, 5, 0, 0).getTime());

  // Both Start (00:01:00) and End (00:05:00) in the post-midnight tail of the active segment
  const tailRes = resolveManualClipRange({
    segments: [midnightSeg],
    activeSegment: midnightSeg,
    startRaw: '00:01:00',
    endRaw: '00:05:00',
    viewStartMs: bounds.viewStartMs,
    viewEndMs: bounds.viewEndMs,
    movedEdge: 'both',
  });
  assert.ok(tailRes.range, `expected valid post-midnight range, got error: ${tailRes.error}`);
  assert.equal(tailRes.range.startMs, new Date(2026, 11, 5, 0, 1, 0, 0).getTime());
  assert.equal(tailRes.range.endMs, new Date(2026, 11, 5, 0, 5, 0, 0).getTime());

  // Backward times on the same evening (23:58:00 -> 23:55:00) still fail with Start >= End error
  const backwardSameDay = resolveManualClipRange({
    segments: [midnightSeg],
    activeSegment: midnightSeg,
    startRaw: '23:58:00',
    endRaw: '23:55:00',
    viewStartMs: bounds.viewStartMs,
    viewEndMs: bounds.viewEndMs,
    movedEdge: 'end',
  });
  assert.equal(backwardSameDay.error, 'Start time must be earlier than End time.');

  // Non-midnight segment does not shift End to next day
  const daySeg = {
    name: '/mnt/sd/day.dav',
    begin: new Date(2026, 11, 4, 10, 0, 0, 0).toISOString(),
    end: new Date(2026, 11, 4, 10, 15, 0, 0).toISOString(),
  };
  const nonMidnight = resolveManualClipRange({
    segments: [daySeg],
    activeSegment: daySeg,
    startRaw: '10:05:00',
    endRaw: '00:05:00',
    viewStartMs: bounds.viewStartMs,
    viewEndMs: bounds.viewEndMs,
    movedEdge: 'end',
  });
  assert.equal(nonMidnight.error, 'Start time must be earlier than End time.');
});
