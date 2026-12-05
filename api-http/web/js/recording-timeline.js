/**
 * Interactive 24-hour Day Timeline module built against generic [viewStartMs, viewEndMs]
 * viewport math so future zoom/pan can reuse all coordinate and segment helpers.
 */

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
      const info = this.resolvePointer(e);
      if (!info) return;
      this.showTooltip(info);
    });

    this.trackEl.addEventListener('pointerleave', () => {
      this.hideTooltip();
    });

    this.trackEl.addEventListener('click', (e) => {
      const info = this.resolvePointer(e);
      if (!info) return;
      this.handleTrackSelect(info);
    });

    this.trackEl.addEventListener('keydown', (e) => {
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
    this.setFeedback('', 'neutral');
    this.render();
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
    this.renderTicks();
    this.renderPlayhead();
    this.renderSummary();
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
