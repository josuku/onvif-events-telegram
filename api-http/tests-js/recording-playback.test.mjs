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
import { executeEventDeepLink } from '../web/js/components/recordings.js';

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
