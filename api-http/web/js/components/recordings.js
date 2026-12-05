import { api } from '../api.js';
import {
  buildRecordingQueryTimestamp,
  toLocalDateKey,
  toLocalTimeString,
} from '../event-helpers.js';
import { FullscreenViewerController } from '../live-stream.js';
import {
  MAX_CLIP_SECONDS,
  RecordingTimeline,
  clampClipRangeToSegment,
  findSegmentAtTime,
  formatClipDuration,
  formatLocalTimeHMS,
  getLocalDayBounds,
  parseDayTimeHMS,
  shiftLocalDateKey,
} from '../recording-timeline.js';
import {
  RecordingPlayer,
  formatActiveIntervalLabel,
  resolveEventPlaybackTarget,
} from '../recording-player.js';
import {
  dockElementToSlot,
  formatRecordingFullscreenMeta,
  mapPlayerStateToFullscreenLiveState,
  restoreDockedElement,
} from '../recording-fullscreen.js';

/**
 * Pure coordination helper for the `#events` -> `#recordings` deep-link flow:
 * selects camera & local date, loads the day timeline once, seeks to
 * `event_timestamp - 5s` clamped to the matching segment start, and starts playback.
 */
export async function executeEventDeepLink(deps, ev) {
  if (!ev) return { matched: false };

  await deps.ensureCamerasLoaded();

  if (ev.camera_id !== undefined && ev.camera_id !== null) {
    deps.selectCamera(ev.camera_id);
  }

  const dateKey = toLocalDateKey(ev.timestamp);
  if (dateKey) {
    deps.selectDate(dateKey);
  }

  const timeVal = toLocalTimeString(ev.timestamp);
  if (timeVal) {
    deps.setTimeInput(timeVal);
  }

  const segments = (await deps.loadTimeline()) || [];
  const target = resolveEventPlaybackTarget(segments, ev.timestamp, 5);
  if (!target) {
    deps.setFeedback('No recording segment covers this event timestamp.', 'warning');
    return { matched: false };
  }

  deps.setPlayhead(target.targetMs);
  deps.setFeedback(
    `Playing from ${formatLocalTimeHMS(target.targetMs)} (event at ${formatLocalTimeHMS(target.eventMs)})`,
    'info',
  );
  await deps.seekAndPlay(target.targetMs, target.segment);
  return {
    matched: true,
    targetMs: target.targetMs,
    segment: target.segment,
  };
}

export class RecordingsComponent {
  constructor(app) {
    this.app = app;
    this.cameras = [];
    this.segments = [];
    this.requestSeq = 0;
    this.timelineAbortController = null;
    this.clipDownloadAbortController = null;
    this.clipMode = false;
    this.clipDownloading = false;

    this.cameraSelect = document.getElementById('recording-camera-select');
    this.dateInput = document.getElementById('recording-date-input');
    this.prevDayBtn = document.getElementById('recording-prev-day-btn');
    this.nextDayBtn = document.getElementById('recording-next-day-btn');
    this.todayBtn = document.getElementById('recording-today-btn');
    this.refreshBtn = document.getElementById('refresh-timeline-btn');
    this.retryBtn = document.getElementById('recording-timeline-retry-btn');

    this.timelineContainer = document.getElementById('recording-timeline-container');
    this.timelineLoadingEl = document.getElementById('recording-timeline-loading');
    this.timelineErrorEl = document.getElementById('recording-timeline-error');
    this.timelineErrorMsgEl = document.getElementById('recording-timeline-error-msg');
    this.clipModeBtn = document.getElementById('recording-clip-mode-btn');
    this.clipPanelEl = document.getElementById('recording-clip-panel');
    this.clipSegmentLabelEl = document.getElementById('recording-clip-segment-label');
    this.clipStartInput = document.getElementById('recording-clip-start-input');
    this.clipEndInput = document.getElementById('recording-clip-end-input');
    this.clipDurationEl = document.getElementById('recording-clip-duration');
    this.downloadClipBtn = document.getElementById('recording-download-clip-btn');
    this.downloadClipSpinnerEl = document.getElementById('recording-download-clip-spinner');
    this.downloadClipLabelEl = document.getElementById('recording-download-clip-label');
    this.clipFeedbackEl = document.getElementById('recording-clip-feedback');

    this.playerStageEl = document.getElementById('recording-player-stage');
    this.videoEl = document.getElementById('recording-player-video');
    this.playerEmptyEl = document.getElementById('recording-player-empty');
    this.playerLoadingEl = document.getElementById('recording-player-loading');
    this.playerErrorEl = document.getElementById('recording-player-error');
    this.playerErrorMsgEl = document.getElementById('recording-player-error-msg');
    this.playerRetryBtn = document.getElementById('recording-player-retry-btn');
    this.playPauseBtn = document.getElementById('recording-play-pause-btn');
    this.playPauseLabelEl = document.getElementById('recording-play-pause-label');
    this.stopBtn = document.getElementById('recording-stop-btn');
    this.seekBackBtn = document.getElementById('recording-seek-back-btn');
    this.seekFwdBtn = document.getElementById('recording-seek-fwd-btn');
    this.speedSelect = document.getElementById('recording-speed-select');
    this.muteBtn = document.getElementById('recording-mute-btn');
    this.muteLabelEl = document.getElementById('recording-mute-label');
    this.volumeSlider = document.getElementById('recording-volume-slider');
    this.currentTimeEl = document.getElementById('recording-current-time');
    this.intervalBoundsEl = document.getElementById('recording-interval-bounds');
    this.fullscreenBtn = document.getElementById('recording-fullscreen-btn');
    this.fullscreenExitBtn = document.getElementById('recording-fullscreen-exit-btn');
    this.fullscreenCameraTitleEl = document.getElementById('recording-fullscreen-camera-title');
    this.fullscreenDateLabelEl = document.getElementById('recording-fullscreen-date-label');
    this.fullscreenStatusBadgeEl = document.getElementById('recording-fullscreen-status-badge');
    this.fullscreenStatusTextEl = document.getElementById('recording-fullscreen-status-text');
    this.fullscreenTimelineSlotEl = document.getElementById('recording-fullscreen-timeline-slot');
    this.timelineDockRecord = null;
    this.savedScrollPos = null;

    this.fullscreen = new FullscreenViewerController({
      setScrollLock: (locked) => {
        if (typeof document !== 'undefined') {
          document.documentElement.classList.toggle('fullscreen-scroll-locked', locked);
          document.body.classList.toggle('fullscreen-scroll-locked', locked);
        }
      },
      onStateChange: (fsState) => this.applyFullscreenState(fsState),
      onExternalExit: () => {
        this.restoreScrollAfterFullscreen();
      },
    });

    this.timeInput = document.getElementById('recording-time-input');
    this.clipInput = document.getElementById('recording-clip-input');
    this.legacyFilterForm = document.getElementById('recordings-filter-form');
    this.summaryBanner = document.getElementById('recording-summary-container');
    this.tableBody = document.getElementById('recordings-table-body');

    this.totalFilesEl = document.getElementById('summary-total-files');
    this.totalSizeEl = document.getElementById('summary-total-size');
    this.firstBeginEl = document.getElementById('summary-first-begin');
    this.lastEndEl = document.getElementById('summary-last-end');

    this.timeline = new RecordingTimeline(this.timelineContainer, {
      onSeekAttempt: ({ timestampMs, segment }) => {
        this.handleTimelineSeekAttempt(timestampMs, segment);
      },
      onGapClick: () => {},
      onClipChange: (clipRange) => {
        this.syncClipInputsFromRange(clipRange);
      },
      isRotated: () =>
        Boolean(this.fullscreen?.active && this.fullscreen?.mode === 'css' && this.fullscreen?.rotated),
    });

    this.player = new RecordingPlayer({
      videoEl: this.videoEl,
      onStateChange: (playerState) => this.renderPlayerState(playerState),
      onTimeUpdate: ({ timestampMs }) => {
        this.renderPlayerClock(timestampMs);
        if (timestampMs !== null) {
          this.timeline.setPlayhead(timestampMs);
        }
      },
      onWindowEnded: ({ reachedDayEnd }) => {
        if (reachedDayEnd) {
          this.timeline.setFeedback('Reached end of recorded intervals for this day.', 'info');
        }
      },
      onAuthError: () => {
        api.checkMe().catch(() => {});
      },
    });

    this.initEvents();
    this.renderPlayerState(this.player.getState());
  }

  getTodayKey() {
    return toLocalDateKey(new Date());
  }

  initEvents() {
    const todayKey = this.getTodayKey();
    if (this.dateInput) {
      this.dateInput.max = todayKey;
      this.dateInput.value = todayKey;
    }
    this.syncDayNavControls();

    this.cameraSelect?.addEventListener('change', () => {
      this.loadTimeline();
    });

    this.dateInput?.addEventListener('change', () => {
      this.clampDateToToday();
      this.syncDayNavControls();
      this.loadTimeline();
    });

    this.prevDayBtn?.addEventListener('click', () => {
      this.shiftSelectedDay(-1);
    });

    this.nextDayBtn?.addEventListener('click', () => {
      this.shiftSelectedDay(1);
    });

    this.todayBtn?.addEventListener('click', () => {
      if (!this.dateInput) return;
      const today = this.getTodayKey();
      this.dateInput.max = today;
      this.dateInput.value = today;
      this.syncDayNavControls();
      this.loadTimeline();
    });

    this.refreshBtn?.addEventListener('click', () => {
      this.loadTimeline();
    });

    this.retryBtn?.addEventListener('click', () => {
      this.loadTimeline();
    });

    this.legacyFilterForm?.addEventListener('submit', (e) => {
      e.preventDefault();
      this.searchRecordings();
    });

    document.getElementById('query-recordings-btn')?.addEventListener('click', () => {
      this.searchRecordings();
    });

    document.getElementById('query-summary-btn')?.addEventListener('click', () => {
      this.fetchSummary();
    });

    this.playPauseBtn?.addEventListener('click', () => {
      this.player.togglePlay();
    });

    this.stopBtn?.addEventListener('click', () => {
      this.player.stop();
      this.timeline.setPlayhead(null);
    });

    this.seekBackBtn?.addEventListener('click', () => {
      this.player.seekRelative(-10);
    });

    this.seekFwdBtn?.addEventListener('click', () => {
      this.player.seekRelative(10);
    });

    this.speedSelect?.addEventListener('change', (e) => {
      this.player.setPlaybackRate(e.target.value);
    });

    this.muteBtn?.addEventListener('click', () => {
      this.player.toggleMute();
    });

    this.volumeSlider?.addEventListener('input', (e) => {
      this.player.setVolume(e.target.value);
    });

    this.playerRetryBtn?.addEventListener('click', () => {
      this.player.retry();
    });

    this.clipModeBtn?.addEventListener('click', () => {
      this.toggleClipMode();
    });

    this.clipStartInput?.addEventListener('input', () => {
      this.handleClipInputLive('start');
    });
    this.clipEndInput?.addEventListener('input', () => {
      this.handleClipInputLive('end');
    });
    this.clipStartInput?.addEventListener('blur', () => {
      this.commitClipInputs('start');
    });
    this.clipEndInput?.addEventListener('blur', () => {
      this.commitClipInputs('end');
    });
    this.clipStartInput?.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' && !e.isComposing) {
        e.preventDefault();
        this.commitClipInputs('start');
      }
    });
    this.clipEndInput?.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' && !e.isComposing) {
        e.preventDefault();
        this.commitClipInputs('end');
      }
    });

    this.downloadClipBtn?.addEventListener('click', () => {
      this.downloadClip();
    });

    this.fullscreenBtn?.addEventListener('click', () => {
      this.enterFullscreen();
    });

    this.fullscreenExitBtn?.addEventListener('click', (e) => {
      e.stopPropagation();
      this.exitFullscreen();
    });

    const beginScrub = () => {
      if (this.fullscreen.active) {
        this.fullscreen.setScrubbing(true);
      }
    };
    const endScrub = () => {
      if (this.fullscreen.scrubbing) {
        this.fullscreen.setScrubbing(false);
        this.fullscreen.notifyHudInteraction();
      }
    };

    this.timelineContainer?.addEventListener('pointerdown', beginScrub);
    this.volumeSlider?.addEventListener('pointerdown', beginScrub);

    ['pointerdown', 'pointermove', 'focusin', 'keydown'].forEach((evt) => {
      this.playerStageEl?.addEventListener(evt, (e) => {
        if (!this.fullscreen.active) return;
        if (evt === 'keydown' && e.key === 'Escape' && this.fullscreen.mode === 'css') {
          e.preventDefault();
          e.stopPropagation();
          this.exitFullscreen();
          return;
        }
        if (
          evt === 'keydown' &&
          e.key === ' ' &&
          (e.target === this.playerStageEl || e.target === this.videoEl)
        ) {
          e.preventDefault();
          this.player.togglePlay();
        }
        this.fullscreen.notifyHudInteraction();
      });
    });

    if (typeof document !== 'undefined') {
      document.addEventListener('fullscreenchange', () => {
        this.fullscreen.handleFullscreenChange();
      });
      document.addEventListener('keydown', (e) => {
        if (e.key === 'Escape' && this.fullscreen.active && this.fullscreen.mode === 'css') {
          e.preventDefault();
          e.stopPropagation();
          this.exitFullscreen();
        }
      });
    }
    if (typeof window !== 'undefined') {
      window.addEventListener('pointerup', endScrub);
      window.addEventListener('pointercancel', endScrub);
      window.addEventListener('resize', () => this.fullscreen.handleViewportResize());
      window.addEventListener('orientationchange', () => this.fullscreen.handleViewportResize());
    }
  }

  clampDateToToday() {
    if (!this.dateInput) return;
    const today = this.getTodayKey();
    this.dateInput.max = today;
    if (!this.dateInput.value || this.dateInput.value > today) {
      this.dateInput.value = today;
    }
  }

  syncDayNavControls() {
    if (!this.dateInput) return;
    const today = this.getTodayKey();
    this.dateInput.max = today;
    const selected = this.dateInput.value || today;
    const isTodayOrLater = selected >= today;
    if (this.nextDayBtn) {
      this.nextDayBtn.disabled = isTodayOrLater;
    }
    if (this.todayBtn) {
      this.todayBtn.disabled = selected === today;
    }
  }

  shiftSelectedDay(deltaDays) {
    if (!this.dateInput) return;
    const current = this.dateInput.value || this.getTodayKey();
    const shifted = shiftLocalDateKey(current, deltaDays);
    if (!shifted) return;
    const today = this.getTodayKey();
    this.dateInput.max = today;
    this.dateInput.value = shifted > today ? today : shifted;
    this.syncDayNavControls();
    this.loadTimeline();
  }

  async ensureCamerasLoaded(cameras = null) {
    if (!cameras || cameras.length === 0) {
      this.cameras = await api.getCameras();
    } else {
      this.cameras = cameras;
    }

    this.populateCameraSelect();
    this.syncDayNavControls();
  }

  async load(cameras = null) {
    try {
      await this.ensureCamerasLoaded(cameras);
      if (this.cameraSelect?.value) {
        await this.loadTimeline();
      }
    } catch (err) {
      console.error('Failed to load recordings component:', err);
    }
  }

  handleTabLeave() {
    this.abortPendingTimelineRequest();
    this.abortPendingClipDownload();
    this.player.abort();
    if (this.fullscreen.active) {
      this.exitFullscreen({ restoreFocus: false, restoreScroll: false });
    }
  }

  handleAuthReset() {
    this.handleTabLeave();
  }

  abortPendingClipDownload() {
    if (this.clipDownloadAbortController) {
      this.clipDownloadAbortController.abort();
      this.clipDownloadAbortController = null;
    }
    this.setClipDownloading(false);
  }

  toggleClipMode() {
    this.clipMode = !this.clipMode;
    this.clipModeBtn?.setAttribute('aria-pressed', this.clipMode ? 'true' : 'false');
    this.clipModeBtn?.classList.toggle('btn-primary', this.clipMode);
    this.clipModeBtn?.classList.toggle('btn-secondary', !this.clipMode);
    this.clipPanelEl?.classList.toggle('hidden', !this.clipMode);
    this.clearClipFeedback();

    const anchorMs = this.player.getCurrentTimestampMs() ?? this.timeline.playheadMs;
    const range = this.timeline.setClipMode(this.clipMode, anchorMs);
    this.syncClipInputsFromRange(range);
  }

  syncClipInputsFromRange(clipRange) {
    if (!this.clipMode) return;
    this.clearClipInputValidity();

    if (!clipRange) {
      if (this.clipSegmentLabelEl) {
        this.clipSegmentLabelEl.textContent = 'No recording segments available on this day.';
      }
      if (this.clipStartInput) this.clipStartInput.value = '';
      if (this.clipEndInput) this.clipEndInput.value = '';
      if (this.clipDurationEl) {
        this.clipDurationEl.textContent = formatClipDuration(0);
      }
      if (this.downloadClipBtn) {
        this.downloadClipBtn.disabled = true;
      }
      return;
    }

    if (this.clipSegmentLabelEl) {
      this.clipSegmentLabelEl.textContent =
        `Segment ${formatLocalTimeHMS(clipRange.segStartMs)} – ${formatLocalTimeHMS(clipRange.segEndMs)} • Single-segment max ${MAX_CLIP_SECONDS}s`;
    }
    if (this.clipStartInput) {
      this.clipStartInput.value = formatLocalTimeHMS(clipRange.startMs);
    }
    if (this.clipEndInput) {
      this.clipEndInput.value = formatLocalTimeHMS(clipRange.endMs);
    }
    const durationSecs = Math.max(1, Math.round((clipRange.endMs - clipRange.startMs) / 1000));
    if (this.clipDurationEl) {
      this.clipDurationEl.textContent = formatClipDuration(durationSecs);
    }
    if (this.downloadClipBtn) {
      this.downloadClipBtn.disabled = this.clipDownloading;
    }
  }

  clearClipInputValidity() {
    this.clipStartInput?.setAttribute('aria-invalid', 'false');
    this.clipEndInput?.setAttribute('aria-invalid', 'false');
  }

  showClipFeedback(message, tone = 'error') {
    if (!this.clipFeedbackEl) return;
    this.clipFeedbackEl.textContent = message;
    this.clipFeedbackEl.className = `clip-feedback tone-${tone}`;
    if (tone === 'error') {
      this.clipFeedbackEl.setAttribute('role', 'alert');
    } else {
      this.clipFeedbackEl.removeAttribute('role');
    }
  }

  clearClipFeedback() {
    if (!this.clipFeedbackEl) return;
    this.clipFeedbackEl.textContent = '';
    this.clipFeedbackEl.className = 'clip-feedback hidden';
    this.clipFeedbackEl.removeAttribute('role');
  }

  validateManualClipInputs(movedEdge = 'both') {
    if (this.segments.length === 0) {
      return { error: 'No recording segments available on this day.', field: null };
    }
    const startRaw = this.clipStartInput?.value || '';
    const endRaw = this.clipEndInput?.value || '';
    const startMs = parseDayTimeHMS(startRaw, this.timeline.viewStartMs);
    if (startMs === null) {
      return { error: 'Start time must use HH:MM:SS format (00:00:00 – 23:59:59).', field: this.clipStartInput };
    }
    const endMs = parseDayTimeHMS(endRaw, this.timeline.viewStartMs);
    if (endMs === null) {
      return { error: 'End time must use HH:MM:SS format (00:00:00 – 23:59:59).', field: this.clipEndInput };
    }
    if (startMs >= endMs) {
      return {
        error: 'Start time must be earlier than End time.',
        field: movedEdge === 'start' ? this.clipStartInput : this.clipEndInput,
      };
    }
    if (endMs - startMs > MAX_CLIP_SECONDS * 1000) {
      return {
        error: `Clip duration cannot exceed ${MAX_CLIP_SECONDS} seconds (10 minutes).`,
        field: movedEdge === 'start' ? this.clipStartInput : this.clipEndInput,
      };
    }

    const containingSeg = this.segments.find((seg) => {
      const b = Date.parse(seg.begin);
      const e = Date.parse(seg.end);
      return Number.isFinite(b) && Number.isFinite(e) && b <= startMs && endMs <= e;
    });

    if (!containingSeg) {
      const activeSeg = this.timeline.getClipRange()?.segment;
      const hint = activeSeg
        ? ` (${formatLocalTimeHMS(Date.parse(activeSeg.begin))} – ${formatLocalTimeHMS(Date.parse(activeSeg.end))})`
        : '';
      return {
        error: `Clip range must stay within a single continuous recording segment${hint}.`,
        field: movedEdge === 'start' ? this.clipStartInput : this.clipEndInput,
      };
    }

    return {
      range: clampClipRangeToSegment(containingSeg, startMs, endMs, movedEdge, MAX_CLIP_SECONDS),
    };
  }

  handleClipInputLive(movedEdge) {
    this.clearClipInputValidity();
    this.clearClipFeedback();

    const startVal = (this.clipStartInput?.value || '').trim();
    const endVal = (this.clipEndInput?.value || '').trim();
    if (!/^\d{1,2}:\d{2}:\d{2}$/.test(startVal) || !/^\d{1,2}:\d{2}:\d{2}$/.test(endVal)) {
      return;
    }

    const result = this.validateManualClipInputs(movedEdge);
    if (result.range) {
      this.timeline.setClipRange(result.range);
      if (this.clipDurationEl) {
        const secs = Math.max(1, Math.round((result.range.endMs - result.range.startMs) / 1000));
        this.clipDurationEl.textContent = formatClipDuration(secs);
      }
      if (this.clipSegmentLabelEl) {
        this.clipSegmentLabelEl.textContent =
          `Segment ${formatLocalTimeHMS(result.range.segStartMs)} – ${formatLocalTimeHMS(result.range.segEndMs)} • Single-segment max ${MAX_CLIP_SECONDS}s`;
      }
      if (this.downloadClipBtn) {
        this.downloadClipBtn.disabled = this.clipDownloading;
      }
    }
  }

  commitClipInputs(movedEdge) {
    if (!this.clipMode) return null;
    const result = this.validateManualClipInputs(movedEdge);
    if (result.error) {
      this.clearClipInputValidity();
      if (result.field) {
        result.field.setAttribute('aria-invalid', 'true');
      }
      this.showClipFeedback(result.error, 'error');
      return null;
    }

    this.clearClipInputValidity();
    this.clearClipFeedback();
    const updated = this.timeline.setClipRange(result.range);
    this.syncClipInputsFromRange(updated);
    return updated;
  }

  setClipDownloading(isDownloading) {
    this.clipDownloading = Boolean(isDownloading);
    if (this.downloadClipBtn) {
      const hasRange = Boolean(this.timeline.getClipRange());
      this.downloadClipBtn.disabled = this.clipDownloading || !hasRange;
    }
    this.downloadClipSpinnerEl?.classList.toggle('hidden', !this.clipDownloading);
    if (this.downloadClipLabelEl) {
      this.downloadClipLabelEl.textContent = this.clipDownloading
        ? 'Preparing clip...'
        : 'Download Clip';
    }
  }

  async downloadClip() {
    const cameraId = this.cameraSelect?.value;
    if (!cameraId) {
      this.showClipFeedback('Please select a camera first.', 'error');
      return;
    }

    const validated = this.commitClipInputs('both');
    if (!validated) {
      const invalidField =
        this.clipStartInput?.getAttribute('aria-invalid') === 'true'
          ? this.clipStartInput
          : this.clipEndInput;
      invalidField?.focus();
      return;
    }

    this.abortPendingClipDownload();
    const controller = new AbortController();
    this.clipDownloadAbortController = controller;
    this.setClipDownloading(true);
    this.clearClipFeedback();

    try {
      const startIso = new Date(validated.startMs).toISOString();
      const endIso = new Date(validated.endMs).toISOString();
      const { blob, filename } = await api.downloadRecordingClip(cameraId, startIso, endIso, {
        signal: controller.signal,
      });
      if (controller.signal.aborted) return;

      const objectUrl = URL.createObjectURL(blob);
      const link = document.createElement('a');
      link.href = objectUrl;
      link.download = filename;
      document.body.appendChild(link);
      link.click();
      link.remove();
      setTimeout(() => URL.revokeObjectURL(objectUrl), 1000);

      this.showClipFeedback(`Clip downloaded: ${filename}`, 'info');
    } catch (err) {
      if (err?.name === 'AbortError') return;
      this.showClipFeedback(err?.message || 'Failed to download clip.', 'error');
    } finally {
      if (this.clipDownloadAbortController === controller) {
        this.clipDownloadAbortController = null;
        this.setClipDownloading(false);
      }
    }
  }

  abortPendingTimelineRequest() {
    if (this.timelineAbortController) {
      this.timelineAbortController.abort();
      this.timelineAbortController = null;
    }
  }

  async openForEvent(ev) {
    if (!ev) return;
    let abortedOrStale = false;
    try {
      await executeEventDeepLink(
        {
          ensureCamerasLoaded: () => this.ensureCamerasLoaded(this.app.camerasComp?.cameras),
          selectCamera: (cameraId) => {
            if (
              this.cameraSelect &&
              this.cameras.some((c) => String(c.id) === String(cameraId))
            ) {
              this.cameraSelect.value = String(cameraId);
            }
          },
          selectDate: (dateKey) => {
            if (this.dateInput) {
              this.dateInput.value = dateKey;
              this.clampDateToToday();
              this.syncDayNavControls();
            }
          },
          setTimeInput: (timeVal) => {
            if (this.timeInput) {
              this.timeInput.value = timeVal;
            }
          },
          loadTimeline: async () => {
            const loaded = await this.loadTimeline();
            if (!loaded) {
              abortedOrStale = true;
              return [];
            }
            return loaded;
          },
          setPlayhead: (ms) => {
            if (!abortedOrStale) {
              this.timeline.setPlayhead(ms);
            }
          },
          setFeedback: (msg, tone) => {
            if (!abortedOrStale) {
              this.timeline.setFeedback(msg, tone);
            }
          },
          seekAndPlay: async (targetMs, seg) => {
            if (abortedOrStale) return false;
            return await this.player.seekTo(targetMs, seg, { autoplay: true });
          },
        },
        ev,
      );
    } catch (err) {
      console.error('Failed to open recording for event:', err);
    }
  }

  populateCameraSelect() {
    if (!this.cameraSelect) return;
    const currentVal = this.cameraSelect.value;
    this.cameraSelect.innerHTML =
      '<option value="">Select a camera...</option>' +
      this.cameras
        .map(
          (c) =>
            `<option value="${c.id}">${this.escapeHtml(c.name)} (${this.escapeHtml(c.address || c.uri)})</option>`,
        )
        .join('');

    if (currentVal && this.cameras.some((c) => String(c.id) === currentVal)) {
      this.cameraSelect.value = currentVal;
    } else if (this.cameras.length > 0) {
      this.cameraSelect.value = String(this.cameras[0].id);
    }
  }

  async loadTimeline() {
    const cameraId = this.cameraSelect?.value;
    const dateVal = this.dateInput?.value || this.getTodayKey();
    const bounds = getLocalDayBounds(dateVal);
    if (!bounds) return null;

    this.timeline.setViewport(bounds.viewStartMs, bounds.viewEndMs);
    this.hideTimelineError();
    this.abortPendingClipDownload();
    this.player.stop();
    this.player.setCamera(cameraId, []);

    if (!cameraId) {
      this.segments = [];
      this.timeline.setSegments([]);
      this.renderTable([], cameraId, dateVal, 30);
      return [];
    }

    this.abortPendingTimelineRequest();
    const controller = new AbortController();
    this.timelineAbortController = controller;
    const seq = ++this.requestSeq;

    this.timelineLoadingEl?.classList.remove('hidden');

    try {
      const fromIso = new Date(bounds.viewStartMs).toISOString();
      const toIso = new Date(bounds.viewEndMs).toISOString();
      const segments = await api.getRecordingTimeline(cameraId, fromIso, toIso, {
        signal: controller.signal,
      });

      if (seq !== this.requestSeq) return null;
      this.segments = Array.isArray(segments) ? segments : [];
      this.timeline.setSegments(this.segments);
      this.player.setSegments(this.segments);
      this.renderTable(this.segments, cameraId, dateVal, parseInt(this.clipInput?.value, 10) || 30);
      this.fetchSummary(false);
      return this.segments;
    } catch (err) {
      if (err?.name === 'AbortError' || seq !== this.requestSeq) {
        return null;
      }
      console.error('Failed to load recording timeline:', err);
      this.segments = [];
      this.timeline.setSegments([]);
      this.player.setSegments([]);
      this.showTimelineError(err.message || 'Failed to load recording timeline.');
      return null;
    } finally {
      if (seq === this.requestSeq) {
        this.timelineLoadingEl?.classList.add('hidden');
      }
      if (this.timelineAbortController === controller) {
        this.timelineAbortController = null;
      }
    }
  }

  handleTimelineSeekAttempt(timestampMs, segment) {
    if (!segment) return;
    if (this.timeInput) {
      this.timeInput.value = formatLocalTimeHMS(timestampMs);
    }
    this.player.seekTo(timestampMs, segment, { autoplay: true });
  }

  renderPlayerClock(timestampMs) {
    if (!this.currentTimeEl) return;
    this.currentTimeEl.textContent =
      timestampMs !== null && Number.isFinite(timestampMs)
        ? formatLocalTimeHMS(timestampMs)
        : '--:--:--';
  }

  syncVolumeSliderVisual(volume, muted) {
    if (!this.volumeSlider) return;
    const effective = muted ? 0 : volume;
    this.volumeSlider.value = String(effective);
    this.volumeSlider.style.setProperty('--attr-min', this.volumeSlider.min || '0');
    this.volumeSlider.style.setProperty('--attr-max', this.volumeSlider.max || '1');
    this.volumeSlider.style.setProperty('--control-value', String(effective));
    this.volumeSlider.setAttribute(
      'aria-valuetext',
      muted || effective === 0 ? 'Muted' : `${Math.round(effective * 100)}%`,
    );
  }

  renderPlayerState(playerState) {
    if (!playerState) return;
    const hasWindow = Boolean(playerState.activeWindow);
    const isIdle = playerState.state === 'idle';
    const isLoading = playerState.state === 'loading';
    const isPlaying = playerState.state === 'playing';
    const isError = playerState.state === 'error';

    this.playerEmptyEl?.classList.toggle('hidden', hasWindow || isError);
    this.playerLoadingEl?.classList.toggle('hidden', !isLoading);
    this.playerErrorEl?.classList.toggle('hidden', !isError);
    if (isError && this.playerErrorMsgEl) {
      this.playerErrorMsgEl.textContent =
        playerState.errorMessage || 'Failed to play recording window.';
    }

    if (this.playPauseBtn) {
      this.playPauseBtn.disabled = !hasWindow;
      this.playPauseBtn.setAttribute('aria-label', isPlaying ? 'Pause' : 'Play');
    }
    if (this.playPauseLabelEl) {
      this.playPauseLabelEl.textContent = isPlaying ? 'Pause' : 'Play';
    }
    if (this.stopBtn) {
      this.stopBtn.disabled = isIdle;
    }
    if (this.seekBackBtn) {
      this.seekBackBtn.disabled = !hasWindow;
    }
    if (this.seekFwdBtn) {
      this.seekFwdBtn.disabled = !hasWindow;
    }
    if (this.speedSelect) {
      this.speedSelect.value = String(playerState.playbackRate || 1);
    }
    if (this.muteBtn) {
      this.muteBtn.setAttribute('aria-pressed', playerState.muted ? 'true' : 'false');
      this.muteBtn.setAttribute('aria-label', playerState.muted ? 'Unmute audio' : 'Mute audio');
    }
    if (this.muteLabelEl) {
      this.muteLabelEl.textContent = playerState.muted ? 'Unmute' : 'Mute';
    }
    if (this.intervalBoundsEl) {
      this.intervalBoundsEl.textContent = formatActiveIntervalLabel(playerState.activeSegment);
    }
    this.syncVolumeSliderVisual(playerState.volume, playerState.muted);
    if (isIdle) {
      this.renderPlayerClock(null);
    }
    this.syncFullscreenHudMeta(playerState.state);
    this.fullscreen.setLiveState(mapPlayerStateToFullscreenLiveState(playerState.state));
  }

  syncFullscreenHudMeta(playerState = this.player.getState().state) {
    const meta = formatRecordingFullscreenMeta({
      cameras: this.cameras,
      cameraId: this.cameraSelect?.value || '',
      dateKey: this.dateInput?.value || this.getTodayKey(),
      playerState,
    });
    if (this.fullscreenCameraTitleEl) {
      this.fullscreenCameraTitleEl.textContent = meta.cameraName;
    }
    if (this.fullscreenDateLabelEl) {
      this.fullscreenDateLabelEl.textContent = meta.dateLabel;
    }
    if (this.fullscreenStatusBadgeEl && this.fullscreenStatusTextEl) {
      this.fullscreenStatusBadgeEl.className = `camera-live-badge state-${meta.badgeState}`;
      this.fullscreenStatusTextEl.textContent = meta.badgeText;
    }
  }

  applyFullscreenState(fsState) {
    const stage = this.playerStageEl;
    if (!stage) return;

    if (!fsState.active && this.timelineDockRecord) {
      restoreDockedElement(this.timelineDockRecord);
      this.timelineDockRecord = null;
    }

    stage.classList.toggle('is-fullscreen', fsState.active);
    stage.classList.toggle('is-fullscreen-native', fsState.active && fsState.mode === 'native');
    stage.classList.toggle('is-fullscreen-css', fsState.active && fsState.mode === 'css');
    stage.classList.toggle(
      'is-rotated-portrait',
      fsState.active && fsState.mode === 'css' && fsState.rotated,
    );
    stage.classList.toggle('is-hud-hidden', fsState.active && !fsState.hudVisible);
  }

  restoreScrollAfterFullscreen() {
    if (!this.savedScrollPos || typeof window === 'undefined') {
      this.savedScrollPos = null;
      return;
    }
    const pos = this.savedScrollPos;
    this.savedScrollPos = null;
    if (!this.app?.currentTab || this.app.currentTab === 'recordings') {
      window.scrollTo(pos.x, pos.y);
    }
  }

  async enterFullscreen() {
    if (!this.playerStageEl) return;
    if (typeof window !== 'undefined') {
      this.savedScrollPos = { x: window.scrollX || 0, y: window.scrollY || 0 };
    }
    this.timelineDockRecord = dockElementToSlot(
      this.timelineContainer,
      this.fullscreenTimelineSlotEl,
      this.timelineDockRecord,
    );
    const playerState = this.player.getState().state;
    this.syncFullscreenHudMeta(playerState);
    await this.fullscreen.enter({
      element: this.playerStageEl,
      origin: 'recordings',
      liveState: mapPlayerStateToFullscreenLiveState(playerState),
    });
    this.playerStageEl.focus?.({ preventScroll: true });
  }

  async exitFullscreen({ restoreFocus = true, restoreScroll = true } = {}) {
    const { exited } = await this.fullscreen.exit();
    if (!exited) return;
    if (restoreScroll) {
      this.restoreScrollAfterFullscreen();
    } else {
      this.savedScrollPos = null;
    }
    if (restoreFocus && (!this.app?.currentTab || this.app.currentTab === 'recordings')) {
      this.fullscreenBtn?.focus?.({ preventScroll: true });
    }
  }

  showTimelineError(message) {
    if (this.timelineErrorMsgEl) {
      this.timelineErrorMsgEl.textContent = message;
    }
    this.timelineErrorEl?.classList.remove('hidden');
  }

  hideTimelineError() {
    this.timelineErrorEl?.classList.add('hidden');
  }

  async searchRecordings() {
    const cameraId = this.cameraSelect?.value;
    if (!cameraId) {
      this.app.showToast('Please select a camera first', 'warning');
      return;
    }

    const dateVal = this.dateInput?.value || this.getTodayKey();
    const queryDate = buildRecordingQueryTimestamp(dateVal, this.timeInput?.value);
    const clipSeconds = parseInt(this.clipInput?.value, 10) || 30;

    this.tableBody.innerHTML = `
      <tr>
        <td colspan="6" class="text-center text-muted">
          <div style="display:flex; justify-content:center; align-items:center; gap:0.5rem; padding:1.5rem;">
            <div class="spinner" style="width:1.5rem; height:1.5rem;"></div>
            <span>Searching camera recordings...</span>
          </div>
        </td>
      </tr>
    `;

    try {
      const recordings = await api.getRecordingsList(cameraId, queryDate, clipSeconds);
      this.renderTable(recordings, cameraId, queryDate, clipSeconds);
      this.fetchSummary(false);
    } catch (err) {
      console.error('Failed to search recordings:', err);
      this.tableBody.innerHTML = `
        <tr>
          <td colspan="6" class="text-center" style="color:var(--danger); padding:1.5rem;">
            Error querying recordings: ${this.escapeHtml(err.message)}
          </td>
        </tr>
      `;
    }
  }

  async fetchSummary(showToast = true) {
    const cameraId = this.cameraSelect?.value;
    if (!cameraId) {
      if (showToast) this.app.showToast('Please select a camera first', 'warning');
      return;
    }

    try {
      const summary = await api.getRecordingsSummary(cameraId, 7);
      this.renderSummary(summary);
      if (showToast) this.app.showToast('Summary statistics updated', 'info');
    } catch (err) {
      console.error('Failed to fetch recording summary:', err);
      if (showToast) this.app.showToast(`Summary error: ${err.message}`, 'error');
    }
  }

  renderSummary(summary) {
    if (!summary) return;
    this.summaryBanner?.classList.remove('hidden');

    this.totalFilesEl.textContent = summary.total_files ?? 0;
    const size = summary.total_size_mb || 0;
    this.totalSizeEl.textContent =
      size >= 1024 ? `${(size / 1024).toFixed(2)} GB` : `${size.toFixed(1)} MB`;
    this.firstBeginEl.textContent = summary.first_begin ? this.formatDate(summary.first_begin) : 'None';
    this.lastEndEl.textContent = summary.last_end ? this.formatDate(summary.last_end) : 'None';
  }

  renderTable(recordings, cameraId, dateVal, clipSeconds) {
    if (!this.tableBody) return;
    if (!recordings || recordings.length === 0) {
      this.tableBody.innerHTML = `
        <tr>
          <td colspan="6" class="text-center text-muted" style="padding:2rem;">
            No recording segments found for ${this.escapeHtml(dateVal || 'this date')}.
          </td>
        </tr>
      `;
      return;
    }

    this.tableBody.innerHTML = recordings
      .map((rec, idx) => {
        const durationSecs =
          typeof rec.duration_secs === 'number' && rec.duration_secs > 0
            ? rec.duration_secs
            : this.calculateDurationSeconds(rec.begin, rec.end);
        const durationLabel = this.formatDuration(durationSecs);
        const downloadUrl = api.getRecordingDownloadUrl(
          cameraId,
          rec.begin,
          durationSecs || clipSeconds,
        );

        return `
        <tr>
          <td><strong>${this.escapeHtml(rec.name || `File #${idx + 1}`)}</strong></td>
          <td>${this.escapeHtml(this.formatDate(rec.begin))}</td>
          <td>${this.escapeHtml(this.formatDate(rec.end))}</td>
          <td>${durationLabel}</td>
          <td>${rec.size_mb ? `${rec.size_mb.toFixed(1)} MB` : '—'}</td>
          <td>
            <a href="${downloadUrl}" class="btn btn-secondary" style="padding:0.25rem 0.625rem; font-size:0.75rem;" download>
              <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" style="width:0.875rem; height:0.875rem;" aria-hidden="true"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" y1="15" x2="12" y2="3"/></svg>
              <span>Download</span>
            </a>
          </td>
        </tr>
      `;
      })
      .join('');
  }

  calculateDurationSeconds(beginStr, endStr) {
    if (!beginStr || !endStr) return null;
    try {
      const normalize = (s) =>
        typeof s === 'string' && s.includes(' ') && !s.includes('T') ? s.replace(' ', 'T') : s;
      const b = new Date(normalize(beginStr)).getTime();
      const e = new Date(normalize(endStr)).getTime();
      if (Number.isNaN(b) || Number.isNaN(e)) return null;
      return Math.max(1, Math.round((e - b) / 1000));
    } catch (_) {
      return null;
    }
  }

  formatDuration(diffSec) {
    if (diffSec === null || diffSec === undefined) return '—';
    const h = Math.floor(diffSec / 3600);
    const m = Math.floor((diffSec % 3600) / 60);
    const s = diffSec % 60;
    if (h > 0) return `${h}h ${m}m ${s}s`;
    return m > 0 ? `${m}m ${s}s` : `${s}s`;
  }

  formatDate(dateStr) {
    try {
      const d = new Date(dateStr);
      return Number.isNaN(d.getTime()) ? dateStr : d.toLocaleString();
    } catch (_) {
      return dateStr;
    }
  }

  escapeHtml(str) {
    if (!str) return '';
    return str.replace(/[&<>'"]/g, (tag) => ({
      '&': '&amp;',
      '<': '&lt;',
      '>': '&gt;',
      "'": '&#39;',
      '"': '&quot;',
    }[tag] || tag));
  }
}
