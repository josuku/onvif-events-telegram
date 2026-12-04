import { api } from '../api.js';
import {
  RecordingSummaryCache,
  computeSummaryLookbackDays,
  extractObjectBbox,
  isEventWithinRecordingSummary,
} from '../event-helpers.js';
import { FullscreenViewerController } from '../live-stream.js';
import { bindHorizontalSwipe, getAdjacentNavigation } from '../modal-nav.js';

const EVENT_TYPE_LABELS = {
  motion: 'Motion',
  tamper: 'Tamper',
  manual_detection: 'Manual Detection',
};

const FALLBACK_OBJECT_CLASSES = [
  'person', 'bicycle', 'car', 'motorcycle', 'bus', 'train', 'truck',
  'bird', 'cat', 'dog',
];

const dateFormatter = new Intl.DateTimeFormat(undefined, {
  dateStyle: 'medium',
  timeStyle: 'medium',
});

export class EventsComponent {
  constructor(app) {
    this.app = app;
    this.currentPage = 1;
    this.limit = 24;
    this.totalPages = 0;
    this.total = 0;
    this.currentEvents = [];
    this.activeEvent = null;
    this.modalRequestSeq = 0;
    this.loading = false;
    this.activeFilters = {};
    this.camerasLoaded = false;
    this.objectClassesLoaded = false;
    this.deleting = false;
    this.showDetailBoxes = false;
    this.recordingSummaryCache = new RecordingSummaryCache();
    this.detailFullscreen = new FullscreenViewerController({
      setScrollLock: (locked) => {
        if (typeof document !== 'undefined') {
          document.documentElement.classList.toggle('fullscreen-scroll-locked', locked);
          document.body.classList.toggle('fullscreen-scroll-locked', locked);
        }
      },
      onStateChange: (fsState) => this.applyDetailFullscreenState(fsState),
    });

    this.gridEl = document.getElementById('events-grid');
    this.emptyEl = document.getElementById('events-empty');
    this.emptyTitleEl = document.getElementById('events-empty-title');
    this.emptySubtitleEl = document.getElementById('events-empty-subtitle');
    this.paginationEl = document.getElementById('events-pagination');
    this.pageInfoEl = document.getElementById('events-page-info');
    this.prevBtn = document.getElementById('events-prev-btn');
    this.nextBtn = document.getElementById('events-next-btn');
    this.refreshBtn = document.getElementById('refresh-events-btn');
    this.purgeBtn = document.getElementById('purge-events-btn');
    this.storageUsageEl = document.getElementById('events-storage-usage-text');
    this.storageCountsEl = document.getElementById('events-storage-counts');
    this.retentionSummaryEl = document.getElementById('events-retention-summary');
    this.storageProgressBarEl = document.getElementById('events-storage-progressbar');
    this.storageProgressFillEl = document.getElementById('events-storage-progress-fill');

    this.filterForm = document.getElementById('events-filter-form');
    this.fromDateInput = document.getElementById('events-from-date');
    this.fromTimeInput = document.getElementById('events-from-time');
    this.toDateInput = document.getElementById('events-to-date');
    this.toTimeInput = document.getElementById('events-to-time');
    this.cameraSelect = document.getElementById('events-camera-select');
    this.typeSelect = document.getElementById('events-type-select');
    this.objectSelect = document.getElementById('events-object-select');
    this.applyBtn = document.getElementById('events-apply-filters-btn');
    this.clearBtn = document.getElementById('events-clear-filters-btn');

    this.detailDialog = document.getElementById('event-detail-dialog');
    this.detailViewport = document.getElementById('event-detail-viewport');
    this.detailTitle = document.getElementById('event-detail-title');
    this.detailSubtitle = document.getElementById('event-detail-subtitle');
    this.detailImg = document.getElementById('event-detail-img');
    this.detailCanvas = document.getElementById('event-detail-canvas');
    this.detailImgPlaceholder = document.getElementById('event-detail-img-placeholder');
    this.detailPrevBtn = document.getElementById('event-detail-prev-btn');
    this.detailNextBtn = document.getElementById('event-detail-next-btn');
    this.detailFullscreenTitle = document.getElementById('event-detail-fullscreen-title');
    this.detailFullscreenExitBtn = document.getElementById('event-detail-fullscreen-exit-btn');
    this.detailFullscreenBoxesBtn = document.getElementById('event-detail-fullscreen-boxes-btn');
    this.detailFullscreenBoxesLabel = document.getElementById('event-detail-fullscreen-boxes-label');
    this.detailCamera = document.getElementById('event-detail-camera');
    this.detailType = document.getElementById('event-detail-type');
    this.detailTimestamp = document.getElementById('event-detail-timestamp');
    this.detailSize = document.getElementById('event-detail-size');
    this.detailObjects = document.getElementById('event-detail-objects');
    this.detailRecordingStatus = document.getElementById('event-detail-recording-status');
    this.detailDeleteBtn = document.getElementById('event-detail-delete-btn');
    this.detailToggleBoxesBtn = document.getElementById('event-detail-toggle-boxes-btn');
    this.detailToggleBoxesLabel = document.getElementById('event-detail-toggle-boxes-label');
    this.detailFullscreenBtn = document.getElementById('event-detail-fullscreen-btn');
    this.detailGoRecordingBtn = document.getElementById('event-detail-go-recording-btn');
    this.detailCloseBtn = document.getElementById('event-detail-close-btn');
    this.detailFooterCloseBtn = document.getElementById('event-detail-footer-close-btn');

    this.populateObjectClassSelect();
    this.initEvents();
  }

  initEvents() {
    this.refreshBtn?.addEventListener('click', () => {
      this.recordingSummaryCache.clear();
      this.load(this.currentPage);
    });

    this.purgeBtn?.addEventListener('click', () => {
      this.app.confirmAction(
        'Run Retention Cleanup',
        'Apply the active retention policy (max storage / max age) now to purge oldest expired events or snapshots?',
        async () => {
          await this.runManualPurge();
        }
      );
    });

    this.prevBtn?.addEventListener('click', () => {
      if (this.currentPage > 1 && !this.loading) {
        this.load(this.currentPage - 1);
      }
    });

    this.nextBtn?.addEventListener('click', () => {
      if (this.currentPage < this.totalPages && !this.loading) {
        this.load(this.currentPage + 1);
      }
    });

    for (const [dateEl, timeEl] of [
      [this.fromDateInput, this.fromTimeInput],
      [this.toDateInput, this.toTimeInput],
    ]) {
      dateEl?.addEventListener('input', () => dateEl.setCustomValidity(''));
      timeEl?.addEventListener('input', () => dateEl?.setCustomValidity(''));
    }

    this.filterForm?.addEventListener('submit', (e) => {
      e.preventDefault();
      if (!this.validateFilterDates()) return;
      this.activeFilters = this.readFiltersFromForm();
      this.currentPage = 1;
      this.load(1);
    });

    this.clearBtn?.addEventListener('click', () => {
      this.filterForm?.reset();
      this.clearValidation();
      this.activeFilters = {};
      this.currentPage = 1;
      this.load(1);
    });

    this.detailCloseBtn?.addEventListener('click', () => {
      this.detailDialog?.close();
    });

    this.detailFooterCloseBtn?.addEventListener('click', () => {
      this.detailDialog?.close();
    });

    this.detailDeleteBtn?.addEventListener('click', () => {
      this.confirmDeleteActiveEvent();
    });

    this.detailToggleBoxesBtn?.addEventListener('click', () => {
      this.toggleDetailBoxes();
    });

    this.detailFullscreenBtn?.addEventListener('click', () => {
      this.enterDetailFullscreen();
    });

    this.detailFullscreenExitBtn?.addEventListener('click', (e) => {
      e.stopPropagation();
      this.exitDetailFullscreen();
    });

    this.detailFullscreenBoxesBtn?.addEventListener('click', (e) => {
      e.stopPropagation();
      this.toggleDetailBoxes();
      this.detailFullscreen.notifyHudInteraction();
    });

    this.detailPrevBtn?.addEventListener('click', (e) => {
      e.stopPropagation();
      this.navigateEvent(-1);
    });

    this.detailNextBtn?.addEventListener('click', (e) => {
      e.stopPropagation();
      this.navigateEvent(1);
    });

    this.detailSwipeGuard = bindHorizontalSwipe(this.detailViewport, {
      onPrev: () => this.navigateEvent(-1),
      onNext: () => this.navigateEvent(1),
      isEnabled: () => Boolean(this.detailDialog?.open),
    });

    this.detailImg?.addEventListener('click', () => {
      if (this.detailSwipeGuard?.consumeRecentSwipe()) return;
      if (!this.activeEvent?.has_snapshot || this.detailFullscreen.active) return;
      this.enterDetailFullscreen();
    });

    ['pointerdown', 'pointermove', 'focusin', 'keydown'].forEach((evt) => {
      this.detailViewport?.addEventListener(evt, (e) => {
        if (evt === 'keydown' && this.detailDialog?.open) {
          if (e.key === 'ArrowLeft') {
            e.preventDefault();
            this.navigateEvent(-1);
            return;
          }
          if (e.key === 'ArrowRight') {
            e.preventDefault();
            this.navigateEvent(1);
            return;
          }
        }
        if (!this.detailFullscreen.active) return;
        if (evt === 'keydown' && e.key === 'Escape' && this.detailFullscreen.mode === 'css') {
          e.preventDefault();
          e.stopPropagation();
          this.exitDetailFullscreen();
          return;
        }
        this.detailFullscreen.notifyHudInteraction();
      });
    });

    this.detailDialog?.addEventListener('keydown', (e) => {
      if (!this.detailDialog.open || this.detailFullscreen.active) return;
      if (e.key === 'ArrowLeft') {
        e.preventDefault();
        this.navigateEvent(-1);
      } else if (e.key === 'ArrowRight') {
        e.preventDefault();
        this.navigateEvent(1);
      }
    });

    this.detailDialog?.addEventListener('cancel', (e) => {
      if (this.detailFullscreen.active && this.detailFullscreen.mode === 'css') {
        e.preventDefault();
        this.exitDetailFullscreen();
      }
    });

    if (typeof document !== 'undefined') {
      document.addEventListener('fullscreenchange', () => {
        this.detailFullscreen.handleFullscreenChange();
      });
    }
    if (typeof window !== 'undefined') {
      window.addEventListener('resize', () => this.detailFullscreen.handleViewportResize());
      window.addEventListener('orientationchange', () => this.detailFullscreen.handleViewportResize());
    }

    this.detailGoRecordingBtn?.addEventListener('click', () => {
      this.goToRecordingForActiveEvent();
    });

    this.detailDialog?.addEventListener('close', () => {
      if (this.detailFullscreen.active) {
        this.detailFullscreen.exit();
      }
      this.modalRequestSeq += 1;
      this.activeEvent = null;
      this.showDetailBoxes = false;
      this.syncDetailBoxesToggle();
      this.syncDetailNavButtons();
      this.detailFullscreenBtn?.classList.add('hidden');
      this.clearDetailCanvas();
      this.detailDialog.returnValue = '';
      if (this.detailImg) {
        this.detailImg.onload = null;
        this.detailImg.onerror = null;
        this.detailImg.removeAttribute('src');
        this.detailImg.classList.add('hidden');
        this.detailImg.classList.remove('is-clickable');
      }
      this.detailImgPlaceholder?.classList.add('hidden');
    });

    if (
      this.detailDialog &&
      typeof HTMLDialogElement !== 'undefined' &&
      !('closedBy' in HTMLDialogElement.prototype)
    ) {
      const outside = (e, dialog) => {
        const r = dialog.getBoundingClientRect();
        return e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom;
      };
      let pressedOutside = false;
      this.detailDialog.addEventListener('pointerdown', (e) => {
        pressedOutside = outside(e, this.detailDialog);
      });
      this.detailDialog.addEventListener('pointerup', (e) => {
        if (pressedOutside && outside(e, this.detailDialog)) {
          this.detailDialog.close();
        }
      });
    }
  }

  populateObjectClassSelect(classes = FALLBACK_OBJECT_CLASSES) {
    if (!this.objectSelect) return;
    const currentValue = this.objectSelect.value;
    const options = [this.createOption('', 'All objects')];
    for (const cls of classes) {
      options.push(this.createOption(cls, cls.replace(/-/g, ' ')));
    }
    this.objectSelect.replaceChildren(...options);
    if (currentValue && classes.includes(currentValue)) {
      this.objectSelect.value = currentValue;
    }
  }

  async refreshObjectClassOptions() {
    if (!this.objectSelect) return;
    let classes = FALLBACK_OBJECT_CLASSES;
    try {
      const types = await api.getDetectorTypes();
      if (Array.isArray(types) && types.length > 0) {
        const normalized = types
          .map((t) => (typeof t === 'string' ? t : t?.type || ''))
          .filter(Boolean);
        if (normalized.length > 0) {
          classes = normalized;
        }
      }
      this.objectClassesLoaded = true;
    } catch (err) {
      console.warn('Failed to load detector object classes, using fallback list:', err);
    }
    this.populateObjectClassSelect(classes);
  }

  createOption(value, label) {
    const opt = document.createElement('option');
    opt.value = value;
    opt.textContent = label;
    return opt;
  }

  async refreshCameraOptions() {
    if (!this.cameraSelect) return;
    try {
      const cameras = await api.getCameras();
      const currentValue = this.cameraSelect.value;
      const options = [this.createOption('', 'All cameras')];
      for (const cam of cameras) {
        options.push(this.createOption(String(cam.id), cam.name));
      }
      this.cameraSelect.replaceChildren(...options);
      if (currentValue && cameras.some((cam) => String(cam.id) === currentValue)) {
        this.cameraSelect.value = currentValue;
      }
      this.camerasLoaded = true;
    } catch (err) {
      console.error('Failed to load cameras for event filter:', err);
    }
  }

  clearValidation() {
    this.fromDateInput?.setCustomValidity('');
    this.toDateInput?.setCustomValidity('');
  }

  validateFilterDates() {
    this.clearValidation();
    for (const [dateEl, timeEl] of [
      [this.fromDateInput, this.fromTimeInput],
      [this.toDateInput, this.toTimeInput],
    ]) {
      if (timeEl?.value && !dateEl?.value) {
        dateEl?.setCustomValidity('Select a date when specifying a time.');
        dateEl?.reportValidity();
        dateEl?.focus();
        return false;
      }
    }
    return true;
  }

  localDateTimeToUtcIso(dateStr, timeStr, isEndBoundary) {
    if (!dateStr) return null;
    const dateParts = dateStr.split('-').map(Number);
    if (dateParts.length !== 3 || dateParts.some(Number.isNaN)) return null;
    const [year, month, day] = dateParts;

    let hours = isEndBoundary ? 23 : 0;
    let minutes = isEndBoundary ? 59 : 0;
    let seconds = isEndBoundary ? 59 : 0;
    let ms = isEndBoundary ? 999 : 0;

    if (timeStr) {
      const timeParts = timeStr.split(':').map(Number);
      if (timeParts.length >= 2 && !timeParts.some(Number.isNaN)) {
        hours = timeParts[0];
        minutes = timeParts[1];
        if (timeParts.length >= 3) {
          seconds = timeParts[2];
        } else {
          seconds = isEndBoundary ? 59 : 0;
        }
        ms = isEndBoundary ? 999 : 0;
      }
    }

    const localDate = new Date(year, month - 1, day, hours, minutes, seconds, ms);
    if (Number.isNaN(localDate.getTime())) return null;
    const iso = localDate.toISOString();
    return isEndBoundary ? iso.replace(/\.999Z$/, '.999999Z') : iso;
  }

  readFiltersFromForm() {
    const filters = {};
    const fromIso = this.localDateTimeToUtcIso(
      this.fromDateInput?.value || '',
      this.fromTimeInput?.value || '',
      false
    );
    const toIso = this.localDateTimeToUtcIso(
      this.toDateInput?.value || '',
      this.toTimeInput?.value || '',
      true
    );
    if (fromIso) filters.from = fromIso;
    if (toIso) filters.to = toIso;
    if (this.cameraSelect?.value) filters.camera_id = this.cameraSelect.value;
    if (this.typeSelect?.value) filters.event_type = this.typeSelect.value;
    if (this.objectSelect?.value) filters.object_class = this.objectSelect.value;
    return filters;
  }

  hasActiveFilters() {
    return Object.keys(this.activeFilters).length > 0;
  }

  async load(page = this.currentPage) {
    if (this.loading) return;
    this.loading = true;
    if (this.refreshBtn) this.refreshBtn.disabled = true;
    if (this.purgeBtn) this.purgeBtn.disabled = true;
    if (this.applyBtn) this.applyBtn.disabled = true;

    try {
      const cameraTask = !this.camerasLoaded ? this.refreshCameraOptions() : Promise.resolve();
      const classesTask = !this.objectClassesLoaded
        ? this.refreshObjectClassOptions()
        : Promise.resolve();
      const [data, stats] = await Promise.all([
        api.getEvents(page, this.limit, this.activeFilters),
        api.getEventStats().catch((err) => {
          console.warn('Failed to load event stats:', err);
          return null;
        }),
        cameraTask,
        classesTask,
      ]);
      this.currentPage = data.page || 1;
      this.totalPages = data.total_pages || 0;
      this.total = data.total || 0;
      this.currentEvents = data.events || [];
      if (stats) {
        this.renderStats(stats);
      }
      this.render(this.currentEvents);
    } catch (err) {
      console.error('Failed to load events:', err);
      this.app.showToast(`Error loading events: ${err.message}`, 'error');
    } finally {
      this.loading = false;
      if (this.refreshBtn) this.refreshBtn.disabled = false;
      if (this.purgeBtn) this.purgeBtn.disabled = false;
      if (this.applyBtn) this.applyBtn.disabled = false;
    }
  }

  async runManualPurge() {
    if (this.purgeBtn) this.purgeBtn.disabled = true;
    try {
      const res = await api.purgeEvents(false);
      const freed = this.formatBytes(res.freed_bytes || 0);
      this.app.showToast(
        `Cleanup complete: ${res.deleted_events} events, ${res.deleted_snapshots} snapshots removed (${freed} freed).`,
        'success'
      );
      await this.load(1);
    } catch (err) {
      console.error('Failed to purge events:', err);
      this.app.showToast(`Purge failed: ${err.message}`, 'error');
    } finally {
      if (this.purgeBtn) this.purgeBtn.disabled = false;
    }
  }

  formatBytes(bytes, zeroLabel = null) {
    const val = Number(bytes) || 0;
    if (val <= 0 && zeroLabel !== null) return zeroLabel;
    if (val < 1024) return `${val} B`;
    if (val < 1024 * 1024) return `${(val / 1024).toFixed(1)} KB`;
    if (val < 1024 * 1024 * 1024) return `${(val / (1024 * 1024)).toFixed(2)} MB`;
    return `${(val / (1024 * 1024 * 1024)).toFixed(2)} GB`;
  }

  renderStats(stats) {
    const usedBytes = Number(stats.total_snapshot_bytes) || 0;
    const totalEvents = Number(stats.total_events) || 0;
    const snapshotsCount = Number(stats.snapshots_count) || 0;
    const retention = stats.retention || {};
    const maxStorageMb = Number(retention.max_storage_mb) || 0;
    const maxAgeDays = Number(retention.max_age_days) || 0;
    const cleanupMode = retention.cleanup_mode === 'delete_snapshot_only'
      ? 'Delete snapshot only'
      : 'Delete event & snapshot';

    const usedText = this.formatBytes(usedBytes);
    const limitText = maxStorageMb > 0 ? `${maxStorageMb} MB` : 'Unlimited';

    if (this.storageUsageEl) {
      this.storageUsageEl.textContent = `${usedText} / ${limitText}`;
    }
    if (this.storageCountsEl) {
      this.storageCountsEl.textContent = `${totalEvents} events • ${snapshotsCount} snapshots`;
    }
    if (this.retentionSummaryEl) {
      const ageText = maxAgeDays > 0 ? `${maxAgeDays}d max age` : 'No age limit';
      this.retentionSummaryEl.textContent = `${ageText} • ${cleanupMode}`;
    }

    if (this.storageProgressFillEl && this.storageProgressBarEl) {
      const pct = maxStorageMb > 0
        ? Math.min(100, Math.round((usedBytes / (maxStorageMb * 1024 * 1024)) * 100))
        : 0;
      this.storageProgressFillEl.style.width = `${pct}%`;
      this.storageProgressFillEl.classList.toggle('is-warning', pct >= 80 && pct < 95);
      this.storageProgressFillEl.classList.toggle('is-danger', pct >= 95);
      this.storageProgressBarEl.setAttribute('aria-valuenow', String(pct));
    }
  }

  formatLocalTimestamp(isoString) {
    const parsed = new Date(isoString);
    if (Number.isNaN(parsed.getTime())) {
      return isoString || '';
    }
    return dateFormatter.format(parsed);
  }

  formatEventType(rawType) {
    return EVENT_TYPE_LABELS[rawType] || rawType || 'Event';
  }

  createPlaceholderNode(label) {
    const placeholder = document.createElement('div');
    placeholder.className = 'event-thumb-placeholder';
    const svgNS = 'http://www.w3.org/2000/svg';
    const icon = document.createElementNS(svgNS, 'svg');
    icon.setAttribute('viewBox', '0 0 24 24');
    icon.setAttribute('fill', 'none');
    icon.setAttribute('stroke', 'currentColor');
    icon.setAttribute('stroke-width', '1.75');
    icon.setAttribute('aria-hidden', 'true');
    const rect = document.createElementNS(svgNS, 'rect');
    rect.setAttribute('x', '3');
    rect.setAttribute('y', '5');
    rect.setAttribute('width', '18');
    rect.setAttribute('height', '14');
    rect.setAttribute('rx', '2');
    const line = document.createElementNS(svgNS, 'line');
    line.setAttribute('x1', '3');
    line.setAttribute('y1', '19');
    line.setAttribute('x2', '21');
    line.setAttribute('y2', '5');
    icon.append(rect, line);
    const span = document.createElement('span');
    span.textContent = label;
    placeholder.append(icon, span);
    return placeholder;
  }

  buildEventCard(ev) {
    const card = document.createElement('article');
    card.className = 'event-card';

    const thumbBox = document.createElement('div');
    thumbBox.className = 'event-thumb-box';

    if (ev.has_snapshot) {
      const img = document.createElement('img');
      img.className = 'event-thumb-img';
      img.src = api.getEventSnapshotUrl(ev.id);
      img.alt = `${ev.camera_name} snapshot`;
      img.width = 320;
      img.height = 180;
      img.loading = 'lazy';
      img.addEventListener('error', () => {
        thumbBox.replaceChildren(this.createPlaceholderNode('Snapshot unavailable'));
      });
      thumbBox.appendChild(img);
    } else {
      thumbBox.appendChild(this.createPlaceholderNode('Snapshot purged or unavailable'));
    }

    const body = document.createElement('div');
    body.className = 'event-card-body';

    const header = document.createElement('div');
    header.className = 'event-card-header';

    const cameraTitle = document.createElement('h2');
    cameraTitle.className = 'event-camera-name';
    cameraTitle.textContent = ev.camera_name;

    const typeBadge = document.createElement('span');
    const safeTypeClass = String(ev.event_type || 'motion').replace(/[^a-z0-9_-]/gi, '');
    typeBadge.className = `event-type-badge type-${safeTypeClass}`;
    typeBadge.textContent = this.formatEventType(ev.event_type);

    header.append(cameraTitle, typeBadge);

    const timeEl = document.createElement('time');
    timeEl.className = 'event-timestamp';
    timeEl.dateTime = ev.timestamp;
    timeEl.textContent = this.formatLocalTimestamp(ev.timestamp);

    const objectsEl = document.createElement('div');
    objectsEl.className = 'event-objects';
    const objects = Array.isArray(ev.objects) ? ev.objects : [];
    if (objects.length === 0) {
      const noneBadge = document.createElement('span');
      noneBadge.className = 'object-badge object-badge-empty';
      noneBadge.textContent = 'No objects';
      objectsEl.appendChild(noneBadge);
    } else {
      for (const obj of objects) {
        const badge = document.createElement('span');
        badge.className = 'object-badge';
        const pct = Math.round((Number(obj.confidence) || 0) * 100);
        badge.textContent = `${obj.class} ${pct}%`;
        objectsEl.appendChild(badge);
      }
    }

    const openBtn = document.createElement('button');
    openBtn.type = 'button';
    openBtn.className = 'event-card-open-btn';
    openBtn.setAttribute(
      'aria-label',
      `Inspect ${ev.camera_name} ${this.formatEventType(ev.event_type)} event at ${this.formatLocalTimestamp(ev.timestamp)}`
    );
    openBtn.textContent = 'View details';
    openBtn.addEventListener('click', () => {
      this.openEventModal(ev);
    });

    body.append(header, timeEl, objectsEl, openBtn);
    card.append(thumbBox, body);
    return card;
  }

  openEventModal(ev) {
    if (!this.detailDialog) return;

    const seq = ++this.modalRequestSeq;
    this.activeEvent = ev;

    const formattedTime = this.formatLocalTimestamp(ev.timestamp);
    const eventTypeLabel = this.formatEventType(ev.event_type);
    const safeTypeClass = String(ev.event_type || 'motion').replace(/[^a-z0-9_-]/gi, '');

    if (this.detailTitle) {
      this.detailTitle.textContent = ev.camera_name || 'Event Details';
    }
    if (this.detailSubtitle) {
      this.detailSubtitle.textContent = `${eventTypeLabel} • ${formattedTime}`;
    }
    if (this.detailCamera) {
      this.detailCamera.textContent = ev.camera_name || `Camera #${ev.camera_id}`;
    }
    if (this.detailType) {
      this.detailType.className = `event-type-badge type-${safeTypeClass}`;
      this.detailType.textContent = eventTypeLabel;
    }
    if (this.detailTimestamp) {
      this.detailTimestamp.dateTime = ev.timestamp;
      this.detailTimestamp.textContent = formattedTime;
    }
    if (this.detailSize) {
      this.detailSize.textContent = this.formatBytes(ev.snapshot_size_bytes, '—');
    }

    const objects = Array.isArray(ev.objects) ? ev.objects : [];
    const hasDrawableBoxes =
      Boolean(ev.has_snapshot) && objects.some((obj) => extractObjectBbox(obj) !== null);

    this.showDetailBoxes = false;
    this.clearDetailCanvas();
    this.syncDetailBoxesToggle(hasDrawableBoxes);
    this.syncDetailNavButtons();

    if (this.detailFullscreenTitle) {
      this.detailFullscreenTitle.textContent = `${ev.camera_name || 'Event'} • ${formattedTime}`;
    }
    if (this.detailFullscreenBtn) {
      this.detailFullscreenBtn.classList.toggle('hidden', !ev.has_snapshot);
    }

    if (this.detailImg && this.detailImgPlaceholder) {
      if (ev.has_snapshot) {
        this.detailImgPlaceholder.classList.add('hidden');
        this.detailImg.classList.remove('hidden');
        this.detailImg.classList.add('is-clickable');
        this.detailImg.alt = `${ev.camera_name} ${eventTypeLabel} snapshot`;
        this.detailImg.onload = () => {
          if (this.modalRequestSeq !== seq) return;
          if (this.showDetailBoxes) {
            this.drawDetailBoxes();
          }
        };
        this.detailImg.onerror = () => {
          if (this.modalRequestSeq !== seq) return;
          this.detailImg.classList.add('hidden');
          this.detailImg.classList.remove('is-clickable');
          this.detailFullscreenBtn?.classList.add('hidden');
          this.clearDetailCanvas();
          this.showDetailBoxes = false;
          this.syncDetailBoxesToggle(false);
          this.detailImgPlaceholder.textContent = 'Snapshot unavailable';
          this.detailImgPlaceholder.classList.remove('hidden');
        };
        this.detailImg.src = api.getEventSnapshotUrl(ev.id);
      } else {
        this.detailImg.onload = null;
        this.detailImg.onerror = null;
        this.detailImg.removeAttribute('src');
        this.detailImg.classList.add('hidden');
        this.detailImg.classList.remove('is-clickable');
        this.detailImgPlaceholder.textContent = 'No snapshot stored';
        this.detailImgPlaceholder.classList.remove('hidden');
      }
    }

    this.renderModalObjects(objects);

    if (this.detailDeleteBtn) {
      this.detailDeleteBtn.disabled = false;
    }
    if (this.detailGoRecordingBtn) {
      this.detailGoRecordingBtn.disabled = true;
      this.detailGoRecordingBtn.classList.add('hidden');
    }
    if (this.detailRecordingStatus) {
      this.detailRecordingStatus.textContent = 'Checking SD recordings...';
    }

    if (!this.detailDialog.open) {
      this.detailDialog.showModal();
    }
    this.checkRecordingAvailability(ev, seq);
  }

  applyDetailFullscreenState(fsState) {
    const container = this.detailViewport;
    if (!container) return;

    container.classList.toggle('is-fullscreen', fsState.active);
    container.classList.toggle('is-fullscreen-native', fsState.active && fsState.mode === 'native');
    container.classList.toggle('is-fullscreen-css', fsState.active && fsState.mode === 'css');
    container.classList.toggle('is-rotated-portrait', fsState.active && fsState.mode === 'css' && fsState.rotated);
    container.classList.toggle('is-hud-hidden', fsState.active && !fsState.hudVisible);
  }

  async enterDetailFullscreen() {
    if (!this.detailViewport || !this.activeEvent?.has_snapshot) return;
    await this.detailFullscreen.enter({
      element: this.detailViewport,
      origin: 'modal',
      liveState: 'snapshot',
    });
    this.detailViewport.focus?.({ preventScroll: true });
  }

  async exitDetailFullscreen() {
    await this.detailFullscreen.exit();
  }

  syncDetailNavButtons() {
    const idx = this.activeEvent
      ? this.currentEvents.findIndex((item) => Number(item.id) === Number(this.activeEvent.id))
      : -1;
    const nav = getAdjacentNavigation(this.currentEvents, idx);
    this.detailPrevBtn?.classList.toggle('hidden', !nav.hasPrev);
    this.detailNextBtn?.classList.toggle('hidden', !nav.hasNext);
  }

  navigateEvent(delta) {
    if (!this.activeEvent || this.currentEvents.length === 0) return;
    const idx = this.currentEvents.findIndex(
      (item) => Number(item.id) === Number(this.activeEvent.id)
    );
    const nav = getAdjacentNavigation(this.currentEvents, idx);
    const target = delta < 0 ? nav.prevItem : nav.nextItem;
    if (!target) return;
    this.openEventModal(target);
    if (this.detailFullscreen.active) {
      this.detailFullscreen.notifyHudInteraction();
    }
  }

  syncDetailBoxesToggle(visible = false) {
    for (const [btn, labelEl] of [
      [this.detailToggleBoxesBtn, this.detailToggleBoxesLabel],
      [this.detailFullscreenBoxesBtn, this.detailFullscreenBoxesLabel],
    ]) {
      if (!btn) continue;
      btn.classList.toggle('hidden', !visible);
      btn.setAttribute('aria-pressed', this.showDetailBoxes ? 'true' : 'false');
      btn.classList.toggle('btn-primary', this.showDetailBoxes);
      btn.classList.toggle('btn-secondary', !this.showDetailBoxes);
      if (labelEl) {
        labelEl.textContent = this.showDetailBoxes ? 'Boxes: ON' : 'Boxes: OFF';
      }
    }
  }

  toggleDetailBoxes() {
    const ev = this.activeEvent;
    if (!ev || !ev.has_snapshot) return;
    this.showDetailBoxes = !this.showDetailBoxes;
    this.syncDetailBoxesToggle(true);
    if (this.showDetailBoxes) {
      this.drawDetailBoxes();
    } else {
      this.clearDetailCanvas();
    }
  }

  drawDetailBoxes() {
    const canvas = this.detailCanvas;
    const img = this.detailImg;
    const objects = Array.isArray(this.activeEvent?.objects) ? this.activeEvent.objects : [];
    if (!canvas || !img || !this.showDetailBoxes) return;

    const targetWidth = img.naturalWidth || 0;
    const targetHeight = img.naturalHeight || 0;
    if (targetWidth === 0 || targetHeight === 0) return;

    canvas.width = targetWidth;
    canvas.height = targetHeight;
    const ctx = canvas.getContext('2d');
    if (!ctx) return;

    ctx.clearRect(0, 0, canvas.width, canvas.height);
    for (const obj of objects) {
      const coords = extractObjectBbox(obj);
      if (!coords) continue;
      const [x1, y1, x2, y2] = coords;
      const width = x2 - x1;
      const height = y2 - y1;
      const classLabel = obj.label ?? obj.class ?? 'object';

      ctx.strokeStyle = '#22c55e';
      ctx.lineWidth = Math.max(3, Math.round(canvas.width / 400));
      ctx.strokeRect(x1, y1, width, height);

      const confidencePercent = Math.round((Number(obj.confidence) || 0) * 100);
      const label = `${classLabel} ${confidencePercent}%`;
      const fontSize = Math.max(14, Math.round(canvas.width / 50));
      ctx.font = `bold ${fontSize}px sans-serif`;
      const textMetrics = ctx.measureText(label);
      const padding = 6;
      const bgWidth = textMetrics.width + padding * 2;
      const bgHeight = fontSize + padding * 1.5;

      ctx.fillStyle = 'rgba(22, 163, 74, 0.9)';
      ctx.fillRect(x1, Math.max(0, y1 - bgHeight), bgWidth, bgHeight);

      ctx.fillStyle = '#ffffff';
      ctx.fillText(label, x1 + padding, Math.max(fontSize, y1 - padding));
    }

    canvas.classList.remove('hidden');
  }

  clearDetailCanvas() {
    const canvas = this.detailCanvas;
    if (!canvas) return;
    const ctx = canvas.getContext('2d');
    if (ctx) {
      ctx.clearRect(0, 0, canvas.width, canvas.height);
    }
    canvas.classList.add('hidden');
  }

  renderModalObjects(objects) {
    if (!this.detailObjects) return;

    if (objects.length === 0) {
      const emptyItem = document.createElement('li');
      emptyItem.className = 'event-detail-object-empty text-muted';
      emptyItem.textContent = 'No objects detected for this event.';
      this.detailObjects.replaceChildren(emptyItem);
      return;
    }

    const items = objects.map((obj) => {
      const li = document.createElement('li');
      li.className = 'event-detail-object-item';

      const classSpan = document.createElement('span');
      classSpan.className = 'object-badge';
      const pct = Math.round((Number(obj.confidence) || 0) * 100);
      classSpan.textContent = `${obj.class} (${pct}%)`;

      li.appendChild(classSpan);
      return li;
    });

    this.detailObjects.replaceChildren(...items);
  }

  async checkRecordingAvailability(ev, seq) {
    try {
      const lookbackDays = computeSummaryLookbackDays(ev.timestamp);
      const summary = await this.recordingSummaryCache.getOrFetch(
        ev.camera_id,
        lookbackDays,
        (cameraId, days) => api.getRecordingsSummary(cameraId, days)
      );
      if (this.modalRequestSeq !== seq || !this.detailDialog?.open) return;

      const check = isEventWithinRecordingSummary(ev.timestamp, summary);
      if (check.available) {
        if (this.detailGoRecordingBtn) {
          this.detailGoRecordingBtn.disabled = false;
          this.detailGoRecordingBtn.classList.remove('hidden');
        }
        if (this.detailRecordingStatus) {
          this.detailRecordingStatus.textContent = 'SD recordings available for this event date.';
        }
      } else {
        if (this.detailGoRecordingBtn) {
          this.detailGoRecordingBtn.disabled = true;
          this.detailGoRecordingBtn.classList.add('hidden');
        }
        if (this.detailRecordingStatus) {
          this.detailRecordingStatus.textContent = check.reason;
        }
      }
    } catch (_) {
      if (this.modalRequestSeq !== seq || !this.detailDialog?.open) return;
      if (this.detailGoRecordingBtn) {
        this.detailGoRecordingBtn.disabled = true;
        this.detailGoRecordingBtn.classList.add('hidden');
      }
      if (this.detailRecordingStatus) {
        this.detailRecordingStatus.textContent = 'SD recordings unavailable for this camera.';
      }
    }
  }

  confirmDeleteActiveEvent() {
    const ev = this.activeEvent;
    if (!ev || this.deleting) return;

    this.app.confirmAction(
      'Delete Event',
      `Delete this ${this.formatEventType(ev.event_type)} event from "${ev.camera_name}" and its snapshot?`,
      async () => {
        if (this.deleting) return;
        this.deleting = true;
        if (this.detailDeleteBtn) this.detailDeleteBtn.disabled = true;

        try {
          await api.deleteEvent(ev.id);
          if (this.detailDialog?.open) {
            this.detailDialog.close();
          }
          this.app.showToast('Event deleted successfully', 'success');
          const nextPage =
            this.currentEvents.length <= 1 && this.currentPage > 1
              ? this.currentPage - 1
              : this.currentPage;
          await this.load(nextPage);
        } catch (err) {
          console.error('Failed to delete event:', err);
          this.app.showToast(`Error deleting event: ${err.message}`, 'error');
        } finally {
          this.deleting = false;
          if (this.detailDeleteBtn) this.detailDeleteBtn.disabled = false;
        }
      }
    );
  }

  goToRecordingForActiveEvent() {
    const ev = this.activeEvent;
    if (!ev) return;
    if (this.detailDialog?.open) {
      this.detailDialog.close();
    }
    this.app.openRecordingsForEvent(ev);
  }

  render(events) {
    if (!this.gridEl) return;

    if (events.length === 0) {
      this.gridEl.replaceChildren();
      if (this.emptyTitleEl && this.emptySubtitleEl) {
        if (this.hasActiveFilters()) {
          this.emptyTitleEl.textContent = 'No matching events';
          this.emptySubtitleEl.textContent = 'Try adjusting or clearing the active filters.';
        } else {
          this.emptyTitleEl.textContent = 'No events recorded yet';
          this.emptySubtitleEl.textContent =
            'Motion, tamper, and manual YOLO detection events will appear here automatically.';
        }
      }
      this.emptyEl?.classList.remove('hidden');
      this.paginationEl?.classList.add('hidden');
      return;
    }

    this.emptyEl?.classList.add('hidden');
    const cards = events.map((ev) => this.buildEventCard(ev));
    this.gridEl.replaceChildren(...cards);

    if (this.paginationEl) {
      this.paginationEl.classList.remove('hidden');
    }
    if (this.pageInfoEl) {
      const displayTotalPages = Math.max(this.totalPages, 1);
      this.pageInfoEl.textContent = `Page ${this.currentPage} of ${displayTotalPages} (${this.total} events)`;
    }
    if (this.prevBtn) {
      this.prevBtn.disabled = this.currentPage <= 1;
    }
    if (this.nextBtn) {
      this.nextBtn.disabled = this.totalPages === 0 || this.currentPage >= this.totalPages;
    }
  }
}
