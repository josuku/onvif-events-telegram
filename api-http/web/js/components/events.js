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

    this.initEvents();
  }

  initEvents() {
    this.refreshBtn?.addEventListener('click', () => {
      this.load(this.currentPage);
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

    try {
      const data = await api.getEvents(page, this.limit);
      this.currentPage = data.page || 1;
      this.totalPages = data.total_pages || 0;
      this.total = data.total || 0;
      this.render(data.events || []);
    } catch (err) {
      console.error('Failed to load events:', err);
      this.app.showToast(`Error loading events: ${err.message}`, 'error');
    } finally {
      this.loading = false;
      if (this.refreshBtn) this.refreshBtn.disabled = false;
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
    const span = document.createElement('span');
    span.textContent = label;
    placeholder.appendChild(span);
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
      thumbBox.appendChild(this.createPlaceholderNode('No snapshot'));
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
