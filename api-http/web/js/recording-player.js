import { api } from './api.js';
import {
  clampNumber,
  findSegmentAtTime,
  formatLocalTimeHMS,
} from './recording-timeline.js';

export const DEFAULT_WINDOW_SECONDS = 120;
export const DEFAULT_PREFETCH_LEAD_SECONDS = 20;

function segmentMatches(a, b) {
  if (!a || !b) return false;
  if (a === b) return true;
  return (
    a.begin === b.begin &&
    a.end === b.end &&
    (a.name || '') === (b.name || '')
  );
}

/**
 * Computes a bounded playback window `[windowStartMs, windowEndMs]` inside `segment`
 * starting at `targetMs` (clamped to the segment bounds) and capped to `windowSeconds`.
 */
export function computePlaybackWindow(
  segment,
  targetMs,
  windowSeconds = DEFAULT_WINDOW_SECONDS,
) {
  if (!segment) return null;
  const segmentBeginMs = Date.parse(segment.begin);
  const segmentEndMs = Date.parse(segment.end);
  if (
    !Number.isFinite(segmentBeginMs) ||
    !Number.isFinite(segmentEndMs) ||
    segmentEndMs <= segmentBeginMs
  ) {
    return null;
  }

  const maxSeekMs = Math.max(segmentBeginMs, segmentEndMs - 1000);
  const safeTargetMs = Number.isFinite(targetMs)
    ? clampNumber(targetMs, segmentBeginMs, maxSeekMs)
    : segmentBeginMs;
  const windowSpanMs = Math.max(1, Number(windowSeconds) || DEFAULT_WINDOW_SECONDS) * 1000;
  const windowStartMs = safeTargetMs;
  const windowEndMs = Math.min(segmentEndMs, windowStartMs + windowSpanMs);

  if (windowEndMs <= windowStartMs) {
    return null;
  }

  return {
    segmentBeginMs,
    segmentEndMs,
    windowStartMs,
    windowEndMs,
    seekOffsetSecs: 0,
  };
}

/**
 * Returns true when `timestampMs` lies within `[windowStartMs, windowEndMs)`.
 */
export function isTimestampInWindow(win, timestampMs) {
  if (!win || !Number.isFinite(timestampMs)) return false;
  return win.windowStartMs <= timestampMs && timestampMs < win.windowEndMs;
}

/**
 * Resolves absolute UTC/epoch wall-clock ms from the active window start and `<video>.currentTime`.
 */
export function resolvePlaybackWallClockMs(win, videoCurrentTimeSecs) {
  if (!win) return null;
  const offsetMs = Math.round(Math.max(0, Number(videoCurrentTimeSecs) || 0) * 1000);
  return Math.min(win.windowEndMs, win.windowStartMs + offsetMs);
}

/**
 * Resolves the next playback window inside `activeSegment`, or the start of the
 * next `RecordingSegment` of the day when `activeSegment` finishes, or `null` at day end.
 */
export function computeNextPlaybackTarget(
  segments,
  activeSegment,
  activeWindow,
  windowSeconds = DEFAULT_WINDOW_SECONDS,
) {
  if (!activeSegment || !activeWindow) return null;
  const remainingInSegmentMs = activeWindow.segmentEndMs - activeWindow.windowEndMs;
  if (remainingInSegmentMs >= 1000) {
    const win = computePlaybackWindow(
      activeSegment,
      activeWindow.windowEndMs,
      windowSeconds,
    );
    if (win) {
      return {
        segment: activeSegment,
        targetMs: win.windowStartMs,
        window: win,
        isSegmentTransition: false,
      };
    }
  }

  if (!Array.isArray(segments) || segments.length === 0) return null;
  let idx = segments.findIndex((seg) => segmentMatches(seg, activeSegment));
  if (idx === -1) {
    idx = segments.findIndex(
      (seg) => seg && seg.begin === activeSegment.begin && seg.end === activeSegment.end,
    );
  }

  let nextSegment = null;
  if (idx >= 0) {
    for (let i = idx + 1; i < segments.length; i += 1) {
      const candidate = segments[i];
      if (!candidate) continue;
      const b = Date.parse(candidate.begin);
      const e = Date.parse(candidate.end);
      if (Number.isFinite(b) && Number.isFinite(e) && e > b) {
        nextSegment = candidate;
        break;
      }
    }
  } else {
    for (const candidate of segments) {
      if (!candidate) continue;
      const b = Date.parse(candidate.begin);
      const e = Date.parse(candidate.end);
      if (
        Number.isFinite(b) &&
        Number.isFinite(e) &&
        e > b &&
        b >= activeWindow.segmentEndMs
      ) {
        nextSegment = candidate;
        break;
      }
    }
  }

  if (!nextSegment) return null;
  const beginMs = Date.parse(nextSegment.begin);
  const win = computePlaybackWindow(nextSegment, beginMs, windowSeconds);
  if (!win) return null;
  return {
    segment: nextSegment,
    targetMs: win.windowStartMs,
    window: win,
    isSegmentTransition: true,
  };
}

/**
 * Returns true when lookahead prefetch should be scheduled for the next window/interval.
 */
export function shouldTriggerPrefetch({
  state,
  remainingWindowSecs,
  prefetchLeadSeconds = DEFAULT_PREFETCH_LEAD_SECONDS,
  alreadyPrefetched = false,
  nextTarget = null,
} = {}) {
  if (state !== 'playing' || alreadyPrefetched || !nextTarget) {
    return false;
  }
  const lead = Math.max(1, Number(prefetchLeadSeconds) || DEFAULT_PREFETCH_LEAD_SECONDS);
  return Number.isFinite(remainingWindowSecs) && remainingWindowSecs <= lead;
}

/**
 * Resolves the target timestamp (`event_timestamp - leadSeconds`, clamped to the matching
 * segment start) for `#events` deep-link playback.
 */
export function resolveEventPlaybackTarget(segments, eventTimestamp, leadSeconds = 5) {
  if (!Array.isArray(segments) || segments.length === 0) return null;
  const eventMs =
    typeof eventTimestamp === 'number' ? eventTimestamp : Date.parse(eventTimestamp);
  if (!Number.isFinite(eventMs)) return null;

  const safeLeadMs = Math.max(0, Number(leadSeconds) || 0) * 1000;
  const desiredMs = eventMs - safeLeadMs;
  const seg =
    findSegmentAtTime(segments, eventMs) || findSegmentAtTime(segments, desiredMs);
  if (!seg) return null;

  const segBeginMs = Date.parse(seg.begin);
  const segEndMs = Date.parse(seg.end);
  if (!Number.isFinite(segBeginMs) || !Number.isFinite(segEndMs) || segEndMs <= segBeginMs) {
    return null;
  }

  const maxSeekMs = Math.max(segBeginMs, segEndMs - 1000);
  const targetMs = clampNumber(desiredMs, segBeginMs, maxSeekMs);
  return {
    segment: seg,
    targetMs,
    eventMs,
  };
}

/**
 * Per-camera HTML5 `<video>` recording player managing bounded playback windows,
 * in-window seeking, playback rate/volume controls, and lifecycle abort hooks.
 */
export class RecordingPlayer {
  constructor(options = {}) {
    this.videoEl = options.videoEl || null;
    this.cameraId = options.cameraId ?? null;
    this.segments = Array.isArray(options.segments) ? options.segments : [];
    this.windowSeconds = options.windowSeconds ?? DEFAULT_WINDOW_SECONDS;
    this.prefetchLeadSeconds = options.prefetchLeadSeconds ?? DEFAULT_PREFETCH_LEAD_SECONDS;
    this.autoAdvance = options.autoAdvance ?? true;
    this.buildPlaybackUrl =
      options.buildPlaybackUrl || ((camId, params) => api.getRecordingPlaybackUrl(camId, params));
    this.prefetchWindow =
      options.prefetchWindow ||
      ((camId, params, reqOpts) => api.prefetchRecordingPlayback(camId, params, reqOpts));

    this.onStateChange = options.onStateChange || null;
    this.onTimeUpdate = options.onTimeUpdate || null;
    this.onTimeProgress = options.onTimeProgress || null;
    this.onWindowEnded = options.onWindowEnded || null;
    this.onAuthError = options.onAuthError || null;

    this.state = 'idle';
    this.activeSegment = null;
    this.activeWindow = null;
    this.playbackRate = 1;
    this.volume = 1;
    this.muted = false;
    this.errorMessage = '';
    this.requestSeq = 0;
    this.lastSeekRequest = null;
    this.activeWindowPrefetched = false;
    this.prefetchAbortController = null;

    this.eventAbort = new AbortController();
    this.bindVideoEvents();
  }

  bindVideoEvents() {
    if (!this.videoEl) return;
    const signal = this.eventAbort.signal;

    this.videoEl.addEventListener(
      'loadedmetadata',
      () => {
        if (this.state === 'idle') return;
        this.videoEl.playbackRate = this.playbackRate;
        this.videoEl.volume = this.volume;
        this.videoEl.muted = this.muted;
        this.emitTimeUpdate();
      },
      { signal },
    );

    this.videoEl.addEventListener(
      'canplay',
      () => {
        if (this.state === 'loading' && this.videoEl.paused) {
          this.setState('paused');
        }
      },
      { signal },
    );

    this.videoEl.addEventListener(
      'waiting',
      () => {
        if (this.activeWindow && this.state !== 'idle' && this.state !== 'error') {
          this.setState('loading');
        }
      },
      { signal },
    );

    this.videoEl.addEventListener(
      'playing',
      () => {
        if (!this.activeWindow) return;
        this.errorMessage = '';
        this.videoEl.playbackRate = this.playbackRate;
        this.setState('playing');
      },
      { signal },
    );

    this.videoEl.addEventListener(
      'pause',
      () => {
        if (
          this.activeWindow &&
          !this.videoEl.ended &&
          this.state !== 'idle' &&
          this.state !== 'error'
        ) {
          this.setState('paused');
        }
      },
      { signal },
    );

    this.videoEl.addEventListener(
      'timeupdate',
      () => {
        if (!this.activeWindow || this.state === 'idle') return;
        const timestampMs = this.getCurrentTimestampMs();
        this.emitTimeUpdate();
        if (timestampMs !== null) {
          const remainingWindowSecs = Math.max(
            0,
            (this.activeWindow.windowEndMs - timestampMs) / 1000,
          );
          this.onTimeProgress?.({
            cameraId: this.cameraId,
            timestampMs,
            remainingWindowSecs,
            segment: this.activeSegment,
            window: this.activeWindow,
          });
          this.maybeSchedulePrefetch(remainingWindowSecs);
        }
      },
      { signal },
    );

    this.videoEl.addEventListener(
      'ended',
      () => {
        if (!this.activeWindow || this.state === 'idle') return;
        const seqBefore = this.requestSeq;
        const nextTarget = this.autoAdvance
          ? computeNextPlaybackTarget(
              this.segments,
              this.activeSegment,
              this.activeWindow,
              this.windowSeconds,
            )
          : null;
        const reachedDayEnd = nextTarget === null;

        this.onWindowEnded?.({
          cameraId: this.cameraId,
          segment: this.activeSegment,
          window: this.activeWindow,
          nextTarget,
          reachedDayEnd,
        });

        if (nextTarget && seqBefore === this.requestSeq) {
          this.seekTo(nextTarget.targetMs, nextTarget.segment, {
            autoplay: true,
            forceReload: true,
          });
          return;
        }

        if (seqBefore === this.requestSeq && this.state !== 'idle') {
          this.setState('paused');
          this.emitTimeUpdate();
        }
      },
      { signal },
    );

    this.videoEl.addEventListener(
      'error',
      () => {
        if (this.state === 'idle' || !this.videoEl.getAttribute('src')) {
          return;
        }
        const mediaErr = this.videoEl.error;
        const message = mediaErr?.message || 'Unable to load recording playback window.';
        this.errorMessage = message;
        this.setState('error');
        this.onAuthError?.();
      },
      { signal },
    );
  }

  setState(nextState) {
    this.state = nextState;
    this.onStateChange?.(this.getState());
  }

  getCurrentTimestampMs() {
    if (!this.activeWindow || !this.videoEl) return null;
    return resolvePlaybackWallClockMs(this.activeWindow, this.videoEl.currentTime);
  }

  getState() {
    return {
      cameraId: this.cameraId,
      state: this.state,
      activeSegment: this.activeSegment,
      activeWindow: this.activeWindow,
      currentTimestampMs: this.getCurrentTimestampMs(),
      playbackRate: this.playbackRate,
      volume: this.volume,
      muted: this.muted,
      errorMessage: this.errorMessage,
    };
  }

  emitTimeUpdate() {
    this.onTimeUpdate?.({
      cameraId: this.cameraId,
      timestampMs: this.getCurrentTimestampMs(),
      segment: this.activeSegment,
      window: this.activeWindow,
    });
  }

  setCamera(cameraId, segments = []) {
    const normalized = cameraId === '' || cameraId === null || cameraId === undefined
      ? null
      : String(cameraId);
    if (this.cameraId !== normalized) {
      this.stop();
      this.cameraId = normalized;
    }
    this.setSegments(segments);
  }

  setSegments(segments) {
    this.segments = Array.isArray(segments) ? segments : [];
  }

  setTimingConfig({ windowSeconds, prefetchLeadSeconds } = {}) {
    const win = Number(windowSeconds);
    this.windowSeconds =
      Number.isFinite(win) && win > 0 ? win : DEFAULT_WINDOW_SECONDS;
    const lead = Number(prefetchLeadSeconds);
    this.prefetchLeadSeconds =
      Number.isFinite(lead) && lead > 0 ? lead : DEFAULT_PREFETCH_LEAD_SECONDS;
  }

  async seekTo(timestampMs, segment = null, options = {}) {
    const { autoplay = true, forceReload = false } = options;
    if (!this.cameraId || !this.videoEl) return false;

    const targetSeg = segment || findSegmentAtTime(this.segments, timestampMs);
    if (!targetSeg) return false;

    const sameSegment =
      this.activeWindow &&
      this.activeWindow.cameraId === this.cameraId &&
      this.activeWindow.segment.begin === targetSeg.begin &&
      this.activeWindow.segment.end === targetSeg.end;

    if (
      !forceReload &&
      sameSegment &&
      isTimestampInWindow(this.activeWindow, timestampMs) &&
      this.videoEl.readyState >= 1
    ) {
      const offsetSecs = Math.max(0, (timestampMs - this.activeWindow.windowStartMs) / 1000);
      this.videoEl.currentTime = offsetSecs;
      this.lastSeekRequest = { timestampMs, segment: targetSeg };
      this.emitTimeUpdate();
      if (autoplay) {
        await this.play();
      }
      return true;
    }

    const win = computePlaybackWindow(targetSeg, timestampMs, this.windowSeconds);
    if (!win) return false;

    const seq = ++this.requestSeq;
    this.activeWindowPrefetched = false;
    this.abortPendingPrefetch();
    const url = this.buildPlaybackUrl(this.cameraId, {
      segmentBegin: targetSeg.begin,
      segmentEnd: targetSeg.end,
      start: new Date(win.windowStartMs).toISOString(),
      end: new Date(win.windowEndMs).toISOString(),
      segmentName: targetSeg.name,
    });

    this.activeSegment = targetSeg;
    this.activeWindow = {
      cameraId: this.cameraId,
      segment: targetSeg,
      ...win,
      url,
    };
    this.lastSeekRequest = { timestampMs: win.windowStartMs, segment: targetSeg };
    this.errorMessage = '';
    this.setState('loading');
    this.emitTimeUpdate();

    this.videoEl.src = url;
    this.videoEl.playbackRate = this.playbackRate;
    this.videoEl.volume = this.volume;
    this.videoEl.muted = this.muted;
    this.videoEl.load();

    if (autoplay) {
      try {
        await this.videoEl.play();
        if (seq !== this.requestSeq) return false;
      } catch (err) {
        if (seq !== this.requestSeq) return false;
        if (err?.name !== 'AbortError') {
          this.setState('paused');
        }
      }
    }
    return true;
  }

  async play() {
    if (!this.videoEl || !this.activeWindow) return;
    try {
      this.videoEl.playbackRate = this.playbackRate;
      await this.videoEl.play();
    } catch (err) {
      if (err?.name !== 'AbortError') {
        this.setState('paused');
      }
    }
  }

  pause() {
    if (!this.videoEl || !this.activeWindow) return;
    this.videoEl.pause();
  }

  async togglePlay() {
    if (!this.videoEl || !this.activeWindow) return;
    if (this.videoEl.paused || this.videoEl.ended) {
      if (this.videoEl.ended) {
        this.videoEl.currentTime = 0;
      }
      await this.play();
    } else {
      this.pause();
    }
  }

  async seekRelative(deltaSeconds) {
    const currentMs = this.getCurrentTimestampMs();
    if (currentMs === null || !this.activeSegment) return false;

    const targetMs = currentMs + deltaSeconds * 1000;
    const segInBounds = findSegmentAtTime(this.segments, targetMs);
    const seg = segInBounds || this.activeSegment;
    const segBeginMs = Date.parse(seg.begin);
    const segEndMs = Date.parse(seg.end);
    const clampedTargetMs = clampNumber(
      targetMs,
      segBeginMs,
      Math.max(segBeginMs, segEndMs - 1000),
    );
    const shouldPlay = this.state === 'playing' || this.state === 'loading';
    return await this.seekTo(clampedTargetMs, seg, { autoplay: shouldPlay });
  }

  async retry() {
    if (!this.lastSeekRequest) return false;
    return await this.seekTo(this.lastSeekRequest.timestampMs, this.lastSeekRequest.segment, {
      autoplay: true,
      forceReload: true,
    });
  }

  setPlaybackRate(rate) {
    const numeric = Number(rate);
    if (![0.5, 1, 2, 4].includes(numeric)) return;
    this.playbackRate = numeric;
    if (this.videoEl) {
      this.videoEl.playbackRate = numeric;
    }
    this.onStateChange?.(this.getState());
  }

  setVolume(volume) {
    const clamped = clampNumber(Number(volume), 0, 1);
    if (!Number.isFinite(clamped)) return;
    this.volume = clamped;
    if (clamped > 0 && this.muted) {
      this.muted = false;
    }
    if (this.videoEl) {
      this.videoEl.volume = this.volume;
      this.videoEl.muted = this.muted;
    }
    this.onStateChange?.(this.getState());
  }

  setMuted(muted) {
    this.muted = Boolean(muted);
    if (this.videoEl) {
      this.videoEl.muted = this.muted;
    }
    this.onStateChange?.(this.getState());
  }

  toggleMute() {
    this.setMuted(!this.muted);
  }

  abortPendingPrefetch() {
    if (this.prefetchAbortController) {
      this.prefetchAbortController.abort();
      this.prefetchAbortController = null;
    }
  }

  maybeSchedulePrefetch(remainingWindowSecs) {
    if (!this.cameraId || !this.activeSegment || !this.activeWindow) return;
    const nextTarget = computeNextPlaybackTarget(
      this.segments,
      this.activeSegment,
      this.activeWindow,
      this.windowSeconds,
    );
    if (
      !shouldTriggerPrefetch({
        state: this.state,
        remainingWindowSecs,
        prefetchLeadSeconds: this.prefetchLeadSeconds,
        alreadyPrefetched: this.activeWindowPrefetched,
        nextTarget,
      })
    ) {
      return;
    }

    this.activeWindowPrefetched = true;
    this.abortPendingPrefetch();
    const controller = new AbortController();
    this.prefetchAbortController = controller;

    Promise.resolve(
      this.prefetchWindow(
        this.cameraId,
        {
          segmentBegin: nextTarget.segment.begin,
          segmentEnd: nextTarget.segment.end,
          start: new Date(nextTarget.window.windowStartMs).toISOString(),
          end: new Date(nextTarget.window.windowEndMs).toISOString(),
          segmentName: nextTarget.segment.name,
        },
        { signal: controller.signal },
      ),
    ).catch(() => {
      // Background prefetch failures must never disrupt active playback
    });
  }

  stop() {
    this.requestSeq += 1;
    this.activeWindowPrefetched = false;
    this.abortPendingPrefetch();
    this.activeSegment = null;
    this.activeWindow = null;
    this.errorMessage = '';
    if (this.videoEl) {
      this.videoEl.pause();
      this.videoEl.removeAttribute('src');
      this.videoEl.load();
    }
    this.setState('idle');
    this.emitTimeUpdate();
  }

  abort() {
    this.stop();
  }

  destroy() {
    this.stop();
    this.eventAbort.abort();
  }
}

export function formatActiveIntervalLabel(segment) {
  if (!segment) return 'No interval active';
  return `${formatLocalTimeHMS(Date.parse(segment.begin))} – ${formatLocalTimeHMS(Date.parse(segment.end))}`;
}
