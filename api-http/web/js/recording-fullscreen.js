/**
 * Helpers for the #recordings hybrid fullscreen viewer HUD and Day Timeline docking.
 */

const PLAYER_BADGE_MAP = Object.freeze({
  playing: { badgeState: 'live', badgeText: 'Playing' },
  loading: { badgeState: 'connecting', badgeText: 'Loading...' },
  paused: { badgeState: 'snapshot', badgeText: 'Paused' },
  error: { badgeState: 'error', badgeText: 'Error' },
  idle: { badgeState: 'snapshot', badgeText: 'Ready' },
});

/**
 * Maps RecordingPlayer states to FullscreenViewerController `liveState` so the
 * HUD auto-hides (~3s) only during active playback and stays visible otherwise.
 */
export function mapPlayerStateToFullscreenLiveState(playerState) {
  return playerState === 'playing' ? 'live' : 'paused';
}

/**
 * Resolves camera title, date label, and HUD status badge metadata for the
 * #recordings fullscreen top bar.
 */
export function formatRecordingFullscreenMeta({
  cameras = [],
  cameraId = '',
  dateKey = '',
  playerState = 'idle',
} = {}) {
  const matched = Array.isArray(cameras)
    ? cameras.find((c) => c && String(c.id) === String(cameraId))
    : null;
  const cameraName = matched?.name || 'Recording';
  const badge = PLAYER_BADGE_MAP[playerState] || PLAYER_BADGE_MAP.idle;

  return {
    cameraName,
    dateLabel: dateKey || '',
    badgeState: badge.badgeState,
    badgeText: badge.badgeText,
  };
}

/**
 * Temporarily moves `element` into `slotEl` while recording its home parent and
 * nextSibling so `restoreDockedElement()` puts it back in its exact original spot.
 */
export function dockElementToSlot(element, slotEl, existingRecord = null) {
  if (existingRecord) {
    return existingRecord;
  }
  if (!element || !slotEl) {
    return null;
  }
  const record = {
    element,
    parent: element.parentElement || null,
    nextSibling: element.nextSibling || null,
  };
  if (element.parentElement !== slotEl) {
    slotEl.appendChild(element);
  }
  return record;
}

/**
 * Restores a docked element back to its original home parent and sibling position.
 */
export function restoreDockedElement(record) {
  if (!record || !record.element || !record.parent) {
    return false;
  }
  const { element, parent, nextSibling } = record;
  if (nextSibling && nextSibling.parentElement === parent) {
    parent.insertBefore(element, nextSibling);
  } else {
    parent.appendChild(element);
  }
  return true;
}
