// The controls the views are built from: one labelled form row per kind of
// setting (`sliderRow`, `checkboxRow`, `textRow`, `textareaRow`, `selectRow`),
// the `combobox`, `iconBtn`, `externalLink` and `streamingDots`.
//
// A form row is given a `get` and a `set` instead of a value: it reads the
// current value once, when it is built, and calls `set` on every change. It
// never repaints anything else; a setter that changes what the page shows
// asks for that itself. Each returns a `.form-row` element with the label,
// the control, and the `hint` under it when one is given.

import { el, clear } from './util.js';
import { t } from '../../shared/i18n.js';

let fieldSeq = 0;
/**
 * A new id, unique in the page, for a control that a `<label for>` or an
 * `aria-controls` has to point at. For a control built outside the rows below.
 */
export const fieldId = () => `field-${++fieldSeq}`;

/**
 * A slider with a number field beside it, for a number between `min` and
 * `max` in steps of `step`. `set` gets a number. With `softMax` the slider
 * tops out at `max` but the number field accepts anything above it (a context
 * size beyond the slider's range).
 */
export function sliderRow(label, { min, max, step, get, set, hint, softMax = false }) {
  const id = fieldId();
  const slider = el('input', { type: 'range', id, min, max, step, value: Math.min(max, get()) });
  const num = el('input', { type: 'number', 'aria-label': label, min, ...(softMax ? {} : { max }), step, value: get() });
  slider.addEventListener('input', () => {
    num.value = slider.value;
    set(parseFloat(slider.value));
  });
  num.addEventListener('change', () => {
    let v = Math.max(min, parseFloat(num.value) || 0);
    if (!softMax) v = Math.min(max, v);
    num.value = v;
    slider.value = Math.min(max, v);
    set(v);
  });
  return el(
    'div',
    { class: 'form-row' },
    el('label', { for: id }, label),
    el('div', { class: 'slider-row' }, slider, num),
    hint ? el('div', { class: 'hint' }, hint) : null
  );
}

/**
 * Icon button that honors the "text labels" setting: renders the glyph
 * normally, or the short `label` (falling back to the title) as text when
 * body.text-buttons is set. `label` is stripped from the DOM attributes.
 */
export function iconBtn({ label, ...attrs }, glyph) {
  const text = document.body.classList.contains('text-buttons');
  const cls = attrs.class ?? 'btn-icon';
  if (!text) return el('button', attrs, glyph);
  const caption = label ?? (attrs.title ?? '').replace(/\s*\(.*\)$/, '');
  return el('button', { ...attrs, class: `${cls} btn-text` }, caption || glyph);
}

/** A checkbox with its label beside it. `get` returns a boolean, `set` gets one. */
export function checkboxRow(label, { get, set, hint }) {
  const box = el('input', { type: 'checkbox' });
  box.checked = get();
  box.addEventListener('change', () => set(box.checked));
  return el(
    'div',
    { class: 'form-row' },
    el('label', { class: 'form-inline', style: { cursor: 'pointer' } }, box, label),
    hint ? el('div', { class: 'hint' }, hint) : null
  );
}

/** A one-line text field. `set` gets the text on every keystroke, untrimmed. */
export function textRow(label, { get, set, placeholder = '', hint }) {
  const id = fieldId();
  const input = el('input', { type: 'text', id, value: get() ?? '', placeholder });
  input.addEventListener('input', () => set(input.value));
  return el(
    'div',
    { class: 'form-row' },
    el('label', { for: id }, label),
    input,
    hint ? el('div', { class: 'hint' }, hint) : null
  );
}

/**
 * A text area of `rows` lines. `set` gets the text on every keystroke. With
 * `autoGrow` it is as tall as its text needs, and never shorter than `rows`.
 */
export function textareaRow(label, { get, set, placeholder = '', rows = 4, hint, autoGrow = false }) {
  const id = fieldId();
  const input = el('textarea', { id, rows, placeholder }, get() ?? '');
  input.addEventListener('input', () => set(input.value));
  if (autoGrow) {
    // Grow with the content so multi-line text isn't clipped at `rows`
    const fit = () => {
      input.style.height = 'auto';
      input.style.height = `${input.scrollHeight + 2}px`;
    };
    input.addEventListener('input', fit);
    requestAnimationFrame(fit); // scrollHeight is 0 until attached
  }
  return el(
    'div',
    { class: 'form-row' },
    el('label', { for: id }, label),
    input,
    hint ? el('div', { class: 'hint' }, hint) : null
  );
}

/**
 * A drop-down. `options` is a list of `[value, text]` pairs: the value that
 * is stored and the text that is shown. The option whose value is `get()` is
 * selected; `set` gets the chosen value, always as a string.
 */
export function selectRow(label, { options, get, set, hint }) {
  const id = fieldId();
  const select = el(
    'select',
    { id },
    options.map(([value, text]) => el('option', { value, selected: get() === value }, text))
  );
  select.addEventListener('change', () => set(select.value));
  return el(
    'div',
    { class: 'form-row' },
    el('label', { for: id }, label),
    select,
    hint ? el('div', { class: 'hint' }, hint) : null
  );
}

/**
 * Text input with a styled, scrollable suggestion menu — an in-app
 * replacement for <input list> + <datalist>, whose native popup can't be
 * themed and handles long model lists poorly. Items: { value, sub? }.
 * The menu opens on focus, filters on every space-separated term as you
 * type, and supports ArrowUp/Down, Enter, and Escape.
 * Returns { root, input, setItems }.
 */
export function combobox({ value = '', placeholder = '', emptyText = '', onChange }) {
  const menuId = fieldId();
  const input = el('input', {
    type: 'text',
    value,
    placeholder,
    autocomplete: 'off',
    spellcheck: 'false',
    role: 'combobox',
    'aria-expanded': 'false',
    'aria-controls': menuId,
    'aria-autocomplete': 'list',
  });
  const menu = el('div', { class: 'combo-menu', id: menuId, role: 'listbox', hidden: true });
  // Keep focus on the input when clicking/dragging the menu scrollbar or padding
  menu.addEventListener('mousedown', (e) => e.preventDefault());
  const root = el('div', { class: 'combo' }, input, menu);
  let items = [];
  let rows = [];
  let matches = [];
  let hilite = -1;
  let open = false;
  let lastQuery = '';

  const close = () => {
    open = false;
    menu.hidden = true;
    input.setAttribute('aria-expanded', 'false');
  };
  const show = () => {
    open = true;
    menu.hidden = false;
    input.setAttribute('aria-expanded', 'true');
  };
  const setHilite = (i, scroll = true) => {
    rows[hilite]?.classList.remove('hilite');
    hilite = i;
    if (hilite >= 0) {
      rows[hilite].classList.add('hilite');
      if (scroll) rows[hilite].scrollIntoView({ block: 'nearest' });
    }
  };
  const pick = (v) => {
    input.value = v;
    onChange?.(v);
    close();
  };
  // Opening shows the full list (query '') so the current value never
  // filters everything else out; typing then narrows it down.
  const renderMenu = (query) => {
    lastQuery = query;
    clear(menu);
    const terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    matches = items.filter((it) => {
      const hay = `${it.value} ${it.sub ?? ''}`.toLowerCase();
      return terms.every((term) => hay.includes(term));
    });
    hilite = -1;
    rows = matches.map((it) => {
      const row = el(
        'div',
        { class: 'combo-item' },
        el('div', { class: 'combo-title' }, it.value),
        it.sub ? el('div', { class: 'combo-sub' }, it.sub) : null
      );
      // preventDefault keeps the input focused so blur doesn't kill the click
      row.addEventListener('pointerdown', (e) => e.preventDefault());
      row.addEventListener('click', () => pick(it.value));
      return row;
    });
    if (rows.length) menu.append(...rows);
    else menu.append(el('div', { class: 'combo-empty' }, emptyText));
  };
  const openMenu = () => {
    if (!items.length) return; // nothing to browse (yet) — no menu, no false "no matches"
    show();
    renderMenu('');
    // Start at the current value so the list opens "where you are"
    const current = matches.findIndex((it) => it.value === input.value.trim());
    if (current >= 0) setHilite(current);
  };

  input.addEventListener('focus', openMenu);
  input.addEventListener('click', () => {
    if (!open) openMenu();
  });
  input.addEventListener('blur', close);
  input.addEventListener('input', () => {
    onChange?.(input.value);
    if (!items.length) return;
    show();
    renderMenu(input.value);
  });
  input.addEventListener('keydown', (e) => {
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault();
      if (!open) return openMenu();
      if (!matches.length) return;
      const delta = e.key === 'ArrowDown' ? 1 : -1;
      setHilite((hilite + delta + matches.length) % matches.length);
    } else if (e.key === 'Enter') {
      if (open && hilite >= 0) {
        e.preventDefault();
        pick(matches[hilite].value);
      }
    } else if (e.key === 'Escape') {
      if (open) {
        e.stopPropagation();
        close();
      }
    }
  });

  return {
    root,
    input,
    setItems(list) {
      items = list;
      if (!items.length) {
        if (open) close();
        return;
      }
      if (open) renderMenu(lastQuery);
      // List arrived while the field was focused (e.g. models finished
      // loading after a click) — open now instead of requiring a re-click
      else if (document.activeElement === input) openMenu();
    },
  };
}

/**
 * A link that opens `url` in the system's browser and reads as the address
 * itself. The page never navigates: the Rust side opens the address
 * (`misc.openExternal`).
 */
export function externalLink(url) {
  return el(
    'a',
    {
      href: url,
      style: { color: 'var(--accent)' },
      onclick: (e) => {
        e.preventDefault();
        window.tavern.misc.openExternal(url);
      },
    },
    url
  );
}

/** Three pulsing dots: a reply is on its way. Read out as "Generating" by a screen reader. */
export function streamingDots() {
  // The visually-hidden label is last so the dots keep their nth-child delays
  return el(
    'span',
    { class: 'streaming-dots' },
    el('span'),
    el('span'),
    el('span'),
    el('span', { class: 'sr-only' }, t('label.generating'))
  );
}
