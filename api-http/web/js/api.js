/**
 * Modern API Client for ONVIF Events & YOLO Backend
 * Supports JWT authentication, Bearer tokens, and reactive error interception.
 */

import { buildTimelapseVideoUrl } from './timelapse-helpers.js';

export function parsePlaybackTimingHeaders(headers) {
  if (!headers || typeof headers.get !== 'function') {
    return { windowSeconds: undefined, prefetchLeadSeconds: undefined };
  }
  const rawWin = headers.get('X-Playback-Window-Seconds');
  const rawLead = headers.get('X-Playback-Prefetch-Lead-Seconds');
  const winNum = rawWin !== null && rawWin !== '' ? Number(rawWin) : NaN;
  const leadNum = rawLead !== null && rawLead !== '' ? Number(rawLead) : NaN;
  return {
    windowSeconds: Number.isFinite(winNum) && winNum > 0 ? winNum : undefined,
    prefetchLeadSeconds: Number.isFinite(leadNum) && leadNum > 0 ? leadNum : undefined,
  };
}

export class ApiClient {
  constructor() {
    this.tokenKey = 'oet_auth_token';
    this.userKey = 'oet_auth_user';
  }

  getToken() {
    if (typeof localStorage === 'undefined') return null;
    return localStorage.getItem(this.tokenKey);
  }

  setToken(token, user = 'admin') {
    if (token) {
      localStorage.setItem(this.tokenKey, token);
      localStorage.setItem(this.userKey, user);
    } else {
      localStorage.removeItem(this.tokenKey);
      localStorage.removeItem(this.userKey);
    }
  }

  getUser() {
    return localStorage.getItem(this.userKey) || 'Admin';
  }

  isAuthenticated() {
    return Boolean(this.getToken());
  }

  async requestResponse(path, options = {}) {
    const headers = new Headers(options.headers || {});
    const token = this.getToken();

    if (token && !headers.has('Authorization')) {
      headers.set('Authorization', `Bearer ${token}`);
    }

    if (options.body && typeof options.body === 'object' && !(options.body instanceof FormData)) {
      headers.set('Content-Type', 'application/json');
      options.body = JSON.stringify(options.body);
    }

    options.headers = headers;

    try {
      const response = await fetch(path, options);

      if (response.status === 401) {
        this.setToken(null);
        if (typeof window !== 'undefined') {
          window.dispatchEvent(new CustomEvent('auth:required'));
        }
        throw new Error('Session expired or unauthorized. Please sign in.');
      }

      if (!response.ok) {
        let errorMsg = `HTTP Error ${response.status}`;
        try {
          const errJson = await response.json();
          errorMsg = errJson.message || errJson.error || errorMsg;
        } catch (_) {
          const text = await response.text().catch(() => '');
          if (text) errorMsg = text;
        }
        throw new Error(errorMsg);
      }

      return response;
    } catch (err) {
      console.error(`[API] Error on ${options.method || 'GET'} ${path}:`, err);
      throw err;
    }
  }

  async request(path, options = {}) {
    const response = await this.requestResponse(path, options);
    const contentType = response.headers.get('content-type') || '';
    if (contentType.includes('application/json')) {
      return await response.json();
    } else if (contentType.includes('image/') || contentType.includes('video/')) {
      return await response.blob();
    }
    return response;
  }

  // --- Auth APIs ---
  async login(username, password) {
    const res = await this.request('/api/v1/auth/login', {
      method: 'POST',
      body: { username, password },
    });
    if (res && res.token) {
      this.setToken(res.token, username);
    }
    return res;
  }

  async logout() {
    try {
      await this.request('/api/v1/auth/logout', { method: 'POST' });
    } catch (_) {}
    this.setToken(null);
  }

  async checkMe() {
    return await this.request('/api/v1/auth/me');
  }

  // --- Camera APIs ---
  async getCameras() {
    return await this.request('/api/v1/cameras');
  }

  async getCamera(id) {
    return await this.request(`/api/v1/cameras/${id}`);
  }

  async addCamera(uri, username, password) {
    return await this.request('/api/v1/cameras', {
      method: 'POST',
      body: { uri, username, password },
    });
  }

  async deleteCamera(id) {
    return await this.request(`/api/v1/cameras/${id}`, {
      method: 'DELETE',
    });
  }

  async setCameraName(id, name) {
    return await this.request(`/api/v1/cameras/${id}/name`, {
      method: 'PUT',
      body: { name },
    });
  }

  async setCameraTimelapse(id, enable) {
    return await this.request(`/api/v1/cameras/${id}/timelapse`, {
      method: 'PATCH',
      body: { enable: Boolean(enable) },
    });
  }

  // --- Media & Snapshot APIs ---
  getSnapshotUrl(id, t = Date.now()) {
    const token = this.getToken();
    const query = new URLSearchParams({ t });
    if (token) query.set('token', token);
    return `/api/v1/cameras/${id}/snapshot?${query.toString()}`;
  }

  async fetchSnapshotBlob(id) {
    return await this.request(`/api/v1/cameras/${id}/snapshot?t=${Date.now()}`);
  }

  async detectObjects(id) {
    return await this.request(`/api/v1/cameras/${id}/detect`, {
      method: 'POST',
    });
  }

  // --- Recordings APIs ---
  async getRecordingsSummary(id, days = 7) {
    return await this.request(`/api/v1/cameras/${id}/recordings/summary?days=${days}`);
  }

  async getRecordingTimeline(id, from, to, options = {}) {
    const params = new URLSearchParams({ from, to });
    const response = await this.requestResponse(
      `/api/v1/cameras/${id}/recordings/timeline?${params.toString()}`,
      options,
    );
    const data = await response.json();
    const segments = Array.isArray(data) ? data : [];
    const timing = parsePlaybackTimingHeaders(response.headers);
    Object.defineProperty(segments, 'timing', {
      value: timing,
      enumerable: false,
      configurable: true,
    });
    return segments;
  }

  async getRecordingsList(id, date, clipSeconds = 30) {
    const params = new URLSearchParams();
    if (date) params.set('date', date);
    if (clipSeconds) params.set('clip_seconds', clipSeconds);
    return await this.request(`/api/v1/cameras/${id}/recordings?${params.toString()}`);
  }

  getRecordingDownloadUrl(id, date, clipSeconds = 30) {
    const token = this.getToken();
    const params = new URLSearchParams({ date, clip_seconds: clipSeconds });
    if (token) params.set('token', token);
    return `/api/v1/cameras/${id}/recordings/download?${params.toString()}`;
  }

  getRecordingPlaybackUrl(id, { segmentBegin, segmentEnd, start, end, segmentName } = {}) {
    const token = this.getToken();
    const params = new URLSearchParams({
      segment_begin: segmentBegin,
      segment_end: segmentEnd,
      start,
      end,
    });
    if (segmentName) params.set('segment_name', segmentName);
    if (token) params.set('token', token);
    return `/api/v1/cameras/${id}/recordings/playback?${params.toString()}`;
  }

  async prefetchRecordingPlayback(
    id,
    { segmentBegin, segmentEnd, start, end, segmentName } = {},
    options = {},
  ) {
    return await this.request(`/api/v1/cameras/${id}/recordings/playback/prefetch`, {
      method: 'POST',
      body: {
        segment_begin: segmentBegin,
        segment_end: segmentEnd,
        start,
        end,
        ...(segmentName ? { segment_name: segmentName } : {}),
      },
      ...options,
    });
  }

  getRecordingClipUrl(id, start, end, includeToken = true) {
    const params = new URLSearchParams({ start, end });
    if (includeToken) {
      const token = this.getToken();
      if (token) params.set('token', token);
    }
    return `/api/v1/cameras/${id}/recordings/clip?${params.toString()}`;
  }

  async downloadRecordingClip(id, start, end, options = {}) {
    const path = this.getRecordingClipUrl(id, start, end, false);
    const response = await this.requestResponse(path, options);
    const disposition = response.headers.get('content-disposition') || '';
    const filenameMatch = disposition.match(/filename="?([^";]+)"?/i);
    const filename = filenameMatch?.[1] || `camera_${id}_clip.mp4`;
    const blob = await response.blob();
    return { blob, filename };
  }

  // --- Events APIs ---
  async getEvents(page = 1, limit = 24, filters = {}) {
    const params = new URLSearchParams({
      page: String(page),
      limit: String(limit),
    });
    if (filters.from) params.set('from', filters.from);
    if (filters.to) params.set('to', filters.to);
    if (filters.camera_id !== undefined && filters.camera_id !== null && filters.camera_id !== '') {
      params.set('camera_id', String(filters.camera_id));
    }
    if (filters.event_type) params.set('event_type', filters.event_type);
    if (filters.object_class) params.set('object_class', filters.object_class);
    return await this.request(`/api/v1/events?${params.toString()}`);
  }

  async getEventStats() {
    return await this.request('/api/v1/events/stats');
  }

  async purgeEvents(all = false) {
    return await this.request('/api/v1/events/purge', {
      method: 'POST',
      body: { all },
    });
  }

  getEventSnapshotUrl(id) {
    const token = this.getToken();
    if (!token) {
      return `/api/v1/events/${id}/snapshot`;
    }
    const params = new URLSearchParams({ token });
    return `/api/v1/events/${id}/snapshot?${params.toString()}`;
  }

  async deleteEvent(id) {
    return await this.request(`/api/v1/events/${id}`, {
      method: 'DELETE',
    });
  }

  // --- Configuration APIs ---
  async getConfig() {
    return await this.request('/api/v1/config');
  }

  async resetConfig() {
    return await this.request('/api/v1/config/reset', {
      method: 'POST',
    });
  }

  async getDetectorTypes() {
    return await this.request('/api/v1/config/detector-types');
  }

  async updateDetectorConfig(config) {
    return await this.request('/api/v1/config/detector', {
      method: 'PATCH',
      body: config,
    });
  }

  async updateManualDetectionConfig(config) {
    return await this.request('/api/v1/config/manual-detection', {
      method: 'PATCH',
      body: config,
    });
  }

  async updatePollingConfig(config) {
    return await this.request('/api/v1/config/polling', {
      method: 'PATCH',
      body: config,
    });
  }

  async updateEventsRetentionConfig(config) {
    return await this.request('/api/v1/config/events', {
      method: 'PATCH',
      body: config,
    });
  }

  async updateTimelapseConfig(config) {
    return await this.request('/api/v1/config/timelapse', {
      method: 'PATCH',
      body: config,
    });
  }

  // --- Daily Timelapse APIs ---
  async getTimelapses() {
    return await this.request('/api/v1/timelapses');
  }

  async getTodayTimelapseStatus() {
    return await this.request('/api/v1/timelapses/today');
  }

  async generateTimelapse(date = null) {
    const body = date ? { date } : {};
    return await this.request('/api/v1/timelapses/generate', {
      method: 'POST',
      body,
    });
  }

  async deleteTimelapse(date) {
    return await this.request(`/api/v1/timelapses/${encodeURIComponent(date)}`, {
      method: 'DELETE',
    });
  }

  getTimelapseVideoUrl(date, options = {}) {
    return buildTimelapseVideoUrl(date, {
      ...options,
      token: this.getToken(),
      download: Boolean(options.download),
    });
  }

  getTimelapseDownloadUrl(date) {
    return buildTimelapseVideoUrl(date, {
      token: this.getToken(),
      download: true,
    });
  }
}

export const api = new ApiClient();
