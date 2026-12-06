/**
 * Interactive 24-hour Day Timeline module built against generic [viewStartMs, viewEndMs]
 * viewport math so future zoom/pan can reuse all coordinate and segment helpers.
 */

export const MAX_CLIP_SECONDS = 600;
export const MIN_CLIP_SECONDS = 1;
export const MIN_VIEW_SPAN_MS = 60_000;
export const WHEEL_ZOOM_FACTOR = 0.78;
export const PAN_DRAG_THRESHOLD_PX = 6;
const DAY_MS = 86_400_000;

function pad2(n) {
  return String(n).padStart(2, '0');
}

export function formatLocalTimeHMS(ms) {
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return '--:--:--';
  return `${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
}

export function formatLocalTimeHM(ms) {
  const d = new Date(ms);
  if (Number.isNaN(d.getTime())) return '--:--';
  return `${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
}

/**
 * Returns local midnight [viewStartMs, viewEndMs] for a 'YYYY-MM-DD' local date key.
 * Handles 23h/25h DST transitions accurately via Date local calendar arithmetic.
 */
export function getLocalDayBounds(dateKey) {
  if (typeof dateKey !== 'string') return null;
  const parts = dateKey.trim().split('-').map(Number);
  if (parts.length !== 3 || parts.some((n) => !Number.isFinite(n))) {
    return null;
  }
  const [year, month, day] = parts;
  const start = new Date(year, month - 1, day, 0, 0, 0, 0);
  const end = new Date(year, month - 1, day + 1, 0, 0, 0, 0);
  if (Number.isNaN(start.getTime()) || Number.isNaN(end.getTime())) {
    return null;
  }
  return {
    viewStartMs: start.getTime(),
    viewEndMs: end.getTime(),
  };
}

/**
 * Shifts a 'YYYY-MM-DD' local date key by `deltaDays` without UTC midnight drift.
 */
export function shiftLocalDateKey(dateKey, deltaDays) {
  const parts = typeof dateKey === 'string' ? dateKey.trim().split('-').map(Number) : [];
  if (parts.length !== 3 || parts.some((n) => !Number.isFinite(n))) {
    return '';
  }
  const [year, month, day] = parts;
  const shifted = new Date(year, month - 1, day + deltaDays, 12, 0, 0, 0);
  if (Number.isNaN(shifted.getTime())) return '';
  return `${shifted.getFullYear()}-${pad2(shifted.getMonth() + 1)}-${pad2(shifted.getDate())}`;
}

export function clampNumber(value, min, max) {
  return Math.min(max, Math.max(min, value));
}

/**
 * Resolves a normalized [0, 1] timeline pointer ratio from a DOMRect,
 * mapping clientY when the timeline lives inside a 90deg clockwise rotated
 * portrait CSS fullscreen stage.
 */
export function resolveTimelinePointerRatio(clientX, clientY, rect, isRotatedPortrait = false) {
  if (!rect) return null;
  if (isRotatedPortrait) {
    if (!(rect.height > 0)) return null;
    return clampNumber((clientY - rect.top) / rect.height, 0, 1);
  }
  if (!(rect.width > 0)) return null;
  return clampNumber((clientX - rect.left) / rect.width, 0, 1);
}

export function timeToRatio(timeMs, viewStartMs, viewEndMs) {
  const span = viewEndMs - viewStartMs;
  if (!(span > 0)) return 0;
  return (timeMs - viewStartMs) / span;
}

export function ratioToTimeMs(ratio, viewStartMs, viewEndMs) {
  const span = viewEndMs - viewStartMs;
  if (!(span > 0)) return viewStartMs;
  return Math.round(viewStartMs + clampNumber(ratio, 0, 1) * span);
}

/**
 * Normalizes RecordingSegment entries into viewport percentages, visually clamping
 * midnight-crossing segments to [viewStartMs, viewEndMs] while preserving the
 * original UTC segment object for playback/clip requests.
 */
export function computeSegmentBarRects(segments, viewStartMs, viewEndMs) {
  const span = viewEndMs - viewStartMs;
  if (!Array.isArray(segments) || !(span > 0)) return [];

  const rects = [];
  for (let i = 0; i < segments.length; i += 1) {
    const segment = segments[i];
    if (!segment) continue;
    const segStartMs = Date.parse(segment.begin);
    const segEndMs = Date.parse(segment.end);
    if (!Number.isFinite(segStartMs) || !Number.isFinite(segEndMs)) continue;
    if (segEndMs <= viewStartMs || segStartMs >= viewEndMs || segEndMs <= segStartMs) {
      continue;
    }

    const clampedStartMs = Math.max(segStartMs, viewStartMs);
    const clampedEndMs = Math.min(segEndMs, viewEndMs);
    const leftPct = ((clampedStartMs - viewStartMs) / span) * 100;
    const rawWidthPct = ((clampedEndMs - clampedStartMs) / span) * 100;
    const widthPct = Math.max(0.25, Math.min(100 - leftPct, rawWidthPct));

    rects.push({
      index: i,
      segment,
      segStartMs,
      segEndMs,
      clampedStartMs,
      clampedEndMs,
      leftPct,
      widthPct,
    });
  }
  return rects;
}

/**
 * Half-open [begin, end) segment lookup at `targetMs`.
 */
export function findSegmentAtTime(segments, targetMs) {
  if (!Array.isArray(segments) || !Number.isFinite(targetMs)) return null;
  for (const seg of segments) {
    if (!seg) continue;
    const beginMs = Date.parse(seg.begin);
    const endMs = Date.parse(seg.end);
    if (Number.isFinite(beginMs) && Number.isFinite(endMs) && beginMs <= targetMs && targetMs < endMs) {
      return seg;
    }
  }
  return null;
}

/**
 * Parses a local 'HH:MM:SS' (or 'HH:MM') string on the calendar day of `viewStartMs`.
 */
export function parseDayTimeHMS(hmsStr, viewStartMs) {
  if (typeof hmsStr !== 'string' || !Number.isFinite(viewStartMs)) return null;
  const match = hmsStr.trim().match(/^(\d{1,2}):(\d{2})(?::(\d{2}))?$/);
  if (!match) return null;
  const hours = Number(match[1]);
  const minutes = Number(match[2]);
  const seconds = match[3] !== undefined ? Number(match[3]) : 0;
  if (
    !Number.isInteger(hours) ||
    !Number.isInteger(minutes) ||
    !Number.isInteger(seconds) ||
    hours < 0 ||
    hours > 23 ||
    minutes < 0 ||
    minutes > 59 ||
    seconds < 0 ||
    seconds > 59
  ) {
    return null;
  }
  const day = new Date(viewStartMs);
  const resolved = new Date(
    day.getFullYear(),
    day.getMonth(),
    day.getDate(),
    hours,
    minutes,
    seconds,
    0,
  );
  const ms = resolved.getTime();
  return Number.isFinite(ms) ? ms : null;
}

/**
 * Formats clip duration in seconds for display.
 */
export function formatClipDuration(durationSecs) {
  const secs = Math.max(0, Math.round(Number(durationSecs) || 0));
  const m = Math.floor(secs / 60);
  const s = secs % 60;
  if (m > 0) {
    return `${m}m ${pad2(s)}s (${secs}s / ${MAX_CLIP_SECONDS}s max)`;
  }
  return `${s}s (${secs}s / ${MAX_CLIP_SECONDS}s max)`;
}

/**
 * Clamps a candidate `[startMs, endMs]` clip range inside a single `RecordingSegment`
 * and `<= maxClipSeconds`, keeping the non-moved handle anchored when possible.
 */
export function clampClipRangeToSegment(
  segment,
  startMs,
  endMs,
  movedEdge = 'both',
  maxClipSeconds = MAX_CLIP_SECONDS,
  minClipMs = MIN_CLIP_SECONDS * 1000,
) {
  if (!segment) return null;
  const segStartMs = Date.parse(segment.begin);
  const segEndMs = Date.parse(segment.end);
  if (
    !Number.isFinite(segStartMs) ||
    !Number.isFinite(segEndMs) ||
    segEndMs <= segStartMs
  ) {
    return null;
  }

  const effectiveMinMs = Math.min(minClipMs, segEndMs - segStartMs);
  const maxSpanMs = Math.max(effectiveMinMs, Number(maxClipSeconds) * 1000);

  let s = Number.isFinite(startMs) ? startMs : segStartMs;
  let e = Number.isFinite(endMs) ? endMs : Math.min(segEndMs, segStartMs + maxSpanMs);

  if (movedEdge === 'start') {
    e = clampNumber(e, segStartMs + effectiveMinMs, segEndMs);
    const minAllowedStart = Math.max(segStartMs, e - maxSpanMs);
    const maxAllowedStart = e - effectiveMinMs;
    s = clampNumber(s, minAllowedStart, maxAllowedStart);
  } else if (movedEdge === 'end') {
    s = clampNumber(s, segStartMs, segEndMs - effectiveMinMs);
    const minAllowedEnd = s + effectiveMinMs;
    const maxAllowedEnd = Math.min(segEndMs, s + maxSpanMs);
    e = clampNumber(e, minAllowedEnd, maxAllowedEnd);
  } else {
    s = clampNumber(s, segStartMs, segEndMs - effectiveMinMs);
    e = clampNumber(e, s + effectiveMinMs, Math.min(segEndMs, s + maxSpanMs));
  }

  return {
    segment,
    segStartMs,
    segEndMs,
    startMs: s,
    endMs: e,
  };
}

/**
 * Picks an initial single-segment clip range anchored around `anchorMs` (or the first segment).
 */
export function computeInitialClipRange(
  segments,
  anchorMs = null,
  maxClipSeconds = MAX_CLIP_SECONDS,
  defaultSpanSeconds = 60,
) {
  if (!Array.isArray(segments) || segments.length === 0) return null;

  let targetSeg = Number.isFinite(anchorMs) ? findSegmentAtTime(segments, anchorMs) : null;
  if (!targetSeg) {
    targetSeg = segments.find((seg) => {
      if (!seg) return false;
      const b = Date.parse(seg.begin);
      const e = Date.parse(seg.end);
      return Number.isFinite(b) && Number.isFinite(e) && e > b;
    });
  }
  if (!targetSeg) return null;

  const segStartMs = Date.parse(targetSeg.begin);
  const segEndMs = Date.parse(targetSeg.end);
  const spanMs = Math.min(
    Math.max(1000, defaultSpanSeconds * 1000),
    maxClipSeconds * 1000,
    segEndMs - segStartMs,
  );

  let startMs = Number.isFinite(anchorMs)
    ? clampNumber(anchorMs, segStartMs, Math.max(segStartMs, segEndMs - spanMs))
    : segStartMs;
  const endMs = Math.min(segEndMs, startMs + spanMs);
  startMs = Math.max(segStartMs, endMs - spanMs);

  return clampClipRangeToSegment(targetSeg, startMs, endMs, 'both', maxClipSeconds);
}

/**
 * Resolves and validates manual HH:MM:SS clip inputs against `segments` on `[viewStartMs, viewEndMs]`,
 * resolving post-midnight times (`+ 86_400_000 ms`) when the active clip segment crosses midnight (`segEndMs > viewEndMs`).
 */
export function resolveManualClipRange({
  segments = [],
  activeSegment = null,
  startRaw = '',
  endRaw = '',
  viewStartMs,
  viewEndMs,
  movedEdge = 'both',
  maxClipSeconds = MAX_CLIP_SECONDS,
} = {}) {
  if (!Array.isArray(segments) || segments.length === 0) {
    return { error: 'No recording segments available on this day.', field: null };
  }

  let startMs = parseDayTimeHMS(startRaw, viewStartMs);
  if (startMs === null) {
    return {
      error: 'Start time must use HH:MM:SS format (00:00:00 – 23:59:59).',
      field: 'start',
    };
  }
  let endMs = parseDayTimeHMS(endRaw, viewStartMs);
  if (endMs === null) {
    return {
      error: 'End time must use HH:MM:SS format (00:00:00 – 23:59:59).',
      field: 'end',
    };
  }

  const activeSegStartMs = activeSegment ? Date.parse(activeSegment.begin) : NaN;
  const activeSegEndMs = activeSegment ? Date.parse(activeSegment.end) : NaN;
  const activeCrossesMidnight =
    Number.isFinite(activeSegStartMs) &&
    Number.isFinite(activeSegEndMs) &&
    Number.isFinite(viewEndMs) &&
    activeSegEndMs > viewEndMs;

  if (activeCrossesMidnight) {
    const sameDayMatch = segments.some((seg) => {
      const b = Date.parse(seg?.begin);
      const e = Date.parse(seg?.end);
      return Number.isFinite(b) && Number.isFinite(e) && b <= startMs && endMs <= e;
    });

    const startNextDayMs = startMs + DAY_MS;
    if (
      !sameDayMatch &&
      startMs < activeSegStartMs &&
      startNextDayMs >= activeSegStartMs &&
      startNextDayMs <= activeSegEndMs
    ) {
      startMs = startNextDayMs;
    }

    if (
      endMs < startMs &&
      (endMs < activeSegStartMs || endMs + DAY_MS <= activeSegEndMs)
    ) {
      endMs += DAY_MS;
    }
  }

  if (startMs >= endMs) {
    return {
      error: 'Start time must be earlier than End time.',
      field: movedEdge === 'start' ? 'start' : 'end',
    };
  }
  if (endMs - startMs > maxClipSeconds * 1000) {
    return {
      error: `Clip duration cannot exceed ${maxClipSeconds} seconds (10 minutes).`,
      field: movedEdge === 'start' ? 'start' : 'end',
    };
  }

  const containingSeg = segments.find((seg) => {
    const b = Date.parse(seg?.begin);
    const e = Date.parse(seg?.end);
    return Number.isFinite(b) && Number.isFinite(e) && b <= startMs && endMs <= e;
  });

  if (!containingSeg) {
    const hint = activeSegment
      ? ` (${formatLocalTimeHMS(Date.parse(activeSegment.begin))} – ${formatLocalTimeHMS(Date.parse(activeSegment.end))})`
      : '';
    return {
      error: `Clip range must stay within a single continuous recording segment${hint}.`,
      field: movedEdge === 'start' ? 'start' : 'end',
    };
  }

  return {
    range: clampClipRangeToSegment(containingSeg, startMs, endMs, movedEdge, maxClipSeconds),
  };
}

/**
 * Computes a zoomed [viewStartMs, viewEndMs] viewport keeping `anchorRatio` stationary,
 * clamped between `minSpanMs` and `[dayStartMs, dayEndMs]`.
 */
export function computeZoomedViewport({
  dayStartMs,
  dayEndMs,
  viewStartMs,
  viewEndMs,
  zoomFactor = 1,
  anchorRatio = 0.5,
  minSpanMs = MIN_VIEW_SPAN_MS,
} = {}) {
  const daySpan = dayEndMs - dayStartMs;
  if (!(daySpan > 0)) {
    return { viewStartMs, viewEndMs };
  }
  const effectiveMinSpan = Math.min(Math.max(1000, minSpanMs), daySpan);
  const currentSpan =
    Number.isFinite(viewEndMs - viewStartMs) && viewEndMs > viewStartMs
      ? viewEndMs - viewStartMs
      : daySpan;
  const safeFactor = Number.isFinite(zoomFactor) && zoomFactor > 0 ? zoomFactor : 1;
  const targetSpan = clampNumber(Math.round(currentSpan * safeFactor), effectiveMinSpan, daySpan);
  const ratio = clampNumber(Number.isFinite(anchorRatio) ? anchorRatio : 0.5, 0, 1);
  const anchorMs = viewStartMs + currentSpan * ratio;

  const rawStart = Math.round(anchorMs - targetSpan * ratio);
  const nextStart = clampNumber(rawStart, dayStartMs, dayEndMs - targetSpan);
  return {
    viewStartMs: nextStart,
    viewEndMs: nextStart + targetSpan,
  };
}

/**
 * Pans [viewStartMs, viewEndMs] by a normalized track ratio drag delta (`currentRatio - startRatio`)
 * while preserving the current span and clamping inside [dayStartMs, dayEndMs].
 */
export function panViewportByRatioDelta({
  dayStartMs,
  dayEndMs,
  viewStartMs,
  viewEndMs,
  deltaRatio = 0,
} = {}) {
  const daySpan = dayEndMs - dayStartMs;
  const span = viewEndMs - viewStartMs;
  if (!(daySpan > 0) || !(span > 0)) {
    return { viewStartMs, viewEndMs };
  }
  const clampedSpan = Math.min(span, daySpan);
  const delta = Number.isFinite(deltaRatio) ? deltaRatio : 0;
  const rawStart = Math.round(viewStartMs - delta * clampedSpan);
  const nextStart = clampNumber(rawStart, dayStartMs, dayEndMs - clampedSpan);
  return {
    viewStartMs: nextStart,
    viewEndMs: nextStart + clampedSpan,
  };
}

/**
 * Computes a combined pinch-zoom + midpoint-pan viewport from two-finger gesture metrics.
 */
export function computePinchViewport({
  dayStartMs,
  dayEndMs,
  initialViewStartMs,
  initialViewEndMs,
  startDistance,
  currentDistance,
  startMidRatio = 0.5,
  currentMidRatio = 0.5,
  minSpanMs = MIN_VIEW_SPAN_MS,
} = {}) {
  const daySpan = dayEndMs - dayStartMs;
  const initialSpan = initialViewEndMs - initialViewStartMs;
  if (!(daySpan > 0) || !(initialSpan > 0)) {
    return { viewStartMs: initialViewStartMs, viewEndMs: initialViewEndMs };
  }

  const effectiveMinSpan = Math.min(Math.max(1000, minSpanMs), daySpan);
  const safeStartDist = Math.max(8, Number(startDistance) || 0);
  const safeCurrentDist = Math.max(8, Number(currentDistance) || 0);
  const scale = safeStartDist / safeCurrentDist;
  const targetSpan = clampNumber(Math.round(initialSpan * scale), effectiveMinSpan, daySpan);

  const startRatio = clampNumber(Number.isFinite(startMidRatio) ? startMidRatio : 0.5, 0, 1);
  const currRatio = clampNumber(Number.isFinite(currentMidRatio) ? currentMidRatio : 0.5, 0, 1);
  const pinnedMs = initialViewStartMs + initialSpan * startRatio;
  const rawStart = Math.round(pinnedMs - targetSpan * currRatio);
  const nextStart = clampNumber(rawStart, dayStartMs, dayEndMs - targetSpan);

  return {
    viewStartMs: nextStart,
    viewEndMs: nextStart + targetSpan,
  };
}

/**
 * Frames a target [startMs, endMs] range (e.g. an initial Clip Selection) into a comfortable
 * zoomed viewport so mobile clip handles start visibly separated.
 */
export function computeClipFocusViewport({
  dayStartMs,
  dayEndMs,
  startMs,
  endMs,
  minSpanMs = 300_000,
  maxSpanMs = 7_200_000,
} = {}) {
  const daySpan = dayEndMs - dayStartMs;
  if (!(daySpan > 0)) {
    return { viewStartMs: dayStartMs, viewEndMs: dayEndMs };
  }
  const effectiveMin = Math.min(minSpanMs, daySpan);
  const effectiveMax = Math.min(maxSpanMs, daySpan);
  const clipSpan = Math.max(1000, (Number(endMs) || 0) - (Number(startMs) || 0));
  const targetSpan = clampNumber(Math.round(clipSpan * 4), effectiveMin, effectiveMax);

  const clampedStart = clampNumber(Number(startMs) || dayStartMs, dayStartMs, dayEndMs);
  const clampedEnd = clampNumber(Number(endMs) || clampedStart, clampedStart, dayEndMs);
  const centerMs = (clampedStart + clampedEnd) / 2;
  const nextStart = clampNumber(Math.round(centerMs - targetSpan / 2), dayStartMs, dayEndMs - targetSpan);

  return {
    viewStartMs: nextStart,
    viewEndMs: nextStart + targetSpan,
  };
}

/**
 * Formats a concise human label for the current timeline zoom window span.
 */
export function formatZoomSpanLabel(spanMs, daySpanMs = DAY_MS) {
  const safeSpan = Math.max(1000, Math.round(Number(spanMs) || 0));
  if (daySpanMs > 0 && safeSpan >= daySpanMs - 1000) {
    return '24h';
  }
  const totalSecs = Math.round(safeSpan / 1000);
  const hours = Math.floor(totalSecs / 3600);
  const mins = Math.floor((totalSecs % 3600) / 60);
  const secs = totalSecs % 60;
  if (hours > 0) {
    return mins > 0 ? `${hours}h ${mins}m` : `${hours}h`;
  }
  if (mins > 0) {
    return secs > 0 ? `${mins}m ${secs}s` : `${mins}m`;
  }
  return `${secs}s`;
}

const ADAPTIVE_TICK_STEPS_MS = [
  15_000,
  30_000,
  60_000,
  120_000,
  300_000,
  600_000,
  900_000,
  1_800_000,
  3_600_000,
  7_200_000,
  10_800_000,
];

/**
 * Computes evenly spaced adaptive ticks (hours, minutes, or seconds) for any [viewStartMs, viewEndMs] viewport.
 */
export function buildAdaptiveTicks(viewStartMs, viewEndMs, targetTicks = 8) {
  const span = viewEndMs - viewStartMs;
  if (!(span > 0)) return [];

  const stepMs =
    ADAPTIVE_TICK_STEPS_MS.find((s) => span / s <= targetTicks) ||
    ADAPTIVE_TICK_STEPS_MS[ADAPTIVE_TICK_STEPS_MS.length - 1];
  const includeSeconds = stepMs < 60_000;

  const startDate = new Date(viewStartMs);
  const localMidnight = new Date(
    startDate.getFullYear(),
    startDate.getMonth(),
    startDate.getDate(),
    0,
    0,
    0,
    0,
  ).getTime();

  const ticks = [];
  const firstIndex = Math.ceil((viewStartMs - localMidnight) / stepMs);
  for (let idx = firstIndex; ; idx += 1) {
    const cursor = localMidnight + idx * stepMs;
    if (cursor > viewEndMs) break;
    const d = new Date(cursor);
    const isEndMidnight =
      cursor === viewEndMs &&
      d.getHours() === 0 &&
      d.getMinutes() === 0 &&
      d.getSeconds() === 0;
    const leftPct = clampNumber(((cursor - viewStartMs) / span) * 100, 0, 100);
    const label = isEndMidnight
      ? '24:00'
      : includeSeconds
        ? formatLocalTimeHMS(cursor)
        : formatLocalTimeHM(cursor);
    ticks.push({ ms: cursor, leftPct, label });
  }

  return ticks;
}

/**
 * Computes evenly spaced hour ticks for any [viewStartMs, viewEndMs] viewport.
 */
export function buildHourTicks(viewStartMs, viewEndMs, stepHours = 3) {
  const span = viewEndMs - viewStartMs;
  if (!(span > 0)) return [];

  const ticks = [];
  const startDate = new Date(viewStartMs);
  const aligned = new Date(
    startDate.getFullYear(),
    startDate.getMonth(),
    startDate.getDate(),
    startDate.getHours(),
    0,
    0,
    0,
  );
  if (aligned.getTime() < viewStartMs) {
    aligned.setHours(aligned.getHours() + 1);
  }

  for (let cursor = aligned.getTime(); cursor <= viewEndMs; ) {
    const d = new Date(cursor);
    const hour = d.getHours();
    if (hour % stepHours === 0 || cursor === viewStartMs || cursor === viewEndMs) {
      const leftPct = clampNumber(((cursor - viewStartMs) / span) * 100, 0, 100);
      const label = cursor === viewEndMs && hour === 0 ? '24:00' : formatLocalTimeHM(cursor);
      ticks.push({ ms: cursor, leftPct, label });
    }
    const next = new Date(cursor);
    next.setHours(next.getHours() + 1);
    cursor = next.getTime();
  }
  return ticks;
}

export class RecordingTimeline {
  constructor(containerEl, options = {}) {
    this.containerEl = containerEl;
    this.onSeekAttempt = options.onSeekAttempt || null;
    this.onGapClick = options.onGapClick || null;
    this.onClipChange = options.onClipChange || null;
    this.onScrubStart = options.onScrubStart || null;
    this.onScrubEnd = options.onScrubEnd || null;
    this.isRotated = options.isRotated || null;

    const today = new Date();
    const todayKey = `${today.getFullYear()}-${pad2(today.getMonth() + 1)}-${pad2(today.getDate())}`;
    const bounds = getLocalDayBounds(todayKey);
    this.dayStartMs = bounds.viewStartMs;
    this.dayEndMs = bounds.viewEndMs;
    this.viewStartMs = bounds.viewStartMs;
    this.viewEndMs = bounds.viewEndMs;
    this.segments = [];
    this.playheadMs = null;
    this.feedbackText = '';
    this.feedbackTone = 'neutral';
    this.clipMode = false;
    this.clipRange = null;
    this.activeDragEdge = null;
    this.activePointerId = null;
    this.activePointers = new Map();
    this.panState = null;
    this.pinchState = null;
    this.suppressNextClick = false;
    this.currentTouchPointerIsPrimary = false;

    this.buildDom();
  }

  buildDom() {
    if (!this.containerEl) return;
    this.containerEl.innerHTML = `
      <div class="timeline-header">
        <div class="timeline-summary-meta">
          <span class="timeline-legend-item">
            <span class="timeline-legend-swatch" aria-hidden="true"></span>
            <span id="timeline-recorded-summary">0 segments recorded</span>
          </span>
        </div>
        <div class="timeline-zoom-controls" role="group" aria-label="Timeline zoom controls">
          <button type="button" class="btn btn-secondary btn-sm timeline-zoom-btn timeline-zoom-out-btn" aria-label="Zoom out timeline" title="Zoom out (-)">−</button>
          <span class="timeline-zoom-label" aria-live="off">24h</span>
          <button type="button" class="btn btn-secondary btn-sm timeline-zoom-btn timeline-zoom-in-btn" aria-label="Zoom in timeline" title="Zoom in (+)">+</button>
          <button type="button" class="btn btn-secondary btn-sm timeline-zoom-btn timeline-zoom-reset-btn hidden" aria-label="Reset timeline zoom to 24 hours" title="Reset zoom (24h)">24h</button>
        </div>
        <div id="timeline-feedback" class="timeline-feedback" aria-live="polite"></div>
      </div>
      <div class="timeline-viewport" role="group" aria-label="24-hour recording timeline">
        <div class="timeline-track" tabindex="0" aria-label="Recording timeline track. Click a recorded interval to select a time. Scroll or pinch to zoom, drag when zoomed to pan.">
          <div class="timeline-segments-layer"></div>
          <div class="timeline-clip-overlay hidden">
            <div class="timeline-clip-window" aria-hidden="true"></div>
            <button
              type="button"
              class="timeline-clip-handle timeline-clip-handle-start"
              role="slider"
              aria-label="Clip start time. Use left and right arrow keys to adjust."
            ></button>
            <button
              type="button"
              class="timeline-clip-handle timeline-clip-handle-end"
              role="slider"
              aria-label="Clip end time. Use left and right arrow keys to adjust."
            ></button>
          </div>
          <div class="timeline-playhead hidden" aria-hidden="true"></div>
          <div class="timeline-hover-line hidden" aria-hidden="true"></div>
        </div>
        <div class="timeline-tooltip hidden" role="tooltip"></div>
        <div class="timeline-ticks" aria-hidden="true"></div>
      </div>
    `;

    this.summaryEl = this.containerEl.querySelector('#timeline-recorded-summary');
    this.feedbackEl = this.containerEl.querySelector('#timeline-feedback');
    this.zoomOutBtn = this.containerEl.querySelector('.timeline-zoom-out-btn');
    this.zoomInBtn = this.containerEl.querySelector('.timeline-zoom-in-btn');
    this.zoomResetBtn = this.containerEl.querySelector('.timeline-zoom-reset-btn');
    this.zoomLabelEl = this.containerEl.querySelector('.timeline-zoom-label');
    this.viewportEl = this.containerEl.querySelector('.timeline-viewport');
    this.trackEl = this.containerEl.querySelector('.timeline-track');
    this.segmentsLayerEl = this.containerEl.querySelector('.timeline-segments-layer');
    this.clipOverlayEl = this.containerEl.querySelector('.timeline-clip-overlay');
    this.clipWindowEl = this.containerEl.querySelector('.timeline-clip-window');
    this.clipStartHandleEl = this.containerEl.querySelector('.timeline-clip-handle-start');
    this.clipEndHandleEl = this.containerEl.querySelector('.timeline-clip-handle-end');
    this.playheadEl = this.containerEl.querySelector('.timeline-playhead');
    this.hoverLineEl = this.containerEl.querySelector('.timeline-hover-line');
    this.tooltipEl = this.containerEl.querySelector('.timeline-tooltip');
    this.ticksEl = this.containerEl.querySelector('.timeline-ticks');

    this.bindEvents();
    this.render();
  }

  bindEvents() {
    if (!this.trackEl) return;
    const gestureEl = this.viewportEl || this.trackEl;

    this.zoomOutBtn?.addEventListener('click', () => {
      this.zoomBy(1 / WHEEL_ZOOM_FACTOR, this.getDefaultZoomAnchorRatio());
    });

    this.zoomInBtn?.addEventListener('click', () => {
      this.zoomBy(WHEEL_ZOOM_FACTOR, this.getDefaultZoomAnchorRatio());
    });

    this.zoomResetBtn?.addEventListener('click', () => {
      this.resetZoom();
    });

    gestureEl.addEventListener('wheel', (e) => {
      e.preventDefault();
      const info = this.resolvePointer(e);
      if (this.isZoomed() && Math.abs(e.deltaX) > Math.abs(e.deltaY)) {
        const rect = this.trackEl.getBoundingClientRect();
        const axisLen = this.isTrackRotated() ? rect.height : rect.width;
        if (axisLen > 0) {
          const deltaRatio = -(e.deltaX / axisLen);
          const next = panViewportByRatioDelta({
            dayStartMs: this.dayStartMs,
            dayEndMs: this.dayEndMs,
            viewStartMs: this.viewStartMs,
            viewEndMs: this.viewEndMs,
            deltaRatio,
          });
          this.setZoomViewport(next.viewStartMs, next.viewEndMs);
        }
        return;
      }

      const delta = Math.abs(e.deltaY) >= Math.abs(e.deltaX) ? e.deltaY : e.deltaX;
      if (delta === 0) return;
      const factor = delta < 0 ? WHEEL_ZOOM_FACTOR : 1 / WHEEL_ZOOM_FACTOR;
      this.zoomBy(factor, info ? info.ratio : 0.5);
    }, { passive: false });

    const blockSafariGesture = (e) => {
      e.preventDefault();
    };
    gestureEl.addEventListener('gesturestart', blockSafariGesture, { passive: false });
    gestureEl.addEventListener('gesturechange', blockSafariGesture, { passive: false });

    gestureEl.addEventListener('touchstart', (e) => {
      if (e.target.closest?.('.timeline-clip-handle')) return;
      if (e.touches && e.touches.length === 1) {
        if (this.currentTouchPointerIsPrimary) {
          // Chromium fires pointerdown(isPrimary=true) before touchstart; it already purged stale entries.
          this.currentTouchPointerIsPrimary = false;
        } else {
          // Purge any ghost touch pointers left by dropped/off-target pointerup events.
          this.clearTouchGestures();
        }
      }
    }, { passive: true });

    const handleTouchReset = (e) => {
      if (!e.touches || e.touches.length === 0) {
        this.currentTouchPointerIsPrimary = false;
        this.clearTouchGestures();
      }
    };
    gestureEl.addEventListener('touchend', handleTouchReset, { passive: true });
    gestureEl.addEventListener('touchcancel', handleTouchReset, { passive: true });

    gestureEl.addEventListener('pointerdown', (e) => {
      if (e.target.closest?.('.timeline-clip-handle')) return;
      if (e.pointerType === 'mouse' && e.button !== 0) return;

      if (e.pointerType === 'touch') {
        if (e.isPrimary === true) {
          this.clearTouchGestures();
          this.currentTouchPointerIsPrimary = true;
        }
        this.activePointers.set(e.pointerId, { clientX: e.clientX, clientY: e.clientY });
        try {
          gestureEl.setPointerCapture(e.pointerId);
        } catch (_) {}

        if (this.activePointers.size === 2) {
          if (this.panState?.active) {
            this.onScrubEnd?.({ mode: 'pan' });
          }
          this.panState = null;
          this.trackEl.classList.remove('is-panning');
          this.hideTooltip();
          const metrics = this.computeTwoPointerMetrics();
          if (metrics) {
            this.pinchState = {
              initialViewStartMs: this.viewStartMs,
              initialViewEndMs: this.viewEndMs,
              startDistance: metrics.distance,
              startMidRatio: metrics.midRatio,
            };
            this.suppressNextClick = true;
            this.onScrubStart?.({ mode: 'pinch' });
          }
          return;
        }
      }

      if ((e.pointerType !== 'touch' || this.activePointers.size === 1) && this.isZoomed()) {
        const isRotated = this.isTrackRotated();
        this.panState = {
          pointerId: e.pointerId,
          startClientX: e.clientX,
          startClientY: e.clientY,
          startAxisPx: isRotated ? e.clientY : e.clientX,
          initialViewStartMs: this.viewStartMs,
          initialViewEndMs: this.viewEndMs,
          active: false,
        };
      }
    });

    gestureEl.addEventListener('pointermove', (e) => {
      if (this.activeDragEdge) return;

      if (e.pointerType === 'touch' && this.activePointers.has(e.pointerId)) {
        this.activePointers.set(e.pointerId, { clientX: e.clientX, clientY: e.clientY });
      }

      if (e.pointerType === 'touch' && this.pinchState && this.activePointers.size >= 2) {
        const metrics = this.computeTwoPointerMetrics();
        if (metrics) {
          const next = computePinchViewport({
            dayStartMs: this.dayStartMs,
            dayEndMs: this.dayEndMs,
            initialViewStartMs: this.pinchState.initialViewStartMs,
            initialViewEndMs: this.pinchState.initialViewEndMs,
            startDistance: this.pinchState.startDistance,
            currentDistance: metrics.distance,
            startMidRatio: this.pinchState.startMidRatio,
            currentMidRatio: metrics.midRatio,
          });
          this.setZoomViewport(next.viewStartMs, next.viewEndMs);
          this.suppressNextClick = true;
        }
        return;
      }

      if (this.panState && this.panState.pointerId === e.pointerId) {
        const isRotated = this.isTrackRotated();
        const currentAxisPx = isRotated ? e.clientY : e.clientX;
        const axisDeltaPx = currentAxisPx - this.panState.startAxisPx;
        if (!this.panState.active && Math.abs(axisDeltaPx) >= PAN_DRAG_THRESHOLD_PX) {
          this.panState.active = true;
          this.suppressNextClick = true;
          this.trackEl.classList.add('is-panning');
          this.hideTooltip();
          this.onScrubStart?.({ mode: 'pan', pointerId: e.pointerId });
          try {
            gestureEl.setPointerCapture(e.pointerId);
          } catch (_) {}
        }
        if (this.panState.active) {
          const rect = this.trackEl.getBoundingClientRect();
          const axisLen = isRotated ? rect.height : rect.width;
          if (axisLen > 0) {
            const next = panViewportByRatioDelta({
              dayStartMs: this.dayStartMs,
              dayEndMs: this.dayEndMs,
              viewStartMs: this.panState.initialViewStartMs,
              viewEndMs: this.panState.initialViewEndMs,
              deltaRatio: axisDeltaPx / axisLen,
            });
            this.setZoomViewport(next.viewStartMs, next.viewEndMs);
          }
          return;
        }
      }

      if (e.pointerType === 'touch') return;
      const info = this.resolvePointer(e);
      if (!info) return;
      this.showTooltip(info);
    });

    const releasePointer = (e) => {
      if (e.pointerType === 'touch') {
        this.activePointers.delete(e.pointerId);
        if (this.activePointers.size === 0) {
          this.currentTouchPointerIsPrimary = false;
        }
      }

      if (this.pinchState && this.activePointers.size < 2) {
        this.pinchState = null;
        this.onScrubEnd?.({ mode: 'pinch' });
      }

      if (this.panState && this.panState.pointerId === e.pointerId) {
        const wasActive = this.panState.active;
        this.panState = null;
        this.trackEl.classList.remove('is-panning');
        if (wasActive) {
          this.onScrubEnd?.({ mode: 'pan' });
        }
      }
    };

    gestureEl.addEventListener('pointerup', releasePointer);
    gestureEl.addEventListener('pointercancel', releasePointer);
    gestureEl.addEventListener('lostpointercapture', releasePointer);

    if (typeof window !== 'undefined') {
      window.addEventListener('pointerup', releasePointer);
      window.addEventListener('pointercancel', releasePointer);
      window.addEventListener('blur', () => {
        this.currentTouchPointerIsPrimary = false;
        this.clearTouchGestures();
      });
    }

    this.trackEl.addEventListener('pointerleave', () => {
      if (!this.activeDragEdge && !this.panState?.active && !this.pinchState) {
        this.hideTooltip();
      }
    });

    this.trackEl.addEventListener('click', (e) => {
      if (this.suppressNextClick) {
        this.suppressNextClick = false;
        return;
      }
      if (e.target.closest('.timeline-clip-handle')) return;
      const info = this.resolvePointer(e);
      if (!info) return;
      this.handleTrackSelect(info);
    });

    this.bindClipHandleEvents(this.clipStartHandleEl, 'start');
    this.bindClipHandleEvents(this.clipEndHandleEl, 'end');

    this.trackEl.addEventListener('keydown', (e) => {
      if (e.target.closest('.timeline-clip-handle')) return;
      if (e.key === '+' || e.key === '=') {
        e.preventDefault();
        this.zoomBy(WHEEL_ZOOM_FACTOR, this.getDefaultZoomAnchorRatio());
        return;
      }
      if (e.key === '-' || e.key === '_') {
        e.preventDefault();
        this.zoomBy(1 / WHEEL_ZOOM_FACTOR, this.getDefaultZoomAnchorRatio());
        return;
      }
      if (e.key === '0') {
        e.preventDefault();
        this.resetZoom();
        return;
      }
      if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight' && e.key !== 'Enter') return;
      if (this.segments.length === 0) {
        this.setFeedback(`No recording at ${formatLocalTimeHMS(this.viewStartMs)}`, 'warning');
        return;
      }
      e.preventDefault();
      const baseMs = this.playheadMs ?? Date.parse(this.segments[0].begin);
      const stepMs = e.shiftKey ? 60_000 : 10_000;
      const targetMs =
        e.key === 'ArrowLeft'
          ? clampNumber(baseMs - stepMs, this.dayStartMs, this.dayEndMs - 1)
          : e.key === 'ArrowRight'
            ? clampNumber(baseMs + stepMs, this.dayStartMs, this.dayEndMs - 1)
            : baseMs;
      const seg = findSegmentAtTime(this.segments, targetMs);
      this.handleTrackSelect({
        timestampMs: targetMs,
        segment: seg,
        ratio: timeToRatio(targetMs, this.viewStartMs, this.viewEndMs),
      });
    });
  }

  bindClipHandleEvents(handleEl, edge) {
    if (!handleEl) return;

    handleEl.addEventListener('click', (e) => {
      e.stopPropagation();
    });

    handleEl.addEventListener('pointerdown', (e) => {
      if ((e.pointerType === 'mouse' && e.button !== 0) || !this.clipMode || !this.clipRange) {
        return;
      }
      e.preventDefault();
      e.stopPropagation();
      this.activeDragEdge = edge;
      this.activePointerId = e.pointerId;
      handleEl.classList.add('dragging');
      this.onScrubStart?.({ edge, pointerId: e.pointerId });
      try {
        handleEl.setPointerCapture(e.pointerId);
      } catch (_) {}
    });

    handleEl.addEventListener('pointermove', (e) => {
      if (this.activeDragEdge !== edge || e.pointerId !== this.activePointerId || !this.clipRange) {
        return;
      }
      e.stopPropagation();
      const info = this.resolvePointer(e);
      if (!info) return;
      const nextStart = edge === 'start' ? info.timestampMs : this.clipRange.startMs;
      const nextEnd = edge === 'end' ? info.timestampMs : this.clipRange.endMs;
      const clamped = clampClipRangeToSegment(
        this.clipRange.segment,
        nextStart,
        nextEnd,
        edge,
        MAX_CLIP_SECONDS,
      );
      if (clamped) {
        this.clipRange = clamped;
        this.renderClipSelection();
        this.showTooltip({
          ratio: timeToRatio(
            edge === 'start' ? clamped.startMs : clamped.endMs,
            this.viewStartMs,
            this.viewEndMs,
          ),
          timestampMs: edge === 'start' ? clamped.startMs : clamped.endMs,
          segment: clamped.segment,
        });
        this.onClipChange?.(this.clipRange, { source: 'drag', edge });
      }
    });

    const endDrag = () => {
      if (this.activeDragEdge === edge) {
        this.activeDragEdge = null;
        this.activePointerId = null;
        handleEl.classList.remove('dragging');
        this.hideTooltip();
        this.onScrubEnd?.({ edge });
      }
    };

    handleEl.addEventListener('pointerup', endDrag);
    handleEl.addEventListener('pointercancel', endDrag);
    handleEl.addEventListener('lostpointercapture', endDrag);

    handleEl.addEventListener('keydown', (e) => {
      if (!this.clipMode || !this.clipRange) return;
      if (e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
      e.preventDefault();
      e.stopPropagation();
      const stepMs = e.ctrlKey || e.metaKey ? 60_000 : e.shiftKey ? 10_000 : 1_000;
      const delta = e.key === 'ArrowLeft' ? -stepMs : stepMs;
      const nextStart = edge === 'start' ? this.clipRange.startMs + delta : this.clipRange.startMs;
      const nextEnd = edge === 'end' ? this.clipRange.endMs + delta : this.clipRange.endMs;
      const clamped = clampClipRangeToSegment(
        this.clipRange.segment,
        nextStart,
        nextEnd,
        edge,
        MAX_CLIP_SECONDS,
      );
      if (clamped) {
        this.clipRange = clamped;
        this.renderClipSelection();
        this.onClipChange?.(this.clipRange, { source: 'keyboard', edge });
      }
    });
  }

  clearTouchGestures() {
    this.activePointers.clear();
    if (this.pinchState) {
      this.pinchState = null;
      this.onScrubEnd?.({ mode: 'pinch' });
    }
    if (this.panState) {
      const wasActive = this.panState.active;
      this.panState = null;
      this.trackEl?.classList.remove('is-panning');
      if (wasActive) {
        this.onScrubEnd?.({ mode: 'pan' });
      }
    }
  }

  isTrackRotated() {
    return Boolean(this.isRotated?.() || this.trackEl?.closest?.('.is-rotated-portrait'));
  }

  computeTwoPointerMetrics() {
    if (!this.trackEl || this.activePointers.size < 2) return null;
    const pts = Array.from(this.activePointers.values());
    const [p1, p2] = pts;
    const rect = this.trackEl.getBoundingClientRect();
    const isRotated = this.isTrackRotated();
    const axisLen = isRotated ? rect.height : rect.width;
    if (!(axisLen > 0)) return null;

    const r1 = resolveTimelinePointerRatio(p1.clientX, p1.clientY, rect, isRotated);
    const r2 = resolveTimelinePointerRatio(p2.clientX, p2.clientY, rect, isRotated);
    if (r1 === null || r2 === null) return null;

    const axisDist = Math.abs(isRotated ? p2.clientY - p1.clientY : p2.clientX - p1.clientX);
    const euclidDist = Math.hypot(p2.clientX - p1.clientX, p2.clientY - p1.clientY);
    return {
      distance: Math.max(axisDist, euclidDist * 0.5, 8),
      midRatio: clampNumber((r1 + r2) / 2, 0, 1),
    };
  }

  resolvePointer(e) {
    const rect = this.trackEl.getBoundingClientRect();
    const isRotated = this.isTrackRotated();
    const ratio = resolveTimelinePointerRatio(e.clientX, e.clientY, rect, isRotated);
    if (ratio === null) return null;
    const timestampMs = ratioToTimeMs(ratio, this.viewStartMs, this.viewEndMs);
    const segment = findSegmentAtTime(this.segments, timestampMs);
    return { ratio, timestampMs, segment };
  }

  handleTrackSelect({ timestampMs, segment }) {
    const timeLabel = formatLocalTimeHMS(timestampMs);
    if (!segment) {
      const message = `No recording at ${timeLabel}`;
      this.setFeedback(message, 'warning');
      this.onGapClick?.({ timestampMs, formattedTime: timeLabel, message });
      return;
    }

    this.setPlayhead(timestampMs);
    this.setFeedback(
      `Selected ${timeLabel} (${formatLocalTimeHMS(Date.parse(segment.begin))} – ${formatLocalTimeHMS(Date.parse(segment.end))})`,
      'info',
    );
    if (
      this.clipMode &&
      (!this.clipRange ||
        this.clipRange.segment.begin !== segment.begin ||
        this.clipRange.segment.end !== segment.end)
    ) {
      this.clipRange = computeInitialClipRange(this.segments, timestampMs);
      this.renderClipSelection();
      this.onClipChange?.(this.clipRange, { source: 'segment-switch' });
    }
    this.onSeekAttempt?.({ timestampMs, segment });
  }

  showTooltip({ ratio, timestampMs, segment }) {
    if (!this.tooltipEl || !this.hoverLineEl) return;
    const pct = clampNumber(ratio * 100, 0, 100);
    const timeLabel = formatLocalTimeHMS(timestampMs);
    const detail = segment
      ? `${formatLocalTimeHM(Date.parse(segment.begin))}–${formatLocalTimeHM(Date.parse(segment.end))}`
      : 'No recording';

    this.hoverLineEl.classList.remove('hidden');
    this.hoverLineEl.style.setProperty('--hover-left', `${pct.toFixed(4)}%`);

    this.tooltipEl.classList.remove('hidden', 'is-gap');
    if (!segment) {
      this.tooltipEl.classList.add('is-gap');
    }
    this.tooltipEl.textContent = `${timeLabel} • ${detail}`;
    this.tooltipEl.style.setProperty('--tooltip-left', `${clampNumber(pct, 8, 92).toFixed(4)}%`);
  }

  hideTooltip() {
    this.tooltipEl?.classList.add('hidden');
    this.hoverLineEl?.classList.add('hidden');
  }

  getDayBounds() {
    return {
      dayStartMs: this.dayStartMs,
      dayEndMs: this.dayEndMs,
    };
  }

  isZoomed() {
    return this.viewStartMs > this.dayStartMs + 500 || this.viewEndMs < this.dayEndMs - 500;
  }

  getDefaultZoomAnchorRatio() {
    let targetMs = null;
    if (this.clipMode && this.clipRange) {
      targetMs = (this.clipRange.startMs + this.clipRange.endMs) / 2;
    } else if (
      this.playheadMs !== null &&
      this.playheadMs >= this.viewStartMs &&
      this.playheadMs <= this.viewEndMs
    ) {
      targetMs = this.playheadMs;
    } else if (this.segments.length > 0) {
      const visible = this.segments.find((seg) => {
        const b = Date.parse(seg?.begin);
        const e = Date.parse(seg?.end);
        return Number.isFinite(b) && Number.isFinite(e) && e > this.viewStartMs && b < this.viewEndMs;
      });
      if (visible) {
        const b = Math.max(this.viewStartMs, Date.parse(visible.begin));
        const e = Math.min(this.viewEndMs, Date.parse(visible.end));
        targetMs = (b + e) / 2;
      }
    }
    if (targetMs === null) return 0.5;
    return clampNumber(timeToRatio(targetMs, this.viewStartMs, this.viewEndMs), 0.05, 0.95);
  }

  setViewport(dayStartMs, dayEndMs) {
    this.dayStartMs = dayStartMs;
    this.dayEndMs = dayEndMs;
    this.viewStartMs = dayStartMs;
    this.viewEndMs = dayEndMs;
    this.render();
  }

  setZoomViewport(viewStartMs, viewEndMs) {
    const daySpan = this.dayEndMs - this.dayStartMs;
    if (!(daySpan > 0)) return;
    const minSpan = Math.min(MIN_VIEW_SPAN_MS, daySpan);
    const requestedSpan = clampNumber(
      Math.round((Number(viewEndMs) || 0) - (Number(viewStartMs) || 0)),
      minSpan,
      daySpan,
    );
    const nextStart = clampNumber(
      Math.round(Number(viewStartMs) || this.dayStartMs),
      this.dayStartMs,
      this.dayEndMs - requestedSpan,
    );
    this.viewStartMs = nextStart;
    this.viewEndMs = nextStart + requestedSpan;
    this.renderSegments();
    this.renderClipSelection();
    this.renderTicks();
    this.renderPlayhead();
    this.renderZoomState();
  }

  zoomBy(factor, anchorRatio = 0.5) {
    const next = computeZoomedViewport({
      dayStartMs: this.dayStartMs,
      dayEndMs: this.dayEndMs,
      viewStartMs: this.viewStartMs,
      viewEndMs: this.viewEndMs,
      zoomFactor: factor,
      anchorRatio,
    });
    this.setZoomViewport(next.viewStartMs, next.viewEndMs);
  }

  resetZoom() {
    this.setZoomViewport(this.dayStartMs, this.dayEndMs);
  }

  focusRange(startMs, endMs) {
    const next = computeClipFocusViewport({
      dayStartMs: this.dayStartMs,
      dayEndMs: this.dayEndMs,
      startMs,
      endMs,
    });
    this.setZoomViewport(next.viewStartMs, next.viewEndMs);
  }

  setSegments(segments) {
    this.segments = Array.isArray(segments) ? segments : [];
    this.playheadMs = null;
    this.clipRange = this.clipMode ? computeInitialClipRange(this.segments, null) : null;
    this.setFeedback('', 'neutral');
    this.render();
    if (this.clipMode) {
      this.onClipChange?.(this.clipRange, { source: 'segments-reset' });
    }
  }

  setClipMode(enabled, anchorMs = null) {
    this.clipMode = Boolean(enabled);
    if (this.clipMode) {
      this.clipRange = computeInitialClipRange(
        this.segments,
        Number.isFinite(anchorMs) ? anchorMs : this.playheadMs,
      );
      if (this.clipRange && !this.isZoomed()) {
        this.focusRange(this.clipRange.startMs, this.clipRange.endMs);
      }
    } else {
      this.clipRange = null;
    }
    this.renderClipSelection();
    this.onClipChange?.(this.clipRange, { source: 'mode-toggle' });
    return this.clipRange;
  }

  setClipRange(nextRange) {
    if (!nextRange || !nextRange.segment) {
      this.clipRange = null;
      this.renderClipSelection();
      return null;
    }
    this.clipRange = clampClipRangeToSegment(
      nextRange.segment,
      nextRange.startMs,
      nextRange.endMs,
      'both',
      MAX_CLIP_SECONDS,
    );
    this.renderClipSelection();
    return this.clipRange;
  }

  getClipRange() {
    return this.clipRange;
  }

  setPlayhead(timestampMs) {
    this.playheadMs = Number.isFinite(timestampMs) ? timestampMs : null;
    this.renderPlayhead();
  }

  setFeedback(text, tone = 'neutral') {
    this.feedbackText = text || '';
    this.feedbackTone = tone;
    if (!this.feedbackEl) return;
    this.feedbackEl.textContent = this.feedbackText;
    this.feedbackEl.className = `timeline-feedback tone-${tone}`;
  }

  render() {
    this.renderSegments();
    this.renderClipSelection();
    this.renderTicks();
    this.renderPlayhead();
    this.renderSummary();
    this.renderZoomState();
  }

  renderZoomState() {
    const zoomed = this.isZoomed();
    const daySpan = Math.max(1000, this.dayEndMs - this.dayStartMs);
    const viewSpan = Math.max(1000, this.viewEndMs - this.viewStartMs);
    const minSpan = Math.min(MIN_VIEW_SPAN_MS, daySpan);

    this.trackEl?.classList.toggle('is-zoomed', zoomed);
    if (this.zoomOutBtn) {
      this.zoomOutBtn.disabled = !zoomed;
    }
    if (this.zoomInBtn) {
      this.zoomInBtn.disabled = viewSpan <= minSpan + 500;
    }
    if (this.zoomResetBtn) {
      this.zoomResetBtn.classList.toggle('hidden', !zoomed);
      this.zoomResetBtn.disabled = !zoomed;
    }
    if (this.zoomLabelEl) {
      const spanText = formatZoomSpanLabel(viewSpan, daySpan);
      this.zoomLabelEl.textContent = zoomed
        ? `${spanText} (${formatLocalTimeHM(this.viewStartMs)}–${formatLocalTimeHM(this.viewEndMs)})`
        : '24h';
    }
  }

  renderClipSelection() {
    if (!this.clipOverlayEl || !this.clipWindowEl || !this.clipStartHandleEl || !this.clipEndHandleEl) {
      return;
    }
    if (!this.clipMode || !this.clipRange) {
      this.clipOverlayEl.classList.add('hidden');
      return;
    }

    const { segStartMs, segEndMs, startMs, endMs } = this.clipRange;
    const clampedStart = clampNumber(startMs, this.viewStartMs, this.viewEndMs);
    const clampedEnd = clampNumber(endMs, this.viewStartMs, this.viewEndMs);
    if (clampedEnd <= clampedStart) {
      this.clipOverlayEl.classList.add('hidden');
      return;
    }

    const startPct = clampNumber(
      timeToRatio(clampedStart, this.viewStartMs, this.viewEndMs) * 100,
      0,
      100,
    );
    const endPct = clampNumber(
      timeToRatio(clampedEnd, this.viewStartMs, this.viewEndMs) * 100,
      0,
      100,
    );

    this.clipOverlayEl.classList.remove('hidden');
    this.clipWindowEl.style.setProperty('--clip-left', `${startPct.toFixed(4)}%`);
    this.clipWindowEl.style.setProperty('--clip-width', `${Math.max(0.25, endPct - startPct).toFixed(4)}%`);

    const startInView = startMs >= this.viewStartMs && startMs <= this.viewEndMs;
    const endInView = endMs >= this.viewStartMs && endMs <= this.viewEndMs;
    this.clipStartHandleEl.classList.toggle('hidden', !startInView);
    this.clipEndHandleEl.classList.toggle('hidden', !endInView);
    this.clipStartHandleEl.style.setProperty('--handle-left', `${startPct.toFixed(4)}%`);
    this.clipEndHandleEl.style.setProperty('--handle-left', `${endPct.toFixed(4)}%`);

    const minVal = Math.floor(segStartMs / 1000);
    const maxVal = Math.floor(segEndMs / 1000);
    this.clipStartHandleEl.setAttribute('aria-valuemin', String(minVal));
    this.clipStartHandleEl.setAttribute('aria-valuemax', String(Math.floor(endMs / 1000) - 1));
    this.clipStartHandleEl.setAttribute('aria-valuenow', String(Math.floor(startMs / 1000)));
    this.clipStartHandleEl.setAttribute('aria-valuetext', formatLocalTimeHMS(startMs));

    this.clipEndHandleEl.setAttribute('aria-valuemin', String(Math.floor(startMs / 1000) + 1));
    this.clipEndHandleEl.setAttribute('aria-valuemax', String(maxVal));
    this.clipEndHandleEl.setAttribute('aria-valuenow', String(Math.floor(endMs / 1000)));
    this.clipEndHandleEl.setAttribute('aria-valuetext', formatLocalTimeHMS(endMs));
  }

  renderSummary() {
    if (!this.summaryEl) return;
    const rects = computeSegmentBarRects(this.segments, this.dayStartMs, this.dayEndMs);
    if (rects.length === 0) {
      this.summaryEl.textContent = 'No recordings in selected day';
      return;
    }
    const totalSecs = Math.round(
      rects.reduce((acc, r) => acc + (r.clampedEndMs - r.clampedStartMs) / 1000, 0),
    );
    const h = Math.floor(totalSecs / 3600);
    const m = Math.floor((totalSecs % 3600) / 60);
    const s = totalSecs % 60;
    const durLabel = h > 0 ? `${h}h ${m}m` : m > 0 ? `${m}m ${s}s` : `${s}s`;
    this.summaryEl.textContent = `${rects.length} segment${rects.length === 1 ? '' : 's'} • ${durLabel} recorded`;
  }

  renderSegments() {
    if (!this.segmentsLayerEl) return;
    const rects = computeSegmentBarRects(this.segments, this.viewStartMs, this.viewEndMs);
    this.segmentsLayerEl.innerHTML = '';

    for (const r of rects) {
      const bar = document.createElement('div');
      bar.className = 'timeline-segment';
      bar.style.setProperty('--seg-left', `${r.leftPct.toFixed(4)}%`);
      bar.style.setProperty('--seg-width', `${r.widthPct.toFixed(4)}%`);
      bar.dataset.segmentIndex = String(r.index);
      this.segmentsLayerEl.appendChild(bar);
    }
  }

  renderTicks() {
    if (!this.ticksEl) return;
    const ticks = buildAdaptiveTicks(this.viewStartMs, this.viewEndMs, 8);
    this.ticksEl.innerHTML = '';
    for (const tick of ticks) {
      const el = document.createElement('span');
      el.className = 'timeline-tick';
      el.style.setProperty('--tick-left', `${tick.leftPct.toFixed(4)}%`);
      el.textContent = tick.label;
      this.ticksEl.appendChild(el);
    }
  }

  renderPlayhead() {
    if (!this.playheadEl) return;
    if (
      this.playheadMs === null ||
      this.playheadMs < this.viewStartMs ||
      this.playheadMs > this.viewEndMs
    ) {
      this.playheadEl.classList.add('hidden');
      return;
    }
    const pct = clampNumber(
      timeToRatio(this.playheadMs, this.viewStartMs, this.viewEndMs) * 100,
      0,
      100,
    );
    this.playheadEl.classList.remove('hidden');
    this.playheadEl.style.setProperty('--playhead-left', `${pct.toFixed(4)}%`);
  }
}
