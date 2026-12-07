const nextCaptureFormatter = new Intl.DateTimeFormat(undefined, {
  hour: '2-digit',
  minute: '2-digit',
});

export function formatTimelapseDuration(seconds) {
  const num = Number(seconds);
  if (!Number.isFinite(num) || num <= 0) {
    return '0s';
  }
  if (num < 60) {
    const rounded = Math.round(num * 10) / 10;
    return Number.isInteger(rounded) ? `${rounded}s` : `${rounded.toFixed(1)}s`;
  }
  const totalSecs = Math.round(num);
  const mins = Math.floor(totalSecs / 60);
  const remSecs = totalSecs % 60;
  return remSecs === 0 ? `${mins}m` : `${mins}m ${remSecs}s`;
}

export function formatTimelapseFileSize(bytes) {
  const num = Number(bytes);
  if (!Number.isFinite(num) || num <= 0) {
    return '0 B';
  }
  if (num < 1024) {
    return `${Math.round(num)} B`;
  }
  if (num < 1024 * 1024) {
    return `${(num / 1024).toFixed(1)} KB`;
  }
  if (num < 1024 * 1024 * 1024) {
    return `${(num / (1024 * 1024)).toFixed(1)} MB`;
  }
  return `${(num / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

export function formatTimelapseNextCapture(isoString, enabled) {
  if (!enabled) {
    return 'Paused (disabled)';
  }
  if (!isoString) {
    return 'Pending schedule';
  }
  const dt = new Date(isoString);
  if (Number.isNaN(dt.getTime())) {
    return 'Pending schedule';
  }
  return nextCaptureFormatter.format(dt);
}

export function buildTimelapseDownloadFilename(date) {
  const safeDate = String(date || '').trim() || 'daily';
  return `timelapse-${safeDate}.mp4`;
}

export function buildTimelapseVideoUrl(date, { token, download = false, cacheBust } = {}) {
  const safeDate = encodeURIComponent(String(date || '').trim());
  const params = new URLSearchParams();
  if (download) {
    params.set('download', 'true');
  }
  if (cacheBust !== undefined && cacheBust !== null && cacheBust !== '') {
    params.set('v', String(cacheBust));
  }
  if (token) {
    params.set('token', String(token));
  }
  const qs = params.toString();
  return qs
    ? `/api/v1/timelapses/${safeDate}/video?${qs}`
    : `/api/v1/timelapses/${safeDate}/video`;
}

export function sortTimelapsesNewestFirst(items) {
  if (!Array.isArray(items)) return [];
  return [...items].sort((a, b) => String(b?.date || '').localeCompare(String(a?.date || '')));
}
