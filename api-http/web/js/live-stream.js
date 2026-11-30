/**
 * Multiplexed binary WebSocket client for live RTSP JPEG streaming.
 *
 * Wire protocol:
 * - Client -> Server (JSON):
 *   - {"type":"play","camera_id":1,"quality":"grid"|"hd","yolo":false}
 *   - {"type":"stop","camera_id":1,"quality":"grid"|"hd"}
 *   - {"type":"stop_all"}
 *   - {"type":"set_yolo","camera_id":1,"quality":"grid"|"hd","enabled":true}
 * - Server -> Client (Binary):
 *   - Bytes 0..8: camera_id (u64 big-endian)
 *   - Byte  8:    quality (u8: 0 = "grid", 1 = "hd")
 *   - Bytes 9..:  raw JPEG payload
 * - Server -> Client (JSON):
 *   - {"type":"status","camera_id":1,"quality":"grid"|"hd","state":"connecting"|"streaming"|"stopped"|"error","message":"..."}
 *   - {"type":"detections","camera_id":1,"objects":[...]}
 */

export const STREAM_QUALITY = Object.freeze({
  GRID: 'grid',
  HD: 'hd',
});

export function streamKey(cameraId, quality = STREAM_QUALITY.GRID) {
  return `${cameraId}:${quality}`;
}

/**
 * Decode a 9-byte big-endian binary video frame into { cameraId, quality, blob }.
 * @param {ArrayBuffer} buffer
 * @returns {{ cameraId: number, quality: 'grid' | 'hd', blob: Blob } | null}
 */
export function decodeBinaryFrame(buffer) {
  if (!(buffer instanceof ArrayBuffer) || buffer.byteLength < 9) {
    return null;
  }

  const view = new DataView(buffer);
  const cameraId = Number(view.getBigUint64(0, false));
  const qualityByte = view.getUint8(8);
  const quality = qualityByte === 1 ? STREAM_QUALITY.HD : STREAM_QUALITY.GRID;
  const blob = new Blob([buffer.slice(9)], { type: 'image/jpeg' });

  return { cameraId, quality, blob };
}

const imageBlobState = new WeakMap();

/**
 * Render a JPEG Blob onto an <img> element and revoke the previous Object URL
 * once the new frame has loaded, keeping browser memory flat without flicker.
 * @param {HTMLImageElement} imgEl
 * @param {Blob} blob
 */
export function renderBlobToImage(imgEl, blob) {
  if (!imgEl || !blob) return;

  let state = imageBlobState.get(imgEl);
  if (!state) {
    state = { activeUrl: null, pendingUrl: null };
    imageBlobState.set(imgEl, state);
  }

  if (state.pendingUrl) {
    URL.revokeObjectURL(state.pendingUrl);
    state.pendingUrl = null;
  }

  const nextUrl = URL.createObjectURL(blob);
  state.pendingUrl = nextUrl;

  const onLoad = () => {
    imgEl.removeEventListener('load', onLoad);
    imgEl.removeEventListener('error', onError);
    if (state.activeUrl && state.activeUrl !== nextUrl) {
      URL.revokeObjectURL(state.activeUrl);
    }
    state.activeUrl = nextUrl;
    if (state.pendingUrl === nextUrl) {
      state.pendingUrl = null;
    }
  };

  const onError = () => {
    imgEl.removeEventListener('load', onLoad);
    imgEl.removeEventListener('error', onError);
    if (state.pendingUrl === nextUrl) {
      state.pendingUrl = null;
    }
    URL.revokeObjectURL(nextUrl);
  };

  imgEl.addEventListener('load', onLoad);
  imgEl.addEventListener('error', onError);
  imgEl.src = nextUrl;
}

/**
 * Revoke any active or pending Object URLs associated with an <img> element.
 * @param {HTMLImageElement} imgEl
 */
export function revokeImageBlobUrl(imgEl) {
  if (!imgEl) return;
  const state = imageBlobState.get(imgEl);
  if (!state) return;

  if (state.activeUrl) {
    URL.revokeObjectURL(state.activeUrl);
    state.activeUrl = null;
  }
  if (state.pendingUrl) {
    URL.revokeObjectURL(state.pendingUrl);
    state.pendingUrl = null;
  }
}

export class LiveStreamClient extends EventTarget {
  /**
   * @param {Object} [options]
   * @param {() => string | null} [options.getToken]
   * @param {() => string} [options.buildUrl]
   * @param {number} [options.baseBackoffMs=500]
   * @param {number} [options.maxBackoffMs=10000]
   */
  constructor(options = {}) {
    super();
    this.getToken = options.getToken || (() => localStorage.getItem('oet_auth_token'));
    this.buildUrl = options.buildUrl || (() => this.#defaultWsUrl());
    this.baseBackoffMs = options.baseBackoffMs ?? 500;
    this.maxBackoffMs = options.maxBackoffMs ?? 10000;

    /** @type {Map<string, { cameraId: number, quality: string, yolo: boolean }>} */
    this.activeStreams = new Map();

    /** @type {WebSocket | null} */
    this.ws = null;
    this.#reconnectAttempt = 0;
    this.#reconnectTimer = null;
    this.#intentionalClose = false;
  }

  #reconnectAttempt;
  #reconnectTimer;
  #intentionalClose;

  #defaultWsUrl() {
    const proto = window.location.protocol === 'https:' ? 'wss:' : 'ws:';
    const url = new URL('/api/v1/stream/ws', `${proto}//${window.location.host}`);
    const token = this.getToken?.();
    if (token) {
      url.searchParams.set('token', token);
    }
    return url.toString();
  }

  /**
   * Start or reuse a live stream subscription for (cameraId, quality).
   * Connects the WebSocket lazily on the first play request.
   */
  play(cameraId, quality = STREAM_QUALITY.GRID, { yolo = false } = {}) {
    const key = streamKey(cameraId, quality);
    this.activeStreams.set(key, {
      cameraId: Number(cameraId),
      quality,
      yolo: Boolean(yolo),
    });

    this.#ensureConnected();

    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.#sendJson({
        type: 'play',
        camera_id: Number(cameraId),
        quality,
        yolo: Boolean(yolo),
      });
    }
  }

  /**
   * Stop a single stream subscription and close the WebSocket if none remain.
   */
  stop(cameraId, quality = STREAM_QUALITY.GRID) {
    const key = streamKey(cameraId, quality);
    const existed = this.activeStreams.delete(key);

    if (existed && this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.#sendJson({
        type: 'stop',
        camera_id: Number(cameraId),
        quality,
      });
    }

    if (this.activeStreams.size === 0) {
      this.close();
    }
  }

  /**
   * Stop all active stream subscriptions and close the WebSocket cleanly.
   */
  stopAll() {
    if (this.activeStreams.size === 0 && !this.ws) {
      return;
    }

    this.activeStreams.clear();
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.#sendJson({ type: 'stop_all' });
    }
    this.close();
  }

  /**
   * Toggle Live YOLO detections for an active stream.
   */
  setYolo(cameraId, quality = STREAM_QUALITY.HD, enabled = false) {
    const key = streamKey(cameraId, quality);
    const entry = this.activeStreams.get(key);
    if (entry) {
      entry.yolo = Boolean(enabled);
    }

    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.#sendJson({
        type: 'set_yolo',
        camera_id: Number(cameraId),
        quality,
        enabled: Boolean(enabled),
      });
    }
  }

  isActive(cameraId, quality = STREAM_QUALITY.GRID) {
    return this.activeStreams.has(streamKey(cameraId, quality));
  }

  getActiveStreams() {
    return Array.from(this.activeStreams.values(), (s) => ({ ...s }));
  }

  hasActiveStreams() {
    return this.activeStreams.size > 0;
  }

  /**
   * Close the WebSocket connection and cancel any pending reconnect timer.
   */
  close() {
    this.#clearReconnectTimer();
    this.#reconnectAttempt = 0;

    if (this.ws) {
      this.#intentionalClose = true;
      const socket = this.ws;
      this.ws = null;
      if (socket.readyState === WebSocket.OPEN || socket.readyState === WebSocket.CONNECTING) {
        socket.close(1000, 'Client closed');
      }
    }
  }

  #ensureConnected() {
    if (this.ws && (this.ws.readyState === WebSocket.OPEN || this.ws.readyState === WebSocket.CONNECTING)) {
      return;
    }

    this.#clearReconnectTimer();
    this.#intentionalClose = false;

    const url = this.buildUrl();
    const socket = new WebSocket(url);
    socket.binaryType = 'arraybuffer';
    this.ws = socket;

    socket.addEventListener('open', () => {
      if (this.ws !== socket) return;
      this.#reconnectAttempt = 0;
      this.dispatchEvent(new CustomEvent('ws:open'));

      for (const stream of this.activeStreams.values()) {
        this.#sendJson({
          type: 'play',
          camera_id: stream.cameraId,
          quality: stream.quality,
          yolo: stream.yolo,
        });
      }
    });

    socket.addEventListener('message', async (event) => {
      if (this.ws !== socket) return;

      if (event.data instanceof ArrayBuffer) {
        this.#handleBinary(event.data);
      } else if (event.data instanceof Blob) {
        const buffer = await event.data.arrayBuffer();
        this.#handleBinary(buffer);
      } else if (typeof event.data === 'string') {
        this.#handleText(event.data);
      }
    });

    socket.addEventListener('close', (event) => {
      if (this.ws === socket) {
        this.ws = null;
      }

      const wasIntentional = this.#intentionalClose;
      this.#intentionalClose = false;

      this.dispatchEvent(new CustomEvent('ws:close', {
        detail: { code: event.code, reason: event.reason, intentional: wasIntentional },
      }));

      if (!wasIntentional && this.activeStreams.size > 0) {
        this.#scheduleReconnect();
      }
    });

    socket.addEventListener('error', () => {
      if (this.ws !== socket) return;
      this.dispatchEvent(new CustomEvent('ws:error'));
    });
  }

  #scheduleReconnect() {
    this.#clearReconnectTimer();
    const delay = Math.min(
      this.maxBackoffMs,
      this.baseBackoffMs * Math.pow(2, this.#reconnectAttempt)
    );
    this.#reconnectAttempt += 1;

    for (const stream of this.activeStreams.values()) {
      this.dispatchEvent(new CustomEvent('stream:status', {
        detail: {
          type: 'status',
          camera_id: stream.cameraId,
          quality: stream.quality,
          state: 'connecting',
          message: `Connection lost. Reconnecting in ${Math.round(delay / 100) / 10}s...`,
        },
      }));
    }

    this.#reconnectTimer = setTimeout(() => {
      this.#reconnectTimer = null;
      if (this.activeStreams.size > 0) {
        this.#ensureConnected();
      }
    }, delay);
  }

  #clearReconnectTimer() {
    if (this.#reconnectTimer !== null) {
      clearTimeout(this.#reconnectTimer);
      this.#reconnectTimer = null;
    }
  }

  #sendJson(payload) {
    if (this.ws && this.ws.readyState === WebSocket.OPEN) {
      this.ws.send(JSON.stringify(payload));
    }
  }

  #handleBinary(buffer) {
    const decoded = decodeBinaryFrame(buffer);
    if (!decoded) return;
    this.dispatchEvent(new CustomEvent('stream:frame', { detail: decoded }));
  }

  #handleText(text) {
    let msg;
    try {
      msg = JSON.parse(text);
    } catch {
      return;
    }
    if (!msg || typeof msg !== 'object') return;

    if (msg.type === 'status') {
      this.dispatchEvent(new CustomEvent('stream:status', { detail: msg }));
    } else if (msg.type === 'detections') {
      this.dispatchEvent(new CustomEvent('stream:detections', { detail: msg }));
    }
  }
}

export const VISIBILITY_GRACE_MS = 10000;

function isCardLiveOrPending(state) {
  return state === 'connecting' || state === 'live' || state === 'error';
}

/**
 * Compute synchronized toolbar Live All / Stop All state from loaded cameras and card states.
 * @param {number[]} cameraIds
 * @param {(cameraId: number) => { state: string }} getCardState
 * @returns {{ hasCameras: boolean, allActive: boolean, anyActive: boolean, inactiveIds: number[] }}
 */
export function computeLiveAllState(cameraIds, getCardState) {
  const ids = Array.isArray(cameraIds) ? cameraIds : [];
  const hasCameras = ids.length > 0;

  if (!hasCameras) {
    return {
      hasCameras: false,
      allActive: false,
      anyActive: false,
      inactiveIds: [],
    };
  }

  let allActive = true;
  let anyActive = false;
  const inactiveIds = [];

  for (const id of ids) {
    const state = getCardState(id)?.state || 'snapshot';
    if (!isCardLiveOrPending(state)) {
      allActive = false;
    }
    if (state === 'connecting' || state === 'live') {
      anyActive = true;
    }
    if (state === 'snapshot' || state === 'error') {
      inactiveIds.push(id);
    }
  }

  return {
    hasCameras,
    allActive,
    anyActive,
    inactiveIds,
  };
}

/**
 * Coordinates automatic stream pausing on SPA tab switch, document visibility
 * grace period (10s), and browser beforeunload.
 */
export class AutoPauseController {
  /**
   * @param {Object} options
   * @param {number} [options.graceMs=10000]
   * @param {() => string} options.getCurrentTab
   * @param {() => number[]} options.getActiveGridCameraIds
   * @param {() => boolean} [options.hasActiveSession]
   * @param {() => void} options.pauseAll
   * @param {(cameraIds: number[]) => void} options.resumeCameras
   * @param {(fn: () => void, ms: number) => any} [options.setTimer]
   * @param {(id: any) => void} [options.clearTimer]
   */
  constructor(options) {
    this.graceMs = options.graceMs ?? VISIBILITY_GRACE_MS;
    this.getCurrentTab = options.getCurrentTab;
    this.getActiveGridCameraIds = options.getActiveGridCameraIds;
    this.hasActiveSession = options.hasActiveSession || (() => false);
    this.pauseAll = options.pauseAll;
    this.resumeCameras = options.resumeCameras;
    this.setTimer = options.setTimer || ((fn, ms) => globalThis.setTimeout(fn, ms));
    this.clearTimer = options.clearTimer || ((id) => globalThis.clearTimeout(id));

    this.visibilityTimer = null;
    this.pausedCameraIds = [];
    this.isPausedByVisibility = false;
  }

  handleVisibilityChange(visibilityState) {
    if (visibilityState === 'hidden') {
      if (this.getCurrentTab() !== 'cameras') {
        return;
      }
      if (this.visibilityTimer !== null || this.isPausedByVisibility) {
        return;
      }
      const activeIds = this.getActiveGridCameraIds();
      if ((!activeIds || activeIds.length === 0) && !this.hasActiveSession()) {
        return;
      }
      this.visibilityTimer = this.setTimer(() => {
        this.visibilityTimer = null;
        if (this.getCurrentTab() !== 'cameras') {
          return;
        }
        const idsToPreserve = this.getActiveGridCameraIds() || [];
        if (idsToPreserve.length > 0) {
          this.pausedCameraIds = [...idsToPreserve];
          this.isPausedByVisibility = true;
          this.pauseAll();
        } else if (this.hasActiveSession()) {
          this.pausedCameraIds = [];
          this.isPausedByVisibility = false;
          this.pauseAll();
        }
      }, this.graceMs);
      return;
    }

    if (visibilityState === 'visible') {
      this.#cancelVisibilityTimer();
      if (this.isPausedByVisibility) {
        const toResume = [...this.pausedCameraIds];
        this.pausedCameraIds = [];
        this.isPausedByVisibility = false;
        if (this.getCurrentTab() === 'cameras' && toResume.length > 0) {
          this.resumeCameras(toResume);
        }
      }
    }
  }

  handleTabLeave() {
    this.#cancelVisibilityTimer();
    this.pausedCameraIds = [];
    this.isPausedByVisibility = false;
    this.pauseAll();
  }

  handleBeforeUnload() {
    this.#cancelVisibilityTimer();
    this.pausedCameraIds = [];
    this.isPausedByVisibility = false;
    this.pauseAll();
  }

  #cancelVisibilityTimer() {
    if (this.visibilityTimer !== null) {
      this.clearTimer(this.visibilityTimer);
      this.visibilityTimer = null;
    }
  }
}

/**
 * Coordinates Grid <-> Modal live stream continuity, explicit stop intent,
 * and WebSocket handoff ordering (start target stream before stopping source).
 */
export class ModalContinuityCoordinator {
  /**
   * @param {Object} options
   * @param {(cameraId: number) => string} options.getCardState
   * @param {() => Array<{ cameraId: number, yolo?: boolean }>} options.getActiveGridStreams
   * @param {(cameraId: number) => void} options.startModalHd
   * @param {(cameraId: number) => void} options.stopModalHd
   * @param {(cameraId: number) => void} options.pauseGridStream
   * @param {(cameraId: number, opts?: { yolo?: boolean }) => void} options.startGridStream
   * @param {() => boolean} [options.canResumeGrid]
   */
  constructor(options) {
    this.getCardState = options.getCardState;
    this.getActiveGridStreams = options.getActiveGridStreams;
    this.startModalHd = options.startModalHd;
    this.stopModalHd = options.stopModalHd;
    this.pauseGridStream = options.pauseGridStream;
    this.startGridStream = options.startGridStream;
    this.canResumeGrid = options.canResumeGrid || (() => true);

    this.activeCameraId = null;
    this.pausedGridStreams = [];
    this.modalGridPaused = false;
    this.explicitlyStoppedLive = false;
    this.launchOrigin = 'modal';
  }

  openModal({ cameraId, intent = 'preview-click', origin = 'modal' }) {
    const id = Number(cameraId);
    this.activeCameraId = id;
    this.explicitlyStoppedLive = false;
    this.launchOrigin = origin;

    const cardState = this.getCardState(id);
    if (intent === 'preview-click' && (cardState === 'live' || cardState === 'connecting')) {
      this.startModalLive();
      return { mode: 'hd', bridgeFromCard: true };
    }

    if (intent === 'detect') {
      return { mode: 'detect', bridgeFromCard: false };
    }

    return { mode: 'snapshot', bridgeFromCard: false };
  }

  startModalLive() {
    if (this.activeCameraId === null) return;
    const id = this.activeCameraId;
    this.explicitlyStoppedLive = false;

    // Start HD before pausing background Grid streams so the WebSocket stays open.
    this.startModalHd(id);
    this.#pauseGridStreams();
  }

  stopModalLive({ explicit = false } = {}) {
    if (explicit) {
      this.explicitlyStoppedLive = true;
    }
    if (this.activeCameraId !== null) {
      this.stopModalHd(this.activeCameraId);
    }
  }

  closeModal({ modalState = 'snapshot' } = {}) {
    const id = this.activeCameraId;
    const restoreList = [];
    const seen = new Set();

    for (const s of this.pausedGridStreams) {
      const camId = Number(s.cameraId);
      if (camId === id && this.explicitlyStoppedLive) {
        continue;
      }
      if (!seen.has(camId)) {
        seen.add(camId);
        restoreList.push({ cameraId: camId, yolo: Boolean(s.yolo) });
      }
    }

    const modalWasLive = modalState === 'live' || modalState === 'connecting';
    if (id !== null && modalWasLive && !this.explicitlyStoppedLive && !seen.has(id)) {
      seen.add(id);
      restoreList.push({ cameraId: id, yolo: false });
    }

    this.reset();

    // Start restored Grid streams before stopping HD so the WebSocket stays open.
    if (this.canResumeGrid()) {
      for (const s of restoreList) {
        this.startGridStream(s.cameraId, { yolo: s.yolo });
      }
    }

    if (id !== null) {
      this.stopModalHd(id);
    }

    return restoreList;
  }

  reset() {
    this.pausedGridStreams = [];
    this.modalGridPaused = false;
    this.activeCameraId = null;
    this.explicitlyStoppedLive = false;
    this.launchOrigin = 'modal';
  }

  #pauseGridStreams() {
    if (this.modalGridPaused) return;
    const activeGrid = this.getActiveGridStreams() || [];
    this.pausedGridStreams = activeGrid.map((s) => ({
      cameraId: Number(s.cameraId),
      yolo: Boolean(s.yolo),
    }));
    this.modalGridPaused = true;

    for (const s of this.pausedGridStreams) {
      this.pauseGridStream(s.cameraId);
    }
  }
}

export const HUD_AUTO_HIDE_MS = 3000;

/**
 * Coordinates hybrid native Fullscreen API + screen.orientation.lock('landscape')
 * with a CSS 90-degree-rotated landscape fallback for browsers without Fullscreen
 * API support (such as iOS Safari), plus auto-hiding floating HUD controls.
 */
export class FullscreenViewerController {
  constructor(options = {}) {
    this.isFullscreenSupported =
      options.isFullscreenSupported ||
      (() => typeof document !== 'undefined' && Boolean(document.fullscreenEnabled));
    this.requestFullscreen =
      options.requestFullscreen ||
      ((el) => (el?.requestFullscreen ? el.requestFullscreen() : Promise.reject(new Error('Unsupported'))));
    this.exitFullscreen =
      options.exitFullscreen ||
      (() => (typeof document !== 'undefined' && document.exitFullscreen ? document.exitFullscreen() : Promise.resolve()));
    this.getFullscreenElement =
      options.getFullscreenElement ||
      (() => (typeof document !== 'undefined' ? document.fullscreenElement || null : null));
    this.shouldLockOrientation =
      options.shouldLockOrientation ||
      (() => {
        if (typeof window === 'undefined') return false;
        const coarse = window.matchMedia?.('(pointer: coarse)')?.matches;
        return Boolean(coarse || Math.min(window.innerWidth, window.innerHeight) <= 900);
      });
    this.lockOrientation =
      options.lockOrientation ||
      ((mode) => globalThis.screen?.orientation?.lock?.(mode) || Promise.resolve());
    this.unlockOrientation =
      options.unlockOrientation ||
      (() => {
        try {
          globalThis.screen?.orientation?.unlock?.();
        } catch {
          // Ignore unsupported unlock errors.
        }
      });
    this.isPortraitViewport =
      options.isPortraitViewport ||
      (() => (typeof window !== 'undefined' ? window.innerHeight > window.innerWidth : false));
    this.setScrollLock = options.setScrollLock || (() => {});
    this.onStateChange = options.onStateChange || (() => {});
    this.onExternalExit = options.onExternalExit || (() => {});
    this.hudHideDelayMs = options.hudHideDelayMs ?? HUD_AUTO_HIDE_MS;
    this.setTimer = options.setTimer || ((fn, ms) => globalThis.setTimeout(fn, ms));
    this.clearTimer = options.clearTimer || ((id) => globalThis.clearTimeout(id));

    this.active = false;
    this.mode = 'none';
    this.rotated = false;
    this.hudVisible = true;
    this.origin = 'modal';
    this.liveState = 'snapshot';
    this.#hudTimer = null;
  }

  #hudTimer;

  getState() {
    return {
      active: this.active,
      mode: this.mode,
      rotated: this.rotated,
      hudVisible: this.hudVisible,
      origin: this.origin,
    };
  }

  async enter({ element, origin = 'modal', liveState = 'snapshot' } = {}) {
    this.origin = origin;
    this.liveState = liveState;

    let enteredNative = false;
    if (element && this.isFullscreenSupported()) {
      try {
        await this.requestFullscreen(element);
        enteredNative = true;
      } catch {
        enteredNative = false;
      }
    }

    this.active = true;
    this.hudVisible = true;

    if (enteredNative) {
      this.mode = 'native';
      this.rotated = false;
      if (this.shouldLockOrientation()) {
        try {
          await this.lockOrientation('landscape');
        } catch {
          // Ignore rejected orientation lock (e.g. desktop or unsupported device).
        }
      }
    } else {
      this.mode = 'css';
      this.setScrollLock(true);
      this.rotated = Boolean(this.isPortraitViewport());
    }

    this.#syncHudTimer();
    const snapshot = this.getState();
    this.onStateChange(snapshot);
    return snapshot;
  }

  async exit({ fromFullscreenChange = false } = {}) {
    if (!this.active) {
      return { exited: false, origin: this.origin };
    }

    this.#cancelHudTimer();
    const prevMode = this.mode;
    const prevOrigin = this.origin;

    this.active = false;
    this.mode = 'none';
    this.rotated = false;
    this.hudVisible = true;

    if (prevMode === 'native') {
      try {
        this.unlockOrientation();
      } catch {
        // Ignore unsupported unlock errors.
      }
      if (!fromFullscreenChange && this.getFullscreenElement()) {
        try {
          await this.exitFullscreen();
        } catch {
          // Ignore exit errors.
        }
      }
    } else if (prevMode === 'css') {
      this.setScrollLock(false);
    }

    this.onStateChange(this.getState());
    return { exited: true, origin: prevOrigin };
  }

  handleFullscreenChange() {
    if (this.active && this.mode === 'native' && !this.getFullscreenElement()) {
      const origin = this.origin;
      this.exit({ fromFullscreenChange: true });
      this.onExternalExit({ origin });
    }
  }

  handleViewportResize() {
    if (this.active && this.mode === 'css') {
      const nextRotated = Boolean(this.isPortraitViewport());
      if (nextRotated !== this.rotated) {
        this.rotated = nextRotated;
        this.onStateChange(this.getState());
      }
    }
  }

  setLiveState(liveState) {
    this.liveState = liveState;
    if (!this.active) return;

    if (liveState === 'live') {
      this.#syncHudTimer();
    } else {
      this.#cancelHudTimer();
      if (!this.hudVisible) {
        this.hudVisible = true;
        this.onStateChange(this.getState());
      }
    }
  }

  notifyHudInteraction() {
    if (!this.active) return;
    let changed = false;
    if (!this.hudVisible) {
      this.hudVisible = true;
      changed = true;
    }
    this.#syncHudTimer();
    if (changed) {
      this.onStateChange(this.getState());
    }
  }

  #syncHudTimer() {
    this.#cancelHudTimer();
    if (this.active && this.liveState === 'live' && this.hudVisible) {
      this.#hudTimer = this.setTimer(() => {
        this.#hudTimer = null;
        if (this.active && this.liveState === 'live' && this.hudVisible) {
          this.hudVisible = false;
          this.onStateChange(this.getState());
        }
      }, this.hudHideDelayMs);
    }
  }

  #cancelHudTimer() {
    if (this.#hudTimer !== null) {
      this.clearTimer(this.#hudTimer);
      this.#hudTimer = null;
    }
  }
}
