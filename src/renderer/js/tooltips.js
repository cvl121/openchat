// Hover text for every control, drawn by the app.
//
// Controls say what they do in their `title`. Left to the operating system,
// that text shows late, looks different on each platform, and on some setups
// does not show at all, which leaves a row of icon buttons unexplained. This
// module shows it instead: any element with a `title` gets the same small
// label, after a short rest of the pointer or on keyboard focus.
//
// Nothing else in the app needs to know: a control is given a `title`. When the
// pointer first reaches an element its title moves to `data-tip` (so the
// system's own tooltip does not appear as well) and, where the element had no
// accessible name, to `aria-label`.

import { uiZoom } from './util.js';

/** Rest of the pointer before the label shows, and the window in which moving to a neighbour shows its label at once. */
const SHOW_DELAY_MS = 450;
const NEIGHBOUR_WINDOW_MS = 400;
/** Space between the element and its label, and between the label and the window edge (CSS pixels). */
const GAP = 6;
const MARGIN = 6;

/**
 * Where the label goes: centred under the element, above it when there is no
 * room below, and never outside the window. All values in the same unit;
 * returns the label's left and top.
 */
export function placeTooltip(anchor, size, viewport) {
  const centred = anchor.left + anchor.width / 2 - size.width / 2;
  const left = Math.max(MARGIN, Math.min(centred, viewport.width - size.width - MARGIN));
  const below = anchor.top + anchor.height + GAP;
  const above = anchor.top - GAP - size.height;
  const top = below + size.height + MARGIN <= viewport.height || above < MARGIN ? below : above;
  return { left, top };
}

/** Start showing hover text. Called once, at startup. */
export function initTooltips() {
  const tip = document.createElement('div');
  tip.className = 'tooltip';
  tip.setAttribute('role', 'tooltip');
  tip.hidden = true;
  document.body.append(tip);

  let target = null; // the element the label is for (shown or pending)
  let showTimer = null;
  let watchTimer = null;
  let lastHidden = 0;

  /** The element's hover text, taken over from `title` the first time. */
  const claim = (element) => {
    const title = element.getAttribute('title');
    if (title !== null) {
      element.removeAttribute('title');
      if (title.trim()) {
        element.dataset.tip = title;
        const autoAria = element.dataset.tipAria === '1';
        const named =
          (!autoAria && element.hasAttribute('aria-label')) ||
          element.hasAttribute('aria-labelledby') ||
          element.textContent.trim();
        if (!named) {
          element.setAttribute('aria-label', title);
          element.dataset.tipAria = '1';
        }
      } else {
        delete element.dataset.tip;
      }
    }
    return element.dataset.tip ?? '';
  };

  const hide = () => {
    clearTimeout(showTimer);
    clearInterval(watchTimer);
    if (!tip.hidden) lastHidden = Date.now();
    tip.hidden = true;
    target = null;
  };

  const show = (element) => {
    if (!element.isConnected) return hide();
    const text = claim(element);
    if (!text) return hide();
    tip.textContent = text;
    // Reset coordinates before unhiding so measurement isn't constrained by the
    // previous tooltip's position near the right viewport edge.
    tip.style.left = '0px';
    tip.style.top = '0px';
    tip.hidden = false;
    // Rectangles come back in window pixels; positions set inside the zoomed
    // body are multiplied by the zoom (see uiZoom)
    const zoom = uiZoom();
    const rect = element.getBoundingClientRect();
    const own = tip.getBoundingClientRect();
    const { left, top } = placeTooltip(rect, own, { width: window.innerWidth, height: window.innerHeight });
    tip.style.left = `${left / zoom}px`;
    tip.style.top = `${top / zoom}px`;
    // A redraw can take the element away without the pointer ever leaving it
    clearInterval(watchTimer);
    watchTimer = setInterval(() => {
      if (!element.isConnected || !(element.matches(':hover') || element === document.activeElement)) hide();
    }, 250);
  };

  const consider = (element, immediate) => {
    if (element === target) return;
    hide();
    if (!element || !claim(element)) return;
    target = element;
    const soon = immediate || Date.now() - lastHidden < NEIGHBOUR_WINDOW_MS;
    showTimer = setTimeout(() => show(element), soon ? 0 : SHOW_DELAY_MS);
  };

  const labelled = (node) => (node instanceof Element ? node.closest('[title], [data-tip]') : null);

  document.addEventListener('pointerover', (e) => consider(labelled(e.target), false));
  document.addEventListener('pointerout', (e) => {
    if (target && !target.contains(e.relatedTarget)) hide();
  });
  // Keyboard users get the same text, at once; a click does not (the pointer is already there)
  // (not for a field being typed in: its label would sit over the text)
  document.addEventListener('focusin', (e) => {
    const element = e.target;
    if (!(element instanceof Element) || !element.matches(':focus-visible')) return;
    if (element.matches('textarea, select, input:not([type="checkbox"], [type="radio"], [type="range"], [type="color"])')) return;
    consider(labelled(element), true);
  });
  document.addEventListener('focusout', hide);
  document.addEventListener('pointerdown', hide, true);
  document.addEventListener('click', hide, true);
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') hide();
  });
  document.addEventListener('scroll', hide, true);
  window.addEventListener('blur', hide);
}
