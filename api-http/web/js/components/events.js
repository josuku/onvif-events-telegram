import { api } from '../api.js';
import {
  computeSummaryLookbackDays,
  formatBoundingBox,
  isEventWithinRecordingSummary,
} from '../event-helpers.js';

const EVENT_TYPE_LABELS = {
  motion: 'Motion',
  tamper: 'Tamper',
  manual_detection: 'Manual Detection',
};

const dateFormatter = new Intl.DateTimeFormat(undefined, {
  dateStyle: 'medium',
  timeStyle: 'medium',
});

function formatSnapshotSize(bytes) {
  const num = Number(bytes) || 0;
  if (num <= 0) return '—';
  if (num < 1024) return `${num} B`;
  if (num < 1024 * 1024) return `${(num / 1024).toFixed(1)} KB`;
  return `${(num / (1024 * 1024)).toFixed(2)} MB`;
}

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
    this.deleting = false;

    this.gridEl = document.getElementById('events-grid');
    this.emptyEl = document.getElementById('events-empty');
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

    this.detailDialog = document.getElementById('event-detail-dialog');
    this.detailTitle = document.getElementById('event-detail-title');
    this.detailSubtitle = document.getElementById('event-detail-subtitle');
    this.detailImg = document.getElementById('event-detail-img');
    this.detailImgPlaceholder = document.getElementById('event-detail-img-placeholder');
    this.detailCamera = document.getElementById('event-detail-camera');
    this.detailType = document.getElementById('event-detail-type');
    this.detailTimestamp = document.getElementById('event-detail-timestamp');
    this.detailSize = document.getElementById('event-detail-size');
    this.detailObjects = document.getElementById('event-detail-objects');
    this.detailRecordingStatus = document.getElementById('event-detail-recording-status');
    this.detailDeleteBtn = document.getElementById('event-detail-delete-btn');
    this.detailGoRecordingBtn = document.getElementById('event-detail-go-recording-btn');
    this.detailCloseBtn = document.getElementById('event-detail-close-btn');
    this.detailFooterCloseBtn = document.getElementById('event-detail-footer-close-btn');

    this.initEvents();
  }

  initEvents() {
    this.refreshBtn?.addEventListener('click', () => {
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

    this.detailCloseBtn?.addEventListener('click', () => {
      this.detailDialog?.close();
    });

    this.detailFooterCloseBtn?.addEventListener('click', () => {
      this.detailDialog?.close();
    });

    this.detailDeleteBtn?.addEventListener('click', () => {
      this.confirmDeleteActiveEvent();
    });

    this.detailGoRecordingBtn?.addEventListener('click', () => {
      this.goToRecordingForActiveEvent();
    });

    this.detailDialog?.addEventListener('close', () => {
      this.modalRequestSeq += 1;
      this.activeEvent = null;
      this.detailDialog.returnValue = '';
      if (this.detailImg) {
        this.detailImg.removeAttribute('src');
        this.detailImg.classList.add('hidden');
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

  async load(page = this.currentPage) {
    if (this.loading) return;
    this.loading = true;
    if (this.refreshBtn) this.refreshBtn.disabled = true;
    if (this.purgeBtn) this.purgeBtn.disabled = true;

    try {
      const [data, stats] = await Promise.all([
        api.getEvents(page, this.limit),
        api.getEventStats().catch((err) => {
          console.warn('Failed to load event stats:', err);
          return null;
        }),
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

  formatBytes(bytes) {
    const val = Number(bytes) || 0;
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
      this.detailSize.textContent = formatSnapshotSize(ev.snapshot_size_bytes);
    }

    if (this.detailImg && this.detailImgPlaceholder) {
      if (ev.has_snapshot) {
        this.detailImgPlaceholder.classList.add('hidden');
        this.detailImg.classList.remove('hidden');
        this.detailImg.alt = `${ev.camera_name} ${eventTypeLabel} snapshot`;
        this.detailImg.onerror = () => {
          if (this.modalRequestSeq !== seq) return;
          this.detailImg.classList.add('hidden');
          this.detailImgPlaceholder.textContent = 'Snapshot unavailable';
          this.detailImgPlaceholder.classList.remove('hidden');
        };
        this.detailImg.src = api.getEventSnapshotUrl(ev.id);
      } else {
        this.detailImg.removeAttribute('src');
        this.detailImg.classList.add('hidden');
        this.detailImgPlaceholder.textContent = 'No snapshot stored';
        this.detailImgPlaceholder.classList.remove('hidden');
      }
    }

    this.renderModalObjects(Array.isArray(ev.objects) ? ev.objects : []);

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

    this.detailDialog.showModal();
    this.checkRecordingAvailability(ev, seq);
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

      const bboxSpan = document.createElement('code');
      bboxSpan.className = 'event-detail-object-bbox';
      bboxSpan.textContent = `bbox ${formatBoundingBox(obj)}`;

      li.append(classSpan, bboxSpan);
      return li;
    });

    this.detailObjects.replaceChildren(...items);
  }

  async checkRecordingAvailability(ev, seq) {
    try {
      const lookbackDays = computeSummaryLookbackDays(ev.timestamp);
      const summary = await api.getRecordingsSummary(ev.camera_id, lookbackDays);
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
