export function parseRecordingTimestamp(raw) {
  if (raw instanceof Date) {
    return Number.isNaN(raw.getTime()) ? null : raw;
  }
  if (typeof raw !== 'string') return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;

  const normalized =
    trimmed.includes(' ') && !trimmed.includes('T')
      ? trimmed.replace(' ', 'T')
      : trimmed;
  const parsed = new Date(normalized);
  return Number.isNaN(parsed.getTime()) ? null : parsed;
}

function pad2(n) {
  return String(n).padStart(2, '0');
}

export function toLocalDateKey(dateInput) {
  const d = parseRecordingTimestamp(dateInput);
  if (!d) return '';
  return `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;
}

export function toLocalTimeString(dateInput) {
  const d = parseRecordingTimestamp(dateInput);
  if (!d) return '';
  return `${pad2(d.getHours())}:${pad2(d.getMinutes())}:${pad2(d.getSeconds())}`;
}

export function computeSummaryLookbackDays(eventTimestamp, nowMs = Date.now()) {
  const parsed = parseRecordingTimestamp(eventTimestamp);
  if (!parsed) return 7;
  const diffDays = Math.ceil(Math.max(0, nowMs - parsed.getTime()) / 86_400_000) + 1;
  return Math.max(7, Math.min(365, diffDays));
}

export function isEventWithinRecordingSummary(eventTimestamp, summary) {
  if (
    !summary ||
    !summary.total_files ||
    summary.total_files <= 0 ||
    !summary.first_begin ||
    !summary.last_end
  ) {
    return {
      available: false,
      reason: 'No SD recordings available on camera',
    };
  }

  const eventDate = parseRecordingTimestamp(eventTimestamp);
  const firstBegin = parseRecordingTimestamp(summary.first_begin);
  const lastEnd = parseRecordingTimestamp(summary.last_end);

  if (!eventDate || !firstBegin || !lastEnd) {
    return {
      available: false,
      reason: 'Unable to verify SD recording dates',
    };
  }

  const eventKey = toLocalDateKey(eventDate);
  const firstKey = toLocalDateKey(firstBegin);
  const lastKey = toLocalDateKey(lastEnd);

  if (eventKey >= firstKey && eventKey <= lastKey) {
    return { available: true, reason: '' };
  }

  return {
    available: false,
    reason: 'Event date is outside available SD recording dates',
  };
}

export function buildRecordingQueryTimestamp(dateVal, timeVal = '') {
  const datePart = typeof dateVal === 'string' ? dateVal.trim() : '';
  if (!datePart) return '';
  const timePart = typeof timeVal === 'string' ? timeVal.trim() : '';
  if (!timePart) return datePart;
  const normalizedTime = timePart.length === 5 ? `${timePart}:00` : timePart;
  return `${datePart}T${normalizedTime}`;
}

export function extractObjectBbox(obj) {
  if (!obj || typeof obj !== 'object') return null;
  let coords = null;
  if (Array.isArray(obj.bbox) && obj.bbox.length === 4) {
    coords = obj.bbox;
  } else if (obj.bbox && typeof obj.bbox === 'object') {
    coords = [obj.bbox.x1, obj.bbox.y1, obj.bbox.x2, obj.bbox.y2];
  } else {
    coords = [obj.x1, obj.y1, obj.x2, obj.y2];
  }
  if (coords.some((v) => typeof v !== 'number' || !Number.isFinite(v))) {
    return null;
  }
  const [x1, y1, x2, y2] = coords;
  if (x2 <= x1 || y2 <= y1) return null;
  return [x1, y1, x2, y2];
}

export function formatBoundingBox(obj) {
  const coords = extractObjectBbox(obj);
  if (!coords) return '—';
  return `[${coords.map((v) => Math.round(v)).join(', ')}]`;
}

/**
 * Per-camera local cache for SD recording summaries. Avoids hammering the
 * camera API when inspecting multiple events from the same camera until the
 * user clicks Refresh or reloads the page.
 */
export class RecordingSummaryCache {
  constructor() {
    this.entries = new Map();
    this.inFlight = new Map();
  }

  clear() {
    this.entries.clear();
    this.inFlight.clear();
  }

  async getOrFetch(cameraId, lookbackDays, fetcher) {
    const key = Number(cameraId);
    const days = Number(lookbackDays) || 7;
    const cached = this.entries.get(key);

    if (cached && (cached.failed || cached.lookbackDays >= days)) {
      if (cached.failed) {
        throw cached.error;
      }
      return cached.summary;
    }

    const pending = this.inFlight.get(key);
    if (pending && pending.lookbackDays >= days) {
      return pending.promise;
    }

    const promise = (async () => {
      try {
        const summary = await fetcher(key, days);
        this.entries.set(key, { lookbackDays: days, summary, failed: false, error: null });
        return summary;
      } catch (err) {
        this.entries.set(key, { lookbackDays: days, summary: null, failed: true, error: err });
        throw err;
      } finally {
        const active = this.inFlight.get(key);
        if (active && active.promise === promise) {
          this.inFlight.delete(key);
        }
      }
    })();

    this.inFlight.set(key, { lookbackDays: days, promise });
    return promise;
  }
}
