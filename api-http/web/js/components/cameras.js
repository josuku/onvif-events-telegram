import { api } from '../api.js';
import {
  AutoPauseController,
  FullscreenViewerController,
  LiveStreamClient,
  ModalContinuityCoordinator,
  STREAM_QUALITY,
  computeLiveAllState,
  renderBlobToImage,
  revokeImageBlobUrl,
} from '../live-stream.js';
import { bindHorizontalSwipe, getAdjacentNavigation } from '../modal-nav.js';

export class CamerasComponent {
  constructor(app) {
    this.app = app;
    this.cameras = [];
    this.activeCameraId = null;
    this.activeBlobUrl = null;
    this.cardStates = new Map();
    this.lastGridBlobs = new Map();
    this.modalLiveState = { state: 'snapshot', message: '' };
    this.modalQuality = STREAM_QUALITY.GRID;
    this.modalLiveYoloEnabled = false;
    this.externalPauseActive = false;

    this.liveStream = new LiveStreamClient({
      getToken: () => api.getToken(),
    });

    this.autoPause = new AutoPauseController({
      getCurrentTab: () => this.app.currentTab,
      getActiveGridCameraIds: () => this.getActiveGridCameraIds(),
      hasActiveSession: () => this.liveStream.hasActiveStreams() || this.fullscreen.active,
      pauseAll: () => this.stopAllLive(),
      resumeCameras: (cameraIds) => this.resumeGridLive(cameraIds),
    });

    this.continuity = new ModalContinuityCoordinator({
      getCardState: (cameraId) => this.getCardState(cameraId).state,
      getActiveGridStreams: () =>
        this.liveStream
          .getActiveStreams()
          .filter((s) => s.quality === STREAM_QUALITY.GRID),
      startModalStream: (cameraId, quality = STREAM_QUALITY.GRID, opts = {}) => {
        this.liveStream.play(Number(cameraId), quality, opts);
      },
      stopModalStream: (cameraId, quality = STREAM_QUALITY.GRID) => {
        this.liveStream.stop(Number(cameraId), quality);
      },
      switchStreamQuality: (cameraId, fromQuality, toQuality, opts = {}) => {
        this.liveStream.switchQuality(Number(cameraId), fromQuality, toQuality, opts);
        if (toQuality === STREAM_QUALITY.GRID) {
          this.setCardLiveState(cameraId, 'connecting', 'Connecting...');
        }
      },
      pauseGridStream: (cameraId) => {
        this.pauseCardLive(cameraId);
      },
      startGridStream: (cameraId, opts) => {
        const loadedIds = new Set(this.cameras.map((c) => Number(c.id)));
        if (loadedIds.has(Number(cameraId))) {
          this.startCardLive(cameraId, opts);
        }
      },
      setStreamYolo: (cameraId, quality, enabled) => {
        this.liveStream.setYolo(Number(cameraId), quality, enabled);
      },
      canResumeGrid: () => {
        const isHidden = typeof document !== 'undefined' && Boolean(document.hidden);
        const notCamerasTab = Boolean(this.app && this.app.currentTab && this.app.currentTab !== 'cameras');
        return !this.externalPauseActive && !isHidden && !notCamerasTab;
      },
    });

    this.fullscreen = new FullscreenViewerController({
      setScrollLock: (locked) => {
        if (typeof document !== 'undefined') {
          document.documentElement.classList.toggle('fullscreen-scroll-locked', locked);
          document.body.classList.toggle('fullscreen-scroll-locked', locked);
        }
      },
      onStateChange: (fsState) => this.applyFullscreenState(fsState),
      onExternalExit: ({ origin }) => {
        if (origin === 'card-fullscreen' && this.mediaDialog?.open) {
          this.mediaDialog.close();
        }
      },
    });

    this.liveAllBtn = document.getElementById('live-all-btn');
    this.gridEl = document.getElementById('cameras-grid');
    this.emptyEl = document.getElementById('cameras-empty');
    this.mediaDialog = document.getElementById('media-dialog');
    this.viewportContainer = document.getElementById('media-viewport-container');
    this.dialogImg = document.getElementById('dialog-snapshot-img');
    this.dialogCanvas = document.getElementById('dialog-detection-canvas');
    this.loadingOverlay = document.getElementById('media-loading');
    this.loadingText = document.getElementById('media-loading-text');
    this.resultsBar = document.getElementById('detection-results-bar');
    this.resultsSummary = document.getElementById('detected-objects-summary');
    this.dialogTitle = document.getElementById('media-dialog-title');
    this.dialogSubtitle = document.getElementById('media-dialog-subtitle');
    this.dialogLiveToggleBtn = document.getElementById('dialog-toggle-live-btn');
    this.dialogLiveToggleLabel = document.getElementById('dialog-toggle-live-label');
    this.dialogQualityToggleBtn = document.getElementById('dialog-toggle-quality-btn');
    this.dialogQualityToggleLabel = document.getElementById('dialog-toggle-quality-label');
    this.dialogLiveYoloBtn = document.getElementById('dialog-toggle-live-yolo-btn');
    this.dialogLiveYoloLabel = document.getElementById('dialog-toggle-live-yolo-label');
    this.dialogFullscreenBtn = document.getElementById('dialog-fullscreen-btn');
    this.mediaPrevBtn = document.getElementById('media-prev-btn');
    this.mediaNextBtn = document.getElementById('media-next-btn');
    this.dialogLiveBadge = document.getElementById('dialog-live-badge');
    this.dialogLiveBadgeText = document.getElementById('dialog-live-badge-text');
    this.dialogLiveError = document.getElementById('dialog-live-error');
    this.dialogLiveErrorMsg = document.getElementById('dialog-live-error-msg');
    this.dialogSnapshotTimestamp = document.getElementById('snapshot-timestamp');
    this.fullscreenCameraTitle = document.getElementById('fullscreen-camera-title');
    this.fullscreenStatusBadge = document.getElementById('fullscreen-status-badge');
    this.fullscreenStatusText = document.getElementById('fullscreen-status-text');
    this.fullscreenExitBtn = document.getElementById('fullscreen-exit-btn');
    this.fullscreenLiveToggleBtn = document.getElementById('fullscreen-toggle-live-btn');
    this.fullscreenLiveToggleLabel = document.getElementById('fullscreen-toggle-live-label');
    this.fullscreenQualityToggleBtn = document.getElementById('fullscreen-toggle-quality-btn');
    this.fullscreenQualityToggleLabel = document.getElementById('fullscreen-toggle-quality-label');
    this.fullscreenLiveYoloBtn = document.getElementById('fullscreen-toggle-live-yolo-btn');
    this.fullscreenLiveYoloLabel = document.getElementById('fullscreen-toggle-live-yolo-label');
    this.fullscreenRefreshSnapshotBtn = document.getElementById('fullscreen-refresh-snapshot-btn');

    this.initEvents();
    this.initLiveStreamEvents();
  }

  initEvents() {
    // Global Live All / Stop All button
    this.liveAllBtn?.addEventListener('click', () => {
      const { allActive } = computeLiveAllState(
        this.cameras.map((c) => c.id),
        (id) => this.getCardState(id)
      );
      if (allActive) {
        this.stopAllLive();
      } else {
        this.startAllLive();
      }
    });

    // Refresh all cameras button
    document.getElementById('refresh-cameras-btn')?.addEventListener('click', () => {
      this.loadCameras(true);
    });

    // Add camera button
    document.getElementById('add-camera-btn')?.addEventListener('click', () => {
      document.getElementById('add-camera-dialog')?.showModal();
    });

    // Add camera form
    document.getElementById('add-camera-form')?.addEventListener('submit', async (e) => {
      e.preventDefault();
      const uri = document.getElementById('new-camera-uri').value.trim();
      const user = document.getElementById('new-camera-user').value.trim();
      const pass = document.getElementById('new-camera-pass').value.trim();

      if (!uri) return;

      try {
        this.app.showToast('Connecting camera...', 'info');
        await api.addCamera(uri, user, pass);
        this.app.showToast('Camera added successfully!', 'success');
        document.getElementById('add-camera-dialog').close();
        document.getElementById('add-camera-form').reset();
        await this.loadCameras();
      } catch (err) {
        this.app.showToast(`Failed to add camera: ${err.message}`, 'error');
      }
    });

    // Dialog Live / Stop toggle button
    this.dialogLiveToggleBtn?.addEventListener('click', () => {
      this.handleLiveToggle();
    });

    // Dialog HD / SD quality toggle button
    this.dialogQualityToggleBtn?.addEventListener('click', () => {
      this.handleQualityToggle();
    });

    // Dialog Live YOLO overlay toggle button (OFF by default)
    this.dialogLiveYoloBtn?.addEventListener('click', () => {
      this.handleLiveYoloToggle();
    });

    // Dialog Live error banner actions
    document.getElementById('dialog-live-retry-btn')?.addEventListener('click', () => {
      if (this.activeCameraId) {
        this.startModalLive({ quality: this.modalQuality });
      }
    });

    document.getElementById('dialog-live-fallback-btn')?.addEventListener('click', () => {
      this.stopModalLive({ loadSnapshot: true, explicit: true });
    });

    // Dialog Refresh Snapshot button
    document.getElementById('dialog-refresh-snapshot-btn')?.addEventListener('click', () => {
      this.handleRefreshSnapshot();
    });

    // Dialog Run YOLO Detect button
    document.getElementById('dialog-run-detect-btn')?.addEventListener('click', () => {
      if (this.activeCameraId) {
        if (this.modalLiveState.state !== 'snapshot' || this.continuity.modalGridPaused) {
          this.stopModalLive({ loadSnapshot: false, explicit: true });
        }
        this.runDetectionInDialog(this.activeCameraId);
      }
    });

    // Dialog Fullscreen toggle button
    this.dialogFullscreenBtn?.addEventListener('click', () => {
      if (!this.activeCameraId) return;
      this.enterFullscreen({ origin: 'modal' });
    });

    this.mediaPrevBtn?.addEventListener('click', (e) => {
      e.stopPropagation();
      this.navigateCamera(-1);
    });

    this.mediaNextBtn?.addEventListener('click', (e) => {
      e.stopPropagation();
      this.navigateCamera(1);
    });

    this.mediaSwipeGuard = bindHorizontalSwipe(this.viewportContainer, {
      onPrev: () => this.navigateCamera(-1),
      onNext: () => this.navigateCamera(1),
      isEnabled: () => Boolean(this.mediaDialog?.open),
    });

    // Fullscreen HUD buttons
    this.fullscreenExitBtn?.addEventListener('click', (e) => {
      e.stopPropagation();
      this.exitFullscreen();
    });

    this.fullscreenLiveToggleBtn?.addEventListener('click', (e) => {
      e.stopPropagation();
      this.handleLiveToggle();
      this.fullscreen.notifyHudInteraction();
    });

    this.fullscreenQualityToggleBtn?.addEventListener('click', (e) => {
      e.stopPropagation();
      this.handleQualityToggle();
      this.fullscreen.notifyHudInteraction();
    });

    this.fullscreenLiveYoloBtn?.addEventListener('click', (e) => {
      e.stopPropagation();
      this.handleLiveYoloToggle();
      this.fullscreen.notifyHudInteraction();
    });

    this.fullscreenRefreshSnapshotBtn?.addEventListener('click', (e) => {
      e.stopPropagation();
      this.handleRefreshSnapshot();
      this.fullscreen.notifyHudInteraction();
    });

    // Reveal HUD on tap, pointer movement, or keyboard focus
    ['pointerdown', 'pointermove', 'focusin', 'keydown'].forEach((evt) => {
      this.viewportContainer?.addEventListener(evt, (e) => {
        if (evt === 'keydown' && this.mediaDialog?.open) {
          if (e.key === 'ArrowLeft') {
            e.preventDefault();
            this.navigateCamera(-1);
            return;
          }
          if (e.key === 'ArrowRight') {
            e.preventDefault();
            this.navigateCamera(1);
            return;
          }
        }
        if (!this.fullscreen.active) return;
        if (evt === 'keydown' && e.key === 'Escape' && this.fullscreen.mode === 'css') {
          e.preventDefault();
          e.stopPropagation();
          this.exitFullscreen();
          return;
        }
        this.fullscreen.notifyHudInteraction();
      });
    });

    this.mediaDialog?.addEventListener('keydown', (e) => {
      if (!this.mediaDialog.open || this.fullscreen.active) return;
      if (e.key === 'ArrowLeft') {
        e.preventDefault();
        this.navigateCamera(-1);
      } else if (e.key === 'ArrowRight') {
        e.preventDefault();
        this.navigateCamera(1);
      }
    });

    // Prevent Escape in CSS fallback fullscreen from closing the underlying modal when launched from modal
    this.mediaDialog?.addEventListener('cancel', (e) => {
      if (this.fullscreen.active && this.fullscreen.mode === 'css') {
        e.preventDefault();
        this.exitFullscreen();
      }
    });

    if (typeof document !== 'undefined') {
      document.addEventListener('fullscreenchange', () => {
        this.fullscreen.handleFullscreenChange();
      });
    }
    if (typeof window !== 'undefined') {
      window.addEventListener('resize', () => this.fullscreen.handleViewportResize());
      window.addEventListener('orientationchange', () => this.fullscreen.handleViewportResize());
    }

    // Clean up HD stream, canvas/blob, and restore paused grid streams when dialog closes
    this.mediaDialog?.addEventListener('close', () => {
      if (this.fullscreen.active) {
        this.fullscreen.exit();
      }
      const closingModalState = this.modalLiveState.state;
      const closingQuality = this.modalQuality;
      const { keptGridCameraId } = this.continuity.closeModal({
        modalState: closingModalState,
        modalYoloEnabled: this.modalLiveYoloEnabled,
      });
      if (keptGridCameraId !== null) {
        const card = this.gridEl?.querySelector(`[data-camera-id="${keptGridCameraId}"]`);
        const cardImg = card?.querySelector('.camera-preview-img');
        const lastBlob = this.lastGridBlobs.get(Number(keptGridCameraId));
        if (cardImg && lastBlob) {
          cardImg.style.display = '';
          const placeholder = card.querySelector('.preview-placeholder');
          if (placeholder) placeholder.style.display = 'none';
          renderBlobToImage(cardImg, lastBlob);
        }
        if (closingQuality === STREAM_QUALITY.GRID && closingModalState === 'live') {
          this.setCardLiveState(keptGridCameraId, 'live');
        } else {
          this.setCardLiveState(keptGridCameraId, 'connecting', 'Connecting...');
        }
      }
      this.modalQuality = STREAM_QUALITY.GRID;
      this.modalLiveYoloEnabled = false;
      this.setModalLiveState('snapshot', '');
      if (this.activeBlobUrl) {
        URL.revokeObjectURL(this.activeBlobUrl);
        this.activeBlobUrl = null;
      }
      revokeImageBlobUrl(this.dialogImg);
      this.clearCanvas();
      this.resultsBar?.classList.add('hidden');
      this.hideLoading();
      this.activeCameraId = null;
      this.syncCameraNavButtons();
    });
  }

  initLiveStreamEvents() {
    this.liveStream.addEventListener('stream:frame', (event) => {
      const { cameraId, quality, blob } = event.detail;
      if (quality === STREAM_QUALITY.GRID) {
        this.lastGridBlobs.set(Number(cameraId), blob);
      }

      const isActiveModalStream =
        this.mediaDialog?.open &&
        Number(this.activeCameraId) === Number(cameraId) &&
        this.modalLiveState.state !== 'snapshot' &&
        quality === this.modalQuality;

      if (isActiveModalStream) {
        this.hideLoading();
        if (this.activeBlobUrl) {
          URL.revokeObjectURL(this.activeBlobUrl);
          this.activeBlobUrl = null;
        }
        renderBlobToImage(this.dialogImg, blob);
        if (this.dialogSnapshotTimestamp) {
          this.dialogSnapshotTimestamp.textContent =
            quality === STREAM_QUALITY.HD ? 'Live HD' : 'Live';
        }
        if (this.modalLiveState.state !== 'live') {
          this.setModalLiveState('live');
        }
        if (quality === STREAM_QUALITY.GRID && this.getCardState(cameraId).state !== 'live') {
          this.setCardLiveState(cameraId, 'live');
        }
        return;
      }

      if (quality !== STREAM_QUALITY.GRID) return;

      const card = this.gridEl?.querySelector(`[data-camera-id="${cameraId}"]`);
      if (!card) return;

      const img = card.querySelector('.camera-preview-img');
      const placeholder = card.querySelector('.preview-placeholder');
      if (img) {
        img.style.display = '';
        if (placeholder) placeholder.style.display = 'none';
        renderBlobToImage(img, blob);
      }

      if (this.getCardState(cameraId).state !== 'live') {
        this.setCardLiveState(cameraId, 'live');
      }
    });

    this.liveStream.addEventListener('stream:status', (event) => {
      const { camera_id: cameraId, quality, state, message } = event.detail;
      const isActiveModalStream =
        this.mediaDialog?.open &&
        Number(this.activeCameraId) === Number(cameraId) &&
        this.modalLiveState.state !== 'snapshot' &&
        quality === this.modalQuality;

      if (isActiveModalStream) {
        if (state === 'connecting' || state === 'starting') {
          this.setModalLiveState(
            'connecting',
            message || (quality === STREAM_QUALITY.HD ? 'Connecting HD...' : 'Connecting...')
          );
        } else if (state === 'streaming') {
          this.setModalLiveState('live');
        } else if (state === 'error') {
          this.liveStream.stop(cameraId, quality);
          this.setModalLiveState(
            'error',
            message || (quality === STREAM_QUALITY.HD ? 'Failed to start HD live stream' : 'Failed to start live stream')
          );
          if (quality === STREAM_QUALITY.GRID) {
            this.setCardLiveState(cameraId, 'error', message || 'Failed to start live stream');
          }
        } else if (state === 'stopped') {
          if (this.modalLiveState.state !== 'error' && this.modalLiveState.state !== 'snapshot') {
            this.setModalLiveState('snapshot', '');
          }
          if (quality === STREAM_QUALITY.GRID && this.getCardState(cameraId).state !== 'error') {
            this.setCardLiveState(cameraId, 'snapshot', '');
          }
        }
        return;
      }

      if (quality !== STREAM_QUALITY.GRID) return;

      if (state === 'connecting' || state === 'starting') {
        this.setCardLiveState(cameraId, 'connecting', message || 'Connecting...');
      } else if (state === 'streaming') {
        this.setCardLiveState(cameraId, 'live');
      } else if (state === 'error') {
        // Server terminated this stream with an error; remove from active list so reconnect does not loop on it.
        this.liveStream.stop(cameraId, STREAM_QUALITY.GRID);
        this.setCardLiveState(cameraId, 'error', message || 'Failed to start live stream');
      } else if (state === 'stopped') {
        if (Number(this.activeCameraId) === Number(cameraId) && this.mediaDialog?.open) {
          // Switching grid -> hd stopped grid while modal is open: avoid triggering /snapshot.
          if (this.getCardState(cameraId).state !== 'error') {
            this.setCardLiveState(cameraId, 'snapshot', '');
          }
        } else if (this.getCardState(cameraId).state !== 'error') {
          this.resetCardToSnapshot(cameraId);
        }
      }
    });

    this.liveStream.addEventListener('stream:detections', (event) => {
      const {
        camera_id: cameraId,
        quality,
        frame_width: frameWidth,
        frame_height: frameHeight,
        objects,
      } = event.detail || {};

      if (
        quality !== this.modalQuality ||
        !this.mediaDialog?.open ||
        Number(this.activeCameraId) !== Number(cameraId) ||
        this.modalLiveState.state === 'snapshot' ||
        !this.modalLiveYoloEnabled
      ) {
        return;
      }

      this.drawDetections(objects || [], frameWidth, frameHeight);
      this.displayDetectionSummary(objects || []);
    });

    this.liveStream.addEventListener('ws:error', () => {
      for (const stream of this.liveStream.getActiveStreams()) {
        if (
          this.mediaDialog?.open &&
          Number(this.activeCameraId) === Number(stream.cameraId) &&
          stream.quality === this.modalQuality &&
          this.modalLiveState.state === 'connecting'
        ) {
          this.setModalLiveState(
            'connecting',
            stream.quality === STREAM_QUALITY.HD ? 'Connecting HD...' : 'Connecting...'
          );
        } else if (
          stream.quality === STREAM_QUALITY.GRID &&
          this.getCardState(stream.cameraId).state === 'connecting'
        ) {
          this.setCardLiveState(stream.cameraId, 'connecting', 'Connecting...');
        }
      }
    });
  }

  getCardState(cameraId) {
    return this.cardStates.get(Number(cameraId)) || { state: 'snapshot', message: '' };
  }

  setCardLiveState(cameraId, state, message = '') {
    const id = Number(cameraId);
    this.cardStates.set(id, { state, message });
    const card = this.gridEl?.querySelector(`[data-camera-id="${id}"]`);
    if (card) {
      this.applyCardLiveState(card, id);
    }
    this.syncLiveAllButton();
  }

  applyCardLiveState(card, cameraId) {
    const { state, message } = this.getCardState(cameraId);
    card.dataset.liveState = state;

    const badge = card.querySelector('.camera-live-badge');
    const badgeLabel = card.querySelector('.camera-live-badge-text');
    const errorOverlay = card.querySelector('.camera-live-error');
    const errorMsgEl = card.querySelector('.camera-live-error-msg');
    const toggleBtn = card.querySelector('.btn-toggle-live');
    const toggleLabel = toggleBtn?.querySelector('.btn-toggle-live-label');

    if (badge && badgeLabel) {
      badge.className = `camera-live-badge state-${state}`;
      if (state === 'snapshot') {
        badge.classList.add('hidden');
        badgeLabel.textContent = '';
      } else if (state === 'connecting') {
        badge.classList.remove('hidden');
        badgeLabel.textContent = 'Connecting...';
      } else if (state === 'live') {
        badge.classList.remove('hidden');
        badgeLabel.textContent = 'LIVE';
      } else if (state === 'error') {
        badge.classList.remove('hidden');
        badgeLabel.textContent = 'Error';
      }
    }

    if (errorOverlay && errorMsgEl) {
      if (state === 'error') {
        errorMsgEl.textContent = message || 'Live stream unavailable.';
        errorOverlay.classList.remove('hidden');
      } else {
        errorMsgEl.textContent = '';
        errorOverlay.classList.add('hidden');
      }
    }

    if (toggleBtn && toggleLabel) {
      const isLiveOrPending = state === 'connecting' || state === 'live' || state === 'error';
      toggleBtn.setAttribute('aria-pressed', isLiveOrPending ? 'true' : 'false');
      toggleBtn.classList.toggle('btn-danger', isLiveOrPending);
      toggleBtn.classList.toggle('btn-secondary', !isLiveOrPending);
      toggleLabel.textContent = isLiveOrPending ? 'Stop' : 'Live';
      toggleBtn.title = isLiveOrPending ? 'Stop live stream' : 'Start live stream';
    }
  }

  startCardLive(cameraId, { yolo = false } = {}) {
    const id = Number(cameraId);
    this.setCardLiveState(id, 'connecting', 'Connecting...');
    this.liveStream.play(id, STREAM_QUALITY.GRID, { yolo: Boolean(yolo) });
  }

  stopCardLive(cameraId) {
    const id = Number(cameraId);
    this.liveStream.stop(id, STREAM_QUALITY.GRID);
    this.resetCardToSnapshot(id);
  }

  pauseCardLive(cameraId) {
    const id = Number(cameraId);
    this.liveStream.stop(id, STREAM_QUALITY.GRID);
    this.setCardLiveState(id, 'snapshot', '');
  }

  resetCardToSnapshot(cameraId) {
    const id = Number(cameraId);
    this.lastGridBlobs.delete(id);
    const card = this.gridEl?.querySelector(`[data-camera-id="${id}"]`);
    if (card) {
      const img = card.querySelector('.camera-preview-img');
      if (img) {
        revokeImageBlobUrl(img);
        img.style.display = '';
      }
      const placeholder = card.querySelector('.preview-placeholder');
      if (placeholder) placeholder.style.display = 'none';
      this.loadCardThumbnail(id, card);
    }
    this.setCardLiveState(id, 'snapshot', '');
  }

  stopAllLive() {
    if (this.fullscreen.active) {
      this.fullscreen.exit();
    }
    this.continuity.reset();
    this.lastGridBlobs.clear();
    this.modalQuality = STREAM_QUALITY.GRID;
    this.modalLiveYoloEnabled = false;
    this.setModalLiveState('snapshot', '');
    this.clearCanvas();
    this.resultsBar?.classList.add('hidden');
    revokeImageBlobUrl(this.dialogImg);
    this.liveStream.stopAll();
    for (const cam of this.cameras) {
      if (this.getCardState(cam.id).state !== 'snapshot') {
        this.resetCardToSnapshot(cam.id);
      }
    }
    this.syncLiveAllButton();
  }

  startAllLive() {
    const { inactiveIds } = computeLiveAllState(
      this.cameras.map((c) => c.id),
      (id) => this.getCardState(id)
    );
    for (const id of inactiveIds) {
      this.startCardLive(id);
    }
    this.syncLiveAllButton();
  }

  resumeGridLive(cameraIds) {
    const loadedIds = new Set(this.cameras.map((c) => Number(c.id)));
    for (const id of cameraIds) {
      if (loadedIds.has(Number(id))) {
        this.startCardLive(id);
      }
    }
    this.syncLiveAllButton();
  }

  getActiveGridCameraIds() {
    return this.liveStream
      .getActiveStreams()
      .filter((s) => s.quality === STREAM_QUALITY.GRID)
      .map((s) => s.cameraId);
  }

  syncLiveAllButton() {
    const btn = this.liveAllBtn;
    if (!btn) return;

    const { hasCameras, allActive } = computeLiveAllState(
      this.cameras.map((c) => c.id),
      (id) => this.getCardState(id)
    );

    btn.disabled = !hasCameras;
    btn.setAttribute('aria-pressed', allActive ? 'true' : 'false');
    btn.classList.toggle('btn-danger', allActive);
    btn.classList.toggle('btn-secondary', !allActive);
    btn.title = allActive
      ? 'Stop all live camera streams'
      : 'Start live streams for all cameras';

    const label = btn.querySelector('.live-all-label');
    if (label) {
      label.textContent = allActive ? 'Stop All' : 'Live All';
    }
  }

  handleVisibilityChange(visibilityState) {
    this.autoPause.handleVisibilityChange(visibilityState);
  }

  handleTabLeave() {
    this.autoPause.handleTabLeave();
  }

  handleBeforeUnload() {
    this.autoPause.handleBeforeUnload();
  }

  setModalLiveState(state, message = '') {
    this.modalLiveState = { state, message };
    this.applyModalLiveState();
  }

  applyModalLiveState() {
    const { state, message } = this.modalLiveState;
    if (this.mediaDialog) {
      this.mediaDialog.dataset.liveState = state;
    }

    if (this.dialogLiveBadge && this.dialogLiveBadgeText) {
      this.dialogLiveBadge.className = `camera-live-badge state-${state}`;
      if (state === 'snapshot') {
        this.dialogLiveBadge.classList.add('hidden');
        this.dialogLiveBadgeText.textContent = '';
      } else if (state === 'connecting') {
        this.dialogLiveBadge.classList.remove('hidden');
        this.dialogLiveBadgeText.textContent =
          message || (this.modalQuality === STREAM_QUALITY.HD ? 'Connecting HD...' : 'Connecting...');
      } else if (state === 'live') {
        this.dialogLiveBadge.classList.remove('hidden');
        this.dialogLiveBadgeText.textContent =
          this.modalQuality === STREAM_QUALITY.HD ? 'LIVE HD' : 'LIVE';
      } else if (state === 'error') {
        this.dialogLiveBadge.classList.remove('hidden');
        this.dialogLiveBadgeText.textContent = 'Error';
      }
    }

    if (this.dialogLiveError && this.dialogLiveErrorMsg) {
      if (state === 'error') {
        this.dialogLiveErrorMsg.textContent =
          message || (this.modalQuality === STREAM_QUALITY.HD ? 'HD live stream unavailable.' : 'Live stream unavailable.');
        this.dialogLiveError.classList.remove('hidden');
      } else {
        this.dialogLiveErrorMsg.textContent = '';
        this.dialogLiveError.classList.add('hidden');
      }
    }

    if (this.dialogLiveToggleBtn && this.dialogLiveToggleLabel) {
      const isLiveOrPending = state === 'connecting' || state === 'live' || state === 'error';
      this.dialogLiveToggleBtn.setAttribute('aria-pressed', isLiveOrPending ? 'true' : 'false');
      this.dialogLiveToggleBtn.classList.toggle('btn-danger', isLiveOrPending);
      this.dialogLiveToggleBtn.classList.toggle('btn-secondary', !isLiveOrPending);
      this.dialogLiveToggleLabel.textContent = isLiveOrPending ? 'Stop' : 'Live';
      this.dialogLiveToggleBtn.title = isLiveOrPending ? 'Stop live stream' : 'Start live stream';
    }

    this.applyModalQualityState();
    this.applyModalLiveYoloState();
    this.syncFullscreenHudState();
    this.fullscreen.setLiveState(state);
  }

  applyModalQualityState() {
    const state = this.modalLiveState.state;
    const visible = state === 'connecting' || state === 'live' || state === 'error';
    const isHd = this.modalQuality === STREAM_QUALITY.HD;

    this.syncQualityToggleButton(this.dialogQualityToggleBtn, this.dialogQualityToggleLabel, {
      visible,
      isHd,
    });
    this.syncQualityToggleButton(this.fullscreenQualityToggleBtn, this.fullscreenQualityToggleLabel, {
      visible,
      isHd,
    });
  }

  syncQualityToggleButton(btn, label, { visible, isHd }) {
    if (!btn || !label) return;
    btn.classList.toggle('hidden', !visible);
    btn.setAttribute('aria-pressed', isHd ? 'true' : 'false');
    btn.classList.toggle('btn-primary', isHd);
    btn.classList.toggle('btn-secondary', !isHd);
    label.textContent = isHd ? 'HD: ON' : 'HD: OFF';
    btn.title = isHd ? 'Switch to standard (Grid) live stream' : 'Switch to HD live stream';
  }

  applyModalLiveYoloState() {
    const liveActive =
      this.modalLiveState.state === 'connecting' || this.modalLiveState.state === 'live';

    if (!liveActive) {
      this.modalLiveYoloEnabled = false;
    }

    const enabled = liveActive && this.modalLiveYoloEnabled;
    this.syncYoloToggleButton(this.dialogLiveYoloBtn, this.dialogLiveYoloLabel, {
      visible: liveActive,
      enabled,
    });
    this.syncYoloToggleButton(this.fullscreenLiveYoloBtn, this.fullscreenLiveYoloLabel, {
      visible: liveActive,
      enabled,
    });
  }

  syncYoloToggleButton(btn, label, { visible, enabled }) {
    if (!btn || !label) return;
    btn.classList.toggle('hidden', !visible);
    btn.setAttribute('aria-pressed', enabled ? 'true' : 'false');
    btn.classList.toggle('btn-primary', enabled);
    btn.classList.toggle('btn-secondary', !enabled);
    label.textContent = enabled ? 'Live YOLO: ON' : 'Live YOLO: OFF';
  }

  syncFullscreenHudState() {
    const { state, message } = this.modalLiveState;

    if (this.fullscreenCameraTitle) {
      this.fullscreenCameraTitle.textContent = this.dialogTitle?.textContent || 'Camera';
    }

    if (this.fullscreenStatusBadge && this.fullscreenStatusText) {
      this.fullscreenStatusBadge.className = `camera-live-badge state-${state}`;
      if (state === 'snapshot') {
        this.fullscreenStatusText.textContent = 'Snapshot';
      } else if (state === 'connecting') {
        this.fullscreenStatusText.textContent =
          message || (this.modalQuality === STREAM_QUALITY.HD ? 'Connecting HD...' : 'Connecting...');
      } else if (state === 'live') {
        this.fullscreenStatusText.textContent =
          this.modalQuality === STREAM_QUALITY.HD ? 'LIVE HD' : 'LIVE';
      } else if (state === 'error') {
        this.fullscreenStatusText.textContent = 'Error';
      }
    }

    if (this.fullscreenLiveToggleBtn && this.fullscreenLiveToggleLabel) {
      const isLiveOrPending = state === 'connecting' || state === 'live' || state === 'error';
      this.fullscreenLiveToggleBtn.setAttribute('aria-pressed', isLiveOrPending ? 'true' : 'false');
      this.fullscreenLiveToggleBtn.classList.toggle('btn-danger', isLiveOrPending);
      this.fullscreenLiveToggleBtn.classList.toggle('btn-secondary', !isLiveOrPending);
      this.fullscreenLiveToggleLabel.textContent = isLiveOrPending ? 'Stop' : 'Live';
      this.fullscreenLiveToggleBtn.title = isLiveOrPending ? 'Stop live stream' : 'Start live stream';
    }
  }

  applyFullscreenState(fsState) {
    const container = this.viewportContainer;
    if (!container) return;

    container.classList.toggle('is-fullscreen', fsState.active);
    container.classList.toggle('is-fullscreen-native', fsState.active && fsState.mode === 'native');
    container.classList.toggle('is-fullscreen-css', fsState.active && fsState.mode === 'css');
    container.classList.toggle('is-rotated-portrait', fsState.active && fsState.mode === 'css' && fsState.rotated);
    container.classList.toggle('is-hud-hidden', fsState.active && !fsState.hudVisible);
  }

  async enterFullscreen({ origin = 'modal' } = {}) {
    if (!this.viewportContainer) return;
    this.syncFullscreenHudState();
    await this.fullscreen.enter({
      element: this.viewportContainer,
      origin,
      liveState: this.modalLiveState.state,
    });
    this.viewportContainer.focus?.({ preventScroll: true });
  }

  async exitFullscreen() {
    const { exited, origin } = await this.fullscreen.exit();
    if (exited && origin === 'card-fullscreen' && this.mediaDialog?.open) {
      this.mediaDialog.close();
    }
  }

  handleLiveToggle() {
    if (!this.activeCameraId) return;
    if (this.modalLiveState.state === 'snapshot') {
      this.startModalLive({ quality: STREAM_QUALITY.GRID });
    } else {
      this.stopModalLive({ loadSnapshot: true, explicit: true });
    }
  }

  handleQualityToggle() {
    if (!this.activeCameraId) return;
    const state = this.modalLiveState.state;
    if (state !== 'connecting' && state !== 'live' && state !== 'error') {
      return;
    }

    const nextQuality =
      this.modalQuality === STREAM_QUALITY.HD ? STREAM_QUALITY.GRID : STREAM_QUALITY.HD;
    this.modalQuality = nextQuality;
    this.clearCanvas();
    this.resultsBar?.classList.add('hidden');
    const statusMsg =
      nextQuality === STREAM_QUALITY.HD ? 'Switching to HD...' : 'Switching to SD...';
    if (this.dialogSnapshotTimestamp) {
      this.dialogSnapshotTimestamp.textContent = statusMsg;
    }
    this.setModalLiveState('connecting', statusMsg);
    this.continuity.switchModalQuality(nextQuality, { yolo: this.modalLiveYoloEnabled });
  }

  handleLiveYoloToggle() {
    if (!this.activeCameraId) return;
    if (this.modalLiveState.state !== 'connecting' && this.modalLiveState.state !== 'live') {
      return;
    }
    this.modalLiveYoloEnabled = !this.modalLiveYoloEnabled;
    this.liveStream.setYolo(
      Number(this.activeCameraId),
      this.modalQuality,
      this.modalLiveYoloEnabled
    );
    this.applyModalLiveYoloState();
    if (!this.modalLiveYoloEnabled) {
      this.clearCanvas();
      this.resultsBar?.classList.add('hidden');
    }
  }

  handleRefreshSnapshot() {
    if (!this.activeCameraId) return;
    if (this.modalLiveState.state !== 'snapshot' || this.continuity.modalGridPaused) {
      this.stopModalLive({ loadSnapshot: false, explicit: true });
    }
    this.loadSnapshotInDialog(this.activeCameraId);
  }

  async openFullscreenFromCard(cameraId) {
    // Enter fullscreen synchronously inside the user gesture before awaiting network/image loads.
    const { id, mode } = this.#prepareMediaDialog(cameraId, 'preview-click', 'card-fullscreen');
    const enterPromise = this.enterFullscreen({ origin: 'card-fullscreen' });
    if (mode === 'snapshot') {
      await Promise.all([enterPromise, this.loadSnapshotInDialog(id)]);
    } else {
      await enterPromise;
    }
  }

  startModalLive({ quality = STREAM_QUALITY.GRID } = {}) {
    if (!this.activeCameraId) return;

    this.modalQuality = quality;
    this.hideLoading();
    this.clearCanvas();
    this.resultsBar?.classList.add('hidden');
    const msg = quality === STREAM_QUALITY.HD ? 'Connecting HD...' : 'Connecting...';
    if (this.dialogSnapshotTimestamp) {
      this.dialogSnapshotTimestamp.textContent = msg;
    }

    this.modalLiveYoloEnabled = false;
    this.setModalLiveState('connecting', msg);
    this.continuity.startModalLive({ quality, yolo: false });
  }

  stopModalLive({ loadSnapshot = true, explicit = true } = {}) {
    const id = this.activeCameraId !== null ? Number(this.activeCameraId) : null;

    this.continuity.stopModalLive({ explicit });
    this.modalLiveYoloEnabled = false;
    this.modalQuality = STREAM_QUALITY.GRID;
    revokeImageBlobUrl(this.dialogImg);
    this.clearCanvas();
    this.resultsBar?.classList.add('hidden');
    this.setModalLiveState('snapshot', '');
    if (explicit && id !== null) {
      this.setCardLiveState(id, 'snapshot', '');
    }

    if (loadSnapshot && id !== null && this.mediaDialog?.open) {
      this.loadSnapshotInDialog(id);
    }
  }

  async loadCameras(refreshSnapshots = false) {
    try {
      this.cameras = await api.getCameras();
      this.renderGrid(refreshSnapshots);
    } catch (err) {
      console.error('Failed to load cameras:', err);
      this.app.showToast(`Error loading cameras: ${err.message}`, 'error');
    }
  }

  renderGrid(refreshSnapshots = false) {
    this.gridEl?.querySelectorAll('.camera-preview-img').forEach((img) => {
      revokeImageBlobUrl(img);
    });

    if (!this.cameras || this.cameras.length === 0) {
      this.gridEl.innerHTML = '';
      this.emptyEl.classList.remove('hidden');
      this.syncLiveAllButton();
      return;
    }

    this.emptyEl.classList.add('hidden');
    this.gridEl.innerHTML = this.cameras.map(cam => this.createCameraCardHtml(cam)).join('');

    // Attach card event listeners
    this.cameras.forEach(cam => {
      const card = this.gridEl.querySelector(`[data-camera-id="${cam.id}"]`);
      if (!card) return;

      // Live / Stop toggle button
      card.querySelector('.btn-toggle-live')?.addEventListener('click', (e) => {
        e.stopPropagation();
        const current = this.getCardState(cam.id).state;
        if (current === 'snapshot') {
          this.startCardLive(cam.id);
        } else {
          this.stopCardLive(cam.id);
        }
      });

      // Error banner actions: Retry or return to Snapshot
      card.querySelector('.btn-live-retry')?.addEventListener('click', (e) => {
        e.stopPropagation();
        this.startCardLive(cam.id);
      });

      card.querySelector('.btn-live-fallback')?.addEventListener('click', (e) => {
        e.stopPropagation();
        this.stopCardLive(cam.id);
      });

      // Quick fullscreen button
      card.querySelector('.btn-quick-fullscreen')?.addEventListener('click', (e) => {
        e.stopPropagation();
        this.openFullscreenFromCard(cam.id);
      });

      // Quick snapshot buttons (both preview overlay and footer button)
      card.querySelectorAll('.btn-quick-snapshot').forEach(btn => {
        btn.addEventListener('click', (e) => {
          e.stopPropagation();
          this.openMediaDialog(cam.id, 'snapshot');
        });
      });

      // Quick YOLO detection buttons (both preview overlay and footer button)
      card.querySelectorAll('.btn-quick-detect').forEach(btn => {
        btn.addEventListener('click', (e) => {
          e.stopPropagation();
          this.openMediaDialog(cam.id, 'detect');
        });
      });

      // Delete camera button
      card.querySelector('.btn-delete-camera')?.addEventListener('click', (e) => {
        e.stopPropagation();
        this.confirmDeleteCamera(cam);
      });

      // Per-camera Daily Timelapse toggle
      const timelapseToggle = card.querySelector('.camera-timelapse-toggle');
      timelapseToggle?.addEventListener('change', async (e) => {
        const nextEnabled = Boolean(e.target.checked);
        timelapseToggle.disabled = true;
        try {
          await api.setCameraTimelapse(cam.id, nextEnabled);
          cam.timelapse_enabled = nextEnabled;
          this.app.showToast(
            `Daily timelapse ${nextEnabled ? 'enabled' : 'disabled'} for ${cam.name}`,
            'success'
          );
        } catch (err) {
          timelapseToggle.checked = !nextEnabled;
          this.app.showToast(`Failed to update timelapse setting: ${err.message}`, 'error');
        } finally {
          timelapseToggle.disabled = false;
        }
      });

      // Click on preview image opens dialog (HD live if card is live/connecting, otherwise snapshot)
      card.querySelector('.camera-preview-box')?.addEventListener('click', () => {
        this.openMediaDialog(cam.id, 'preview-click');
      });

      this.applyCardLiveState(card, cam.id);

      // Load initial snapshot thumbnail only in snapshot mode
      if (this.getCardState(cam.id).state === 'snapshot' && (refreshSnapshots || !card.querySelector('.camera-preview-img'))) {
        this.loadCardThumbnail(cam.id, card);
      }
    });

    this.syncLiveAllButton();
  }

  createCameraCardHtml(cam) {
    const statusText = cam.subscriptors_count > 0 ? 'Subscribed' : 'Ready';
    const statusClass = 'status-online';
    const snapshotUrl = api.getSnapshotUrl(cam.id);

    return `
      <article class="camera-card" data-camera-id="${cam.id}" data-live-state="snapshot">
        <header class="camera-card-header">
          <div class="camera-title-group">
            <span class="camera-name">${this.escapeHtml(cam.name)}</span>
            <span class="camera-address">${this.escapeHtml(cam.address || cam.uri)}</span>
          </div>
          <span class="status-pill ${statusClass}">
            <span class="status-dot"></span>
            ${statusText}
          </span>
        </header>

        <div class="camera-preview-box" title="Click to inspect snapshot">
          <img class="camera-preview-img" src="${snapshotUrl}" alt="${this.escapeHtml(cam.name)} snapshot" loading="lazy"
               onerror="this.style.display='none'; this.nextElementSibling.style.display='flex';">
          <div class="preview-placeholder" style="display: none;">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M23 19a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h4l2-3h6l2 3h4a2 2 0 0 1 2 2z"></path><circle cx="12" cy="13" r="4"></circle></svg>
            <span>Click to load snapshot</span>
          </div>
          <div class="camera-live-badge hidden" aria-live="polite">
            <span class="camera-live-dot"></span>
            <span class="camera-live-badge-text"></span>
          </div>
          <div class="camera-live-error hidden" role="status" aria-live="polite">
            <p class="camera-live-error-msg"></p>
            <div class="camera-live-error-actions">
              <button type="button" class="btn btn-primary btn-sm btn-live-retry">Retry</button>
              <button type="button" class="btn btn-secondary btn-sm btn-live-fallback">Snapshot</button>
            </div>
          </div>
          <div class="preview-overlay-actions">
            <button type="button" class="overlay-btn btn-quick-fullscreen" title="Fullscreen" aria-label="Fullscreen">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="M8 3H5a2 2 0 0 0-2 2v3m18 0V5a2 2 0 0 0-2-2h-3m0 18h3a2 2 0 0 0 2-2v-3M3 16v3a2 2 0 0 0 2 2h3"/></svg>
            </button>
            <button class="overlay-btn btn-quick-snapshot" title="Full Snapshot" aria-label="Full Snapshot">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7"/></svg>
            </button>
            <button class="overlay-btn btn-quick-detect" title="YOLO Detection" aria-label="YOLO Detection">
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><circle cx="12" cy="12" r="10"/><path d="m4.93 4.93 4.24 4.24"/><path d="m14.83 9.17 4.24-4.24"/><path d="m14.83 14.83 4.24 4.24"/><path d="m9.17 14.83-4.24 4.24"/></svg>
            </button>
          </div>
        </div>

        <div class="camera-card-body">
          <div class="meta-row">
            <span class="meta-label">Manufacturer</span>
            <span class="meta-value">${this.escapeHtml(cam.manufacturer || 'ONVIF')}</span>
          </div>
          <div class="meta-row">
            <span class="meta-label">Model</span>
            <span class="meta-value">${this.escapeHtml(cam.model || 'Generic')}</span>
          </div>
          <div class="meta-row">
            <span class="meta-label">Snapshot Method</span>
            <span class="meta-value">${this.escapeHtml(cam.snapshot_method?.toUpperCase() || 'API')}</span>
          </div>
          <div class="meta-row camera-timelapse-row">
            <label class="meta-label" for="cam-timelapse-${cam.id}">Daily Timelapse</label>
            <label class="switch-wrapper">
              <input type="checkbox" id="cam-timelapse-${cam.id}" class="camera-timelapse-toggle" role="switch" ${cam.timelapse_enabled !== false ? 'checked' : ''} aria-label="Include ${this.escapeHtml(cam.name)} in daily timelapse">
              <span class="switch-slider"></span>
            </label>
          </div>
        </div>

        <footer class="camera-card-footer">
          <button type="button" class="btn btn-secondary btn-toggle-live" aria-pressed="false" title="Start live stream">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polygon points="5 3 19 12 5 21 5 3"/></svg>
            <span class="btn-toggle-live-label">Live</span>
          </button>
          <button class="btn btn-secondary btn-quick-snapshot">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><path d="M23 19a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h4l2-3h6l2 3h4a2 2 0 0 1 2 2z"/><circle cx="12" cy="13" r="4"/></svg>
            <span>Snapshot</span>
          </button>
          <button class="btn btn-primary btn-quick-detect">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><circle cx="12" cy="12" r="10"/><path d="m4.93 4.93 4.24 4.24"/><path d="m14.83 9.17 4.24-4.24"/><path d="m14.83 14.83 4.24 4.24"/><path d="m9.17 14.83-4.24 4.24"/></svg>
            <span>Detect</span>
          </button>
          <button class="icon-button btn-delete-camera" title="Delete Camera" aria-label="Delete Camera">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><polyline points="3 6 5 6 21 6"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/></svg>
          </button>
        </footer>
      </article>
    `;
  }

  loadCardThumbnail(cameraId, card) {
    const img = card.querySelector('.camera-preview-img');
    if (!img) return;
    const url = api.getSnapshotUrl(cameraId, Date.now());
    img.src = url;
  }

  #prepareMediaDialog(cameraId, intent = 'snapshot', origin = 'modal') {
    if (this.continuity.activeCameraId !== null) {
      this.continuity.closeModal({
        modalState: this.modalLiveState.state,
        modalYoloEnabled: this.modalLiveYoloEnabled,
      });
    }

    const id = Number(cameraId);
    this.activeCameraId = id;
    this.syncCameraNavButtons();
    const camera = this.cameras.find(c => Number(c.id) === id);

    this.dialogTitle.textContent = camera ? camera.name : `Camera ${id}`;
    this.dialogSubtitle.textContent = camera ? camera.address || camera.uri : '';
    this.resultsBar.classList.add('hidden');
    this.clearCanvas();
    this.hideLoading();

    // Capture the card's current visible frame before continuity pauses/resets Grid cards.
    const bridgeBlob = this.lastGridBlobs.get(id) || null;
    const cardImgSrc =
      this.gridEl?.querySelector(`[data-camera-id="${id}"] .camera-preview-img`)?.getAttribute('src') || null;

    const { mode, quality, initialState, bridgeFromCard } = this.continuity.openModal({
      cameraId: id,
      intent,
      origin,
    });

    if (mode === 'live') {
      this.modalQuality = quality || STREAM_QUALITY.GRID;
      this.modalLiveYoloEnabled = false;
      const isAlreadyLive = initialState === 'live';
      if (this.dialogSnapshotTimestamp) {
        this.dialogSnapshotTimestamp.textContent = isAlreadyLive ? 'Live' : 'Connecting...';
      }
      if (bridgeFromCard) {
        if (this.activeBlobUrl) {
          URL.revokeObjectURL(this.activeBlobUrl);
          this.activeBlobUrl = null;
        }
        if (bridgeBlob) {
          renderBlobToImage(this.dialogImg, bridgeBlob);
        } else if (cardImgSrc) {
          revokeImageBlobUrl(this.dialogImg);
          this.dialogImg.src = cardImgSrc;
        }
      }
      this.setModalLiveState(
        isAlreadyLive ? 'live' : 'connecting',
        isAlreadyLive ? '' : 'Connecting...'
      );
      if (!this.mediaDialog.open) {
        this.mediaDialog.showModal();
      }
      return { id, mode };
    }

    this.modalQuality = STREAM_QUALITY.GRID;
    this.setModalLiveState('snapshot', '');
    if (!this.mediaDialog.open) {
      this.mediaDialog.showModal();
    }
    return { id, mode };
  }

  syncCameraNavButtons() {
    const idx =
      this.activeCameraId !== null
        ? this.cameras.findIndex((c) => Number(c.id) === Number(this.activeCameraId))
        : -1;
    const nav = getAdjacentNavigation(this.cameras, idx);
    this.mediaPrevBtn?.classList.toggle('hidden', !nav.hasPrev);
    this.mediaNextBtn?.classList.toggle('hidden', !nav.hasNext);
  }

  async navigateCamera(delta) {
    if (this.activeCameraId === null || this.cameras.length === 0) return;
    const idx = this.cameras.findIndex((c) => Number(c.id) === Number(this.activeCameraId));
    const nav = getAdjacentNavigation(this.cameras, idx);
    const target = delta < 0 ? nav.prevItem : nav.nextItem;
    if (!target) return;

    const wasLive =
      this.modalLiveState.state === 'live' || this.modalLiveState.state === 'connecting';
    const preferredQuality = this.modalQuality || STREAM_QUALITY.GRID;
    const origin = this.fullscreen.active ? this.fullscreen.origin : 'modal';

    const { id, mode } = this.#prepareMediaDialog(target.id, 'preview-click', origin);
    if (this.fullscreen.active) {
      this.fullscreen.notifyHudInteraction();
    }

    if (wasLive && mode === 'snapshot') {
      this.startModalLive({ quality: preferredQuality });
    } else if (mode === 'snapshot') {
      await this.loadSnapshotInDialog(id);
    }
  }

  async openMediaDialog(cameraId, intent = 'snapshot', { origin = 'modal' } = {}) {
    const { id, mode } = this.#prepareMediaDialog(cameraId, intent, origin);

    if (mode === 'detect') {
      await this.runDetectionInDialog(id);
    } else if (mode === 'snapshot') {
      await this.loadSnapshotInDialog(id);
    }
  }

  async loadSnapshotInDialog(cameraId) {
    this.showLoading('Fetching snapshot...');
    this.clearCanvas();
    this.resultsBar.classList.add('hidden');
    revokeImageBlobUrl(this.dialogImg);

    try {
      const blob = await api.fetchSnapshotBlob(cameraId);
      if (Number(this.activeCameraId) !== Number(cameraId)) {
        return;
      }
      if (this.activeBlobUrl) {
        URL.revokeObjectURL(this.activeBlobUrl);
      }
      this.activeBlobUrl = URL.createObjectURL(blob);
      this.dialogImg.src = this.activeBlobUrl;

      await new Promise((resolve) => {
        this.dialogImg.onload = resolve;
      });
      if (Number(this.activeCameraId) !== Number(cameraId)) {
        return;
      }

      document.getElementById('snapshot-timestamp').textContent = `Updated: ${new Date().toLocaleTimeString()}`;
    } catch (err) {
      if (Number(this.activeCameraId) === Number(cameraId)) {
        this.app.showToast(`Snapshot error: ${err.message}`, 'error');
      }
    } finally {
      if (Number(this.activeCameraId) === Number(cameraId)) {
        this.hideLoading();
      }
    }
  }

  async runDetectionInDialog(cameraId) {
    this.showLoading('Running YOLO detection...');
    this.clearCanvas();
    this.resultsBar.classList.add('hidden');

    try {
      const res = await api.detectObjects(cameraId);

      if (res.snapshot_base64) {
        if (this.activeBlobUrl) {
          URL.revokeObjectURL(this.activeBlobUrl);
          this.activeBlobUrl = null;
        }
        this.dialogImg.src = `data:image/jpeg;base64,${res.snapshot_base64}`;
        await new Promise((resolve, reject) => {
          this.dialogImg.onload = resolve;
          this.dialogImg.onerror = reject;
        });
        document.getElementById('snapshot-timestamp').textContent = `Updated: ${new Date().toLocaleTimeString()}`;
      } else {
        await this.loadSnapshotInDialog(cameraId);
      }

      this.drawDetections(res.objects || []);
      this.displayDetectionSummary(res.objects || []);
    } catch (err) {
      this.app.showToast(`Detection error: ${err.message}`, 'error');
    } finally {
      this.hideLoading();
    }
  }

  drawDetections(objects, frameWidth = 0, frameHeight = 0) {
    const img = this.dialogImg;
    const canvas = this.dialogCanvas;
    if (!canvas) return;

    const targetWidth = frameWidth > 0 ? frameWidth : img?.naturalWidth || 0;
    const targetHeight = frameHeight > 0 ? frameHeight : img?.naturalHeight || 0;
    if (targetWidth === 0 || targetHeight === 0) return;

    // Match canvas coordinate size to the active frame dimensions
    canvas.width = targetWidth;
    canvas.height = targetHeight;

    const ctx = canvas.getContext('2d');
    ctx.clearRect(0, 0, canvas.width, canvas.height);

    if (!objects || objects.length === 0) return;

    objects.forEach((obj) => {
      const [x1, y1, x2, y2] = Array.isArray(obj.bbox)
        ? obj.bbox
        : [obj.x1, obj.y1, obj.x2, obj.y2];
      const x = x1;
      const y = y1;
      const width = x2 - x1;
      const height = y2 - y1;
      const classLabel = obj.label ?? obj.class ?? 'object';

      // Box styling
      ctx.strokeStyle = '#22c55e'; // Vibrant green
      ctx.lineWidth = Math.max(3, Math.round(canvas.width / 400));
      ctx.strokeRect(x, y, width, height);

      // Label background & text
      const confidencePercent = Math.round(obj.confidence * 100);
      const label = `${classLabel} ${confidencePercent}%`;

      const fontSize = Math.max(14, Math.round(canvas.width / 50));
      ctx.font = `bold ${fontSize}px sans-serif`;
      const textMetrics = ctx.measureText(label);
      const padding = 6;
      const bgWidth = textMetrics.width + padding * 2;
      const bgHeight = fontSize + padding * 1.5;

      ctx.fillStyle = 'rgba(22, 163, 74, 0.9)';
      ctx.fillRect(x, Math.max(0, y - bgHeight), bgWidth, bgHeight);

      ctx.fillStyle = '#ffffff';
      ctx.fillText(label, x + padding, Math.max(fontSize, y - padding));
    });
  }

  displayDetectionSummary(objects) {
    this.resultsBar.classList.remove('hidden');
    if (!objects || objects.length === 0) {
      this.resultsSummary.textContent = 'No target objects detected above confidence threshold.';
      return;
    }

    const counts = {};
    objects.forEach((o) => {
      const cls = o.label ?? o.class ?? 'object';
      counts[cls] = (counts[cls] || 0) + 1;
    });

    const summaryParts = Object.entries(counts).map(([cls, count]) => `${count} ${cls}${count > 1 ? 's' : ''}`);
    this.resultsSummary.textContent = summaryParts.join(', ');
  }

  clearCanvas() {
    const ctx = this.dialogCanvas?.getContext('2d');
    if (ctx) {
      ctx.clearRect(0, 0, this.dialogCanvas.width, this.dialogCanvas.height);
    }
  }

  showLoading(text = 'Loading...') {
    this.loadingText.textContent = text;
    this.loadingOverlay.classList.remove('hidden');
  }

  hideLoading() {
    this.loadingOverlay.classList.add('hidden');
  }

  confirmDeleteCamera(cam) {
    this.app.confirmAction(
      'Delete Camera',
      `Are you sure you want to remove "${cam.name}" (${cam.address || cam.uri})?`,
      async () => {
        try {
          this.stopCardLive(cam.id);
          this.cardStates.delete(Number(cam.id));
          await api.deleteCamera(cam.id);
          this.app.showToast('Camera deleted successfully', 'success');
          await this.loadCameras();
        } catch (err) {
          this.app.showToast(`Delete failed: ${err.message}`, 'error');
        }
      }
    );
  }

  escapeHtml(str) {
    if (!str) return '';
    return str.replace(/[&<>'"]/g, tag => ({
      '&': '&amp;',
      '<': '&lt;',
      '>': '&gt;',
      "'": '&#39;',
      '"': '&quot;',
    }[tag] || tag));
  }
}
