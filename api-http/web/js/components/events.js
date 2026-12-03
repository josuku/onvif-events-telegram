import { api } from '../api.js';

const EVENT_TYPE_LABELS = {
  motion: 'Motion',
  tamper: 'Tamper',
  manual_detection: 'Manual Detection',
};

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
    this.loading = false;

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
      if (stats) {
        this.renderStats(stats);
      }
      this.render(data.events || []);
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

    body.append(header, timeEl, objectsEl);
    card.append(thumbBox, body);
    return card;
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
