/**
 * Interactive 24-hour Day Timeline module built against generic [viewStartMs, viewEndMs]
 * viewport math so future zoom/pan can reuse all coordinate and segment helpers.
 */

export const MAX_CLIP_SECONDS = 600;
export const MIN_CLIP_SECONDS = 1;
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
        <div id="timeline-feedback" class="timeline-feedback" aria-live="polite"></div>
      </div>
      <div class="timeline-viewport" role="group" aria-label="24-hour recording timeline">
        <div class="timeline-track" tabindex="0" aria-label="Recording timeline track. Click a recorded interval to select a time.">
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

    this.trackEl.addEventListener('pointermove', (e) => {
      if (this.activeDragEdge) return;
      const info = this.resolvePointer(e);
      if (!info) return;
      this.showTooltip(info);
    });

    this.trackEl.addEventListener('pointerleave', () => {
      if (!this.activeDragEdge) {
        this.hideTooltip();
      }
    });

    this.trackEl.addEventListener('click', (e) => {
      if (e.target.closest('.timeline-clip-handle')) return;
      const info = this.resolvePointer(e);
      if (!info) return;
      this.handleTrackSelect(info);
    });

    this.bindClipHandleEvents(this.clipStartHandleEl, 'start');
    this.bindClipHandleEvents(this.clipEndHandleEl, 'end');

    this.trackEl.addEventListener('keydown', (e) => {
      if (e.target.closest('.timeline-clip-handle')) return;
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
          ? clampNumber(baseMs - stepMs, this.viewStartMs, this.viewEndMs - 1)
          : e.key === 'ArrowRight'
            ? clampNumber(baseMs + stepMs, this.viewStartMs, this.viewEndMs - 1)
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

  resolvePointer(e) {
    const rect = this.trackEl.getBoundingClientRect();
    const isRotated = Boolean(
      this.isRotated?.() || this.trackEl.closest?.('.is-rotated-portrait'),
    );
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

  setViewport(viewStartMs, viewEndMs) {
    this.viewStartMs = viewStartMs;
    this.viewEndMs = viewEndMs;
    this.render();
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
    const rects = computeSegmentBarRects(this.segments, this.viewStartMs, this.viewEndMs);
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
    const ticks = buildHourTicks(this.viewStartMs, this.viewEndMs, 3);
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
