/**
 * Pure & DOM helpers for horizontal modal navigation (prev/next buttons on
 * desktop, touch swipe on mobile, and left/right keyboard navigation).
 */

export function getAdjacentNavigation(items, currentIndex) {
  if (!Array.isArray(items) || items.length === 0 || currentIndex < 0 || currentIndex >= items.length) {
    return {
      hasPrev: false,
      hasNext: false,
      prevIndex: -1,
      nextIndex: -1,
      prevItem: null,
      nextItem: null,
      positionText: '',
    };
  }

  const hasPrev = currentIndex > 0;
  const hasNext = currentIndex < items.length - 1;
  const prevIndex = hasPrev ? currentIndex - 1 : -1;
  const nextIndex = hasNext ? currentIndex + 1 : -1;

  return {
    hasPrev,
    hasNext,
    prevIndex,
    nextIndex,
    prevItem: hasPrev ? items[prevIndex] : null,
    nextItem: hasNext ? items[nextIndex] : null,
    positionText: `${currentIndex + 1} / ${items.length}`,
  };
}

/**
 * Classify a touch gesture into 'prev' (swipe right), 'next' (swipe left), or null.
 */
export function detectHorizontalSwipe(
  startX,
  startY,
  endX,
  endY,
  { thresholdPx = 50, maxVerticalRatio = 0.75 } = {}
) {
  if (
    typeof startX !== 'number' ||
    typeof startY !== 'number' ||
    typeof endX !== 'number' ||
    typeof endY !== 'number'
  ) {
    return null;
  }

  const dx = endX - startX;
  const dy = endY - startY;
  const absDx = Math.abs(dx);
  const absDy = Math.abs(dy);

  if (absDx < thresholdPx) return null;
  if (absDx > 0 && absDy / absDx > maxVerticalRatio) return null;

  return dx < 0 ? 'next' : 'prev';
}

/**
 * Attach touch swipe handlers to a viewport element and expose a short-lived
 * post-swipe click guard so swiping never triggers click-to-fullscreen.
 */
export function bindHorizontalSwipe(element, { onPrev, onNext, isEnabled = () => true } = {}) {
  let tracking = false;
  let startX = 0;
  let startY = 0;
  let lastSwipeAt = 0;

  if (element && typeof element.addEventListener === 'function') {
    element.addEventListener(
      'touchstart',
      (e) => {
        if (!isEnabled() || !e.touches || e.touches.length !== 1) {
          tracking = false;
          return;
        }
        tracking = true;
        startX = e.touches[0].clientX;
        startY = e.touches[0].clientY;
      },
      { passive: true }
    );

    element.addEventListener(
      'touchcancel',
      () => {
        tracking = false;
      },
      { passive: true }
    );

    element.addEventListener(
      'touchend',
      (e) => {
        if (!tracking || !isEnabled()) {
          tracking = false;
          return;
        }
        tracking = false;
        const touch = e.changedTouches && e.changedTouches[0];
        if (!touch) return;
        const dir = detectHorizontalSwipe(startX, startY, touch.clientX, touch.clientY);
        if (!dir) return;
        lastSwipeAt = Date.now();
        if (dir === 'next') {
          onNext?.();
        } else if (dir === 'prev') {
          onPrev?.();
        }
      },
      { passive: true }
    );
  }

  return {
    consumeRecentSwipe(windowMs = 350) {
      if (lastSwipeAt > 0 && Date.now() - lastSwipeAt < windowMs) {
        lastSwipeAt = 0;
        return true;
      }
      return false;
    },
  };
}
