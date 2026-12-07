import { api } from '../api.js';
import {
  buildTimelapseDownloadFilename,
  formatTimelapseDuration,
  formatTimelapseFileSize,
  formatTimelapseNextCapture,
  sortTimelapsesNewestFirst,
} from '../timelapse-helpers.js';

const reportSentFormatter = new Intl.DateTimeFormat(undefined, {
  dateStyle: 'medium',
  timeStyle: 'short',
});

export class TimelapsesComponent {
  constructor(app) {
    this.app = app;
    this.timelapses = [];
    this.todayStatus = null;
    this.activeItem = null;
    this.loading = false;
    this.generating = false;
    this.deleting = false;
    this.videoVersionMap = new Map();

    this.refreshBtn = document.getElementById('refresh-timelapses-btn');
    this.generateBtn = document.getElementById('generate-today-timelapse-btn');
    this.generateSpinner = document.getElementById('generate-today-timelapse-spinner');
    this.generateLabel = document.getElementById('generate-today-timelapse-label');

    this.todayEnabledBadge = document.getElementById('timelapse-today-enabled-badge');
    this.todayDateEl = document.getElementById('timelapse-today-date');
    this.todayIntervalEl = document.getElementById('timelapse-today-interval');
    this.todayNextCaptureEl = document.getElementById('timelapse-today-next-capture');
    this.todayTotalFramesEl = document.getElementById('timelapse-today-total-frames');
    this.todayCamerasEl = document.getElementById('timelapse-today-cameras');

    this.gridEl = document.getElementById('timelapses-grid');
    this.emptyEl = document.getElementById('timelapses-empty');

    this.modalDialog = document.getElementById('timelapse-video-dialog');
    this.modalTitle = document.getElementById('timelapse-modal-title');
    this.modalSubtitle = document.getElementById('timelapse-modal-subtitle');
    this.modalCloseBtn = document.getElementById('timelapse-modal-close-btn');
    this.modalFooterCloseBtn = document.getElementById('timelapse-modal-footer-close-btn');
    this.modalVideo = document.getElementById('timelapse-modal-video');
    this.modalError = document.getElementById('timelapse-modal-error');
    this.modalErrorMsg = document.getElementById('timelapse-modal-error-msg');
    this.modalCamerasEl = document.getElementById('timelapse-modal-cameras');
    this.modalFramesEl = document.getElementById('timelapse-modal-frames');
    this.modalDurationEl = document.getElementById('timelapse-modal-duration');
    this.modalSizeEl = document.getElementById('timelapse-modal-size');
    this.modalReportStatusEl = document.getElementById('timelapse-modal-report-status');
    this.modalDownloadLink = document.getElementById('timelapse-modal-download-link');
    this.modalDeleteBtn = document.getElementById('timelapse-modal-delete-btn');

    this.initEvents();
  }

  initEvents() {
    this.refreshBtn?.addEventListener('click', () => this.load());
    this.generateBtn?.addEventListener('click', () => this.generateToday());

    this.modalCloseBtn?.addEventListener('click', () => this.closeVideoModal());
    this.modalFooterCloseBtn?.addEventListener('click', () => this.closeVideoModal());

    this.modalDialog?.addEventListener('close', () => {
      if (this.modalDialog) {
        this.modalDialog.returnValue = '';
      }
      this.resetModalVideo();
      this.activeItem = null;
    });

    this.modalVideo?.addEventListener('error', () => {
      if (!this.modalVideo?.getAttribute('src')) return;
      if (this.modalErrorMsg) {
        this.modalErrorMsg.textContent = 'Unable to load or decode this timelapse MP4.';
      }
      this.modalError?.classList.remove('hidden');
    });

    this.modalVideo?.addEventListener('loadeddata', () => {
      this.modalError?.classList.add('hidden');
    });

    this.modalDeleteBtn?.addEventListener('click', () => {
      if (this.activeItem) {
        this.confirmDelete(this.activeItem);
      }
    });
  }

  async load() {
    if (this.loading) return;
    this.loading = true;
    try {
      const [todayStatus, list] = await Promise.all([
        api.getTodayTimelapseStatus(),
        api.getTimelapses(),
      ]);
      this.todayStatus = todayStatus;
      this.timelapses = sortTimelapsesNewestFirst(list);
      this.renderTodayStatus(this.todayStatus);
      this.renderTimelapses(this.timelapses);
    } catch (err) {
      this.app.showToast(`Failed to load timelapses: ${err.message}`, 'error');
    } finally {
      this.loading = false;
    }
  }

  renderTodayStatus(status) {
    if (!status) return;
    const enabled = Boolean(status.enabled);

    if (this.todayEnabledBadge) {
      this.todayEnabledBadge.textContent = enabled ? 'Enabled' : 'Disabled';
      this.todayEnabledBadge.className = `badge ${enabled ? 'badge-success' : 'badge-muted'}`;
    }
    if (this.todayDateEl) {
      this.todayDateEl.textContent = status.date || '—';
    }
    if (this.todayIntervalEl) {
      this.todayIntervalEl.textContent = `${status.interval_minutes ?? 30}m`;
    }
    if (this.todayNextCaptureEl) {
      this.todayNextCaptureEl.textContent = formatTimelapseNextCapture(
        status.next_capture_at,
        enabled,
      );
    }
    if (this.todayTotalFramesEl) {
      this.todayTotalFramesEl.textContent = String(status.total_frames ?? 0);
    }

    if (!this.todayCamerasEl) return;
    const cameras = Array.isArray(status.cameras) ? status.cameras : [];
    if (cameras.length === 0) {
      this.todayCamerasEl.innerHTML =
        '<p class="text-muted timelapse-today-empty">No cameras configured yet.</p>';
      return;
    }

    this.todayCamerasEl.innerHTML = cameras
      .map((cam) => {
        const camEnabled = cam.timelapse_enabled !== false;
        const badgeClass = camEnabled ? 'badge-success' : 'badge-muted';
        const badgeLabel = camEnabled ? 'Included' : 'Excluded';
        const count = Number(cam.frame_count ?? 0);
        const frameWord = count === 1 ? 'frame' : 'frames';
        return `
          <div class="timelapse-camera-chip ${camEnabled ? '' : 'is-excluded'}">
            <div class="timelapse-camera-chip-top">
              <span class="timelapse-camera-name">${this.app.escapeHtml(cam.camera_name)}</span>
              <span class="badge ${badgeClass}">${badgeLabel}</span>
            </div>
            <div class="timelapse-camera-chip-meta">
              <span class="text-muted">ID #${cam.camera_id}</span>
              <strong>${count} ${frameWord}</strong>
            </div>
          </div>
        `;
      })
      .join('');
  }

  renderTimelapses(items) {
    if (!this.gridEl || !this.emptyEl) return;
    const list = sortTimelapsesNewestFirst(items);

    if (list.length === 0) {
      this.gridEl.innerHTML = '';
      this.emptyEl.classList.remove('hidden');
      return;
    }

    this.emptyEl.classList.add('hidden');
    this.gridEl.innerHTML = list
      .map((item) => {
        const dateStr = this.app.escapeHtml(item.date);
        const camCount = Number(item.camera_count ?? 0);
        const frameCount = Number(item.frame_count ?? 0);
        const camWord = camCount === 1 ? 'camera' : 'cameras';
        const frameWord = frameCount === 1 ? 'frame' : 'frames';
        const durationText = formatTimelapseDuration(item.duration_secs);
        const sizeText = formatTimelapseFileSize(item.file_size_bytes);
        const sentBadge = item.report_sent_at
          ? `<span class="badge badge-success" title="Delivered on ${this.app.escapeHtml(reportSentFormatter.format(new Date(item.report_sent_at)))}">Report Sent</span>`
          : '<span class="badge badge-muted">On-demand</span>';
        const downloadUrl = this.app.escapeHtml(api.getTimelapseDownloadUrl(item.date));
        const downloadName = this.app.escapeHtml(buildTimelapseDownloadFilename(item.date));

        return `
          <article class="timelapse-card" data-date="${dateStr}">
            <div class="timelapse-card-header">
              <div>
                <h2 class="timelapse-card-date">${dateStr}</h2>
                <p class="timelapse-card-summary">${camCount} ${camWord} &bull; ${frameCount} ${frameWord}</p>
              </div>
              ${sentBadge}
            </div>
            <dl class="timelapse-card-stats">
              <div class="timelapse-card-stat">
                <dt>Duration</dt>
                <dd>${durationText}</dd>
              </div>
              <div class="timelapse-card-stat">
                <dt>File Size</dt>
                <dd>${sizeText}</dd>
              </div>
            </dl>
            <div class="timelapse-card-actions">
              <button type="button" class="btn btn-primary btn-sm timelapse-play-btn" data-date="${dateStr}" aria-label="Play timelapse for ${dateStr}">
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><polygon points="5 3 19 12 5 21 5 3"/></svg>
                <span>Play</span>
              </button>
              <a class="btn btn-secondary btn-sm timelapse-download-link" href="${downloadUrl}" download="${downloadName}" aria-label="Download timelapse for ${dateStr}">
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/><polyline points="7 10 12 15 17 10"/><line x1="12" y1="15" x2="12" y2="3"/></svg>
                <span>Download</span>
              </a>
              <button type="button" class="btn btn-danger btn-sm timelapse-delete-btn" data-date="${dateStr}" aria-label="Delete timelapse for ${dateStr}">
                <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><polyline points="3 6 5 6 21 6"/><path d="M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6m3 0V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"/></svg>
                <span>Delete</span>
              </button>
            </div>
          </article>
        `;
      })
      .join('');

    this.gridEl.querySelectorAll('.timelapse-play-btn').forEach((btn) => {
      btn.addEventListener('click', () => {
        const date = btn.getAttribute('data-date');
        const item = this.timelapses.find((t) => t.date === date);
        if (item) this.openVideoModal(item);
      });
    });

    this.gridEl.querySelectorAll('.timelapse-delete-btn').forEach((btn) => {
      btn.addEventListener('click', () => {
        const date = btn.getAttribute('data-date');
        const item = this.timelapses.find((t) => t.date === date);
        if (item) this.confirmDelete(item);
      });
    });
  }

  async generateToday() {
    if (this.generating) return;
    this.setGeneratingState(true);
    try {
      const res = await api.generateTimelapse();
      if (res?.generated && res.timelapse) {
        this.videoVersionMap.set(res.timelapse.date, Date.now());
        this.app.showToast(res.message || `Generated timelapse for ${res.date}`, 'success');
      } else {
        this.app.showToast(res?.message || 'No timelapse frames captured yet today.', 'info');
      }
      await this.load();
    } catch (err) {
      this.app.showToast(`Failed to generate timelapse: ${err.message}`, 'error');
    } finally {
      this.setGeneratingState(false);
    }
  }

  setGeneratingState(active) {
    this.generating = Boolean(active);
    if (this.generateBtn) {
      this.generateBtn.disabled = this.generating;
    }
    if (this.generateSpinner) {
      this.generateSpinner.classList.toggle('hidden', !this.generating);
    }
    if (this.generateLabel) {
      this.generateLabel.textContent = this.generating
        ? 'Generating...'
        : "Generate Today's Timelapse";
    }
  }

  openVideoModal(item) {
    if (!item || !this.modalDialog || !this.modalVideo) return;
    this.activeItem = item;
    const dateStr = item.date;
    const cacheBust = this.videoVersionMap.get(dateStr) || Date.now();
    const videoUrl = api.getTimelapseVideoUrl(dateStr, { cacheBust });
    const downloadUrl = api.getTimelapseDownloadUrl(dateStr);

    if (this.modalTitle) {
      this.modalTitle.textContent = `Daily Timelapse — ${dateStr}`;
    }
    if (this.modalSubtitle) {
      this.modalSubtitle.textContent = `${item.camera_count} cameras • ${item.frame_count} frames`;
    }
    if (this.modalCamerasEl) {
      this.modalCamerasEl.textContent = String(item.camera_count ?? 0);
    }
    if (this.modalFramesEl) {
      this.modalFramesEl.textContent = String(item.frame_count ?? 0);
    }
    if (this.modalDurationEl) {
      this.modalDurationEl.textContent = formatTimelapseDuration(item.duration_secs);
    }
    if (this.modalSizeEl) {
      this.modalSizeEl.textContent = formatTimelapseFileSize(item.file_size_bytes);
    }
    if (this.modalReportStatusEl) {
      this.modalReportStatusEl.textContent = item.report_sent_at
        ? `Sent (${reportSentFormatter.format(new Date(item.report_sent_at))})`
        : 'On-demand / Pending';
    }
    if (this.modalDownloadLink) {
      this.modalDownloadLink.href = downloadUrl;
      this.modalDownloadLink.download = buildTimelapseDownloadFilename(dateStr);
    }

    this.modalError?.classList.add('hidden');
    this.modalVideo.src = videoUrl;
    this.modalVideo.load();

    if (!this.modalDialog.open) {
      this.modalDialog.showModal();
    }
    this.modalVideo.play?.().catch(() => {});
  }

  closeVideoModal() {
    if (this.modalDialog?.open) {
      this.modalDialog.close();
    } else {
      this.resetModalVideo();
      this.activeItem = null;
    }
  }

  resetModalVideo() {
    if (!this.modalVideo) return;
    try {
      this.modalVideo.pause();
    } catch (_) {}
    this.modalVideo.removeAttribute('src');
    this.modalVideo.src = '';
    try {
      this.modalVideo.load();
    } catch (_) {}
    this.modalError?.classList.add('hidden');
  }

  confirmDelete(item) {
    if (!item) return;
    this.app.confirmAction(
      'Delete Daily Timelapse',
      `Delete the stored timelapse MP4 for ${item.date}? Any daily report delivery record will be preserved.`,
      async () => {
        await this.deleteByDate(item.date);
      },
    );
  }

  async deleteByDate(dateStr) {
    if (this.deleting) return;
    this.deleting = true;
    try {
      await api.deleteTimelapse(dateStr);
      if (this.activeItem?.date === dateStr) {
        this.closeVideoModal();
      }
      this.timelapses = this.timelapses.filter((t) => t.date !== dateStr);
      this.renderTimelapses(this.timelapses);
      this.app.showToast(`Deleted timelapse for ${dateStr}`, 'success');
    } catch (err) {
      this.app.showToast(`Failed to delete timelapse: ${err.message}`, 'error');
    } finally {
      this.deleting = false;
    }
  }

  handleTabLeave() {
    this.closeVideoModal();
  }

  handleAuthReset() {
    this.closeVideoModal();
    this.timelapses = [];
    this.todayStatus = null;
  }
}
