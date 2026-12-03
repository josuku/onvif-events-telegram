import { api } from '../api.js';

const EVENT_TYPE_LABELS = {
  motion: 'Motion',
  tamper: 'Tamper',
  manual_detection: 'Manual Detection',
};

const OBJECT_CLASSES = [
  'person', 'bicycle', 'car', 'motorcycle', 'airplane', 'bus', 'train', 'truck', 'boat',
  'traffic-light', 'fire-hydrant', 'stop-sign', 'parking-meter', 'bench',
  'bird', 'cat', 'dog', 'horse', 'sheep', 'cow', 'elephant', 'bear', 'zebra', 'giraffe',
  'backpack', 'umbrella', 'handbag', 'tie', 'suitcase',
  'frisbee', 'skis', 'snowboard', 'sports-ball', 'kite', 'baseball-bat', 'baseball-glove',
  'skateboard', 'surfboard', 'tennis-racket',
  'bottle', 'wine-glass', 'cup', 'fork', 'knife', 'spoon', 'bowl',
  'banana', 'apple', 'sandwich', 'orange', 'broccoli', 'carrot', 'hot-dog', 'pizza', 'donut', 'cake',
  'chair', 'couch', 'potted-plant', 'bed', 'dining-table', 'toilet', 'tv', 'laptop', 'mouse',
  'remote', 'keyboard', 'cell-phone', 'microwave', 'oven', 'toaster', 'sink', 'refrigerator',
  'book', 'clock', 'vase', 'scissors', 'teddy-bear', 'hair-drier', 'toothbrush',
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
    this.loading = false;
    this.activeFilters = {};
    this.camerasLoaded = false;

    this.gridEl = document.getElementById('events-grid');
    this.emptyEl = document.getElementById('events-empty');
    this.emptyTitleEl = document.getElementById('events-empty-title');
    this.emptySubtitleEl = document.getElementById('events-empty-subtitle');
    this.paginationEl = document.getElementById('events-pagination');
    this.pageInfoEl = document.getElementById('events-page-info');
    this.prevBtn = document.getElementById('events-prev-btn');
    this.nextBtn = document.getElementById('events-next-btn');
    this.refreshBtn = document.getElementById('refresh-events-btn');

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

    this.populateObjectClassSelect();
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
  }

  populateObjectClassSelect() {
    if (!this.objectSelect) return;
    const currentValue = this.objectSelect.value;
    const options = [this.createOption('', 'All objects')];
    for (const cls of OBJECT_CLASSES) {
      options.push(this.createOption(cls, cls.replace(/-/g, ' ')));
    }
    this.objectSelect.replaceChildren(...options);
    if (currentValue && OBJECT_CLASSES.includes(currentValue)) {
      this.objectSelect.value = currentValue;
    }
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
    return localDate.toISOString();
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
    if (this.applyBtn) this.applyBtn.disabled = true;

    try {
      const cameraTask = !this.camerasLoaded ? this.refreshCameraOptions() : Promise.resolve();
      const [data] = await Promise.all([
        api.getEvents(page, this.limit, this.activeFilters),
        cameraTask,
      ]);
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
      if (this.applyBtn) this.applyBtn.disabled = false;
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
