// How things read as text in the interface: a time and how long ago it was,
// a price, a conversation's title in a list, the details line of a model,
// Markdown flattened to plain text, and a run of messages as plain text.
// Everything here returns a string and touches no DOM (tests/format.test.js
// runs it under plain Node); what needs words takes them from the current
// locale.

import { t, currentLocale } from '../../shared/i18n.js';
import { truncateChars } from '../../shared/text.js';

/** @typedef {import('./model.js').ConversationListEntry} ConversationListEntry */
/** @typedef {import('./model.js').Message} Message */

// One formatter per locale — Intl constructors are expensive per call
let rtfCache = { locale: null, rtf: null };

/**
 * How long ago a time was, in the interface's language and its short form:
 * "now" under a minute, then minutes, hours and days ("5m ago"), and the date
 * once it is a week or more. `iso` is anything `new Date()` takes (an ISO
 * string, milliseconds); '' for a value that is no date.
 */
export function relativeDate(iso) {
  if (iso == null || iso === '' || typeof iso === 'boolean') return '';
  const date = new Date(iso);
  if (isNaN(date)) return '';
  const diff = Date.now() - date.getTime();
  const mins = Math.floor(diff / 60000);
  if (mins < 1) return t('dates.now');
  if (rtfCache.locale !== currentLocale()) {
    rtfCache = {
      locale: currentLocale(),
      rtf: new Intl.RelativeTimeFormat(currentLocale(), { numeric: 'always', style: 'narrow' }),
    };
  }
  if (mins < 60) return rtfCache.rtf.format(-mins, 'minute');
  const hours = Math.floor(mins / 60);
  if (hours < 24) return rtfCache.rtf.format(-hours, 'hour');
  const days = Math.floor(hours / 24);
  if (days < 7) return rtfCache.rtf.format(-days, 'day');
  return date.toLocaleDateString(currentLocale());
}

// toLocaleTimeString builds a fresh Intl formatter per call — measurable when
// a long chat renders one timestamp per message (relativeDate caches likewise)
let timeFmtCache = null;

/**
 * The time of day of `iso` as the interface's language writes it ("8:30 AM"); '' for a value that
 * is no date.
 */
export function formatTime(iso) {
  if (iso == null || iso === '' || typeof iso === 'boolean') return '';
  const date = new Date(iso);
  if (isNaN(date)) return '';
  if (timeFmtCache?.locale !== currentLocale()) {
    timeFmtCache = {
      locale: currentLocale(),
      fmt: new Intl.DateTimeFormat(currentLocale(), { hour: 'numeric', minute: '2-digit' }),
    };
  }
  return timeFmtCache.fmt.format(date);
}

/** Flatten markdown to plain text for one-line previews and title fallbacks. */
function stripMarkdown(text) {
  return (text ?? '')
    .replace(/```[\s\S]*?```/g, ' [code] ')
    .replace(/`([^`]*)`/g, '$1')
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/\[([^\]]*)\]\([^)]*\)/g, '$1')
    .replace(/^[#>\s]+|[*_~]+/gm, '')
    .replace(/\s+/g, ' ')
    .trim();
}

/** "$1.25 in · $5.00 out /M" (localized), "free", or null when pricing is unknown. */
function formatModelPricing(pricing) {
  if (!pricing) return null;
  if (!pricing.inPerM && !pricing.outPerM) return t('pricing.free');
  const fmt = (v) => (v >= 1 ? `$${v.toFixed(2)}` : `$${v.toPrecision(2)}`);
  return t('pricing.perMillion', { in: fmt(pricing.inPerM), out: fmt(pricing.outPerM) });
}

/** "$0.0031" below ten cents, "$1.24" above, and never scientific notation. */
export function formatUSD(usd) {
  if (!Number.isFinite(usd) || usd <= 0) return '$0.00';
  if (usd >= 0.1) return `$${usd.toFixed(2)}`;
  if (usd >= 0.0001) return `$${usd.toPrecision(2)}`;
  if (usd < 5e-9) return '$0.00';
  const decimals = Math.min(8, Math.max(2, -Math.floor(Math.log10(usd)) + 1));
  return `$${usd.toFixed(decimals)}`;
}

/**
 * The line under a model's id in a picker (Settings, the model switcher): its
 * name when that differs from the id, its context size, its price. `model` is
 * one entry of a provider's model list (config.js `fetchModels`); '' when the
 * list reported none of the three.
 */
export function modelDetails(model) {
  const parts = [];
  if (model.name && model.name !== model.id) parts.push(model.name);
  if (model.context) parts.push(t('chat.ctxTokens', { count: model.context.toLocaleString() }));
  const price = formatModelPricing(model.pricing);
  if (price) parts.push(price);
  return parts.join(' · ');
}

/**
 * What a conversation is called in a list (the sidebar, History): its title,
 * else the start of its last message, else "New conversation". The chat
 * view's toolbar has no last message to fall back on and shows the title or
 * "New conversation".
 * @param {ConversationListEntry} convo
 */
export function conversationTitle(convo) {
  return convo.metadata?.title || truncateChars(stripMarkdown(convo.preview ?? ''), 40) || t('sidebar.newConversation');
}

/**
 * Messages as plain text: "name: text", a blank line between two. What Copy
 * as Text copies, and what a conversation's summary is written from.
 * @param {Message[]} messages
 */
export function messagesAsText(messages) {
  return messages.map((m) => `${m.name}: ${m.mes}`).join('\n\n');
}
