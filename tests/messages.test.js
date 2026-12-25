// src/renderer/js/messages.js: what is done to a message and to a
// conversation's list of messages. The rule most of these keep is that a
// reply's text and the alternative that is showing change together.

import test from 'node:test';
import assert from 'node:assert/strict';
import {
  dropLastAlternative,
  ensureAlternatives,
  hasNewAttachments,
  lastAssistantIndex,
  lastTurnMessage,
  pushAlternative,
  setShownText,
  showAlternative,
  withoutStreamingFlag,
} from '../src/renderer/js/messages.js';

const reply = (mes, extra = {}) => ({ name: 'Assistant', is_user: false, send_date: '2026-01-01T00:00:00.000Z', mes, ...extra });
const user = (mes) => ({ name: 'Ada', is_user: true, send_date: '2026-01-01T00:00:00.000Z', mes });

test('setShownText: sets the text, and with it the alternative that is showing', () => {
  const plain = reply('old');
  setShownText(plain, 'new');
  assert.deepEqual(plain, reply('new')); // no list of alternatives is made for it

  const second = reply('b', { swipes: ['a', 'b', 'c'], swipe_id: 1 });
  setShownText(second, 'B');
  assert.equal(second.mes, 'B');
  assert.deepEqual(second.swipes, ['a', 'B', 'c']);

  // A list with no index (a file from elsewhere): the first alternative is the one showing
  const unindexed = reply('a', { swipes: ['a', 'b'] });
  setShownText(unindexed, '');
  assert.deepEqual(unindexed.swipes, ['', 'b']);
});

test('a new alternative: the reply\'s text becomes the first, an empty slot is added and shown', () => {
  const msg = reply('first answer');
  ensureAlternatives(msg);
  assert.deepEqual([msg.swipes, msg.swipe_id, msg.mes], [['first answer'], 0, 'first answer']);
  // A reply that has its list keeps it
  ensureAlternatives(msg);
  assert.deepEqual(msg.swipes, ['first answer']);

  pushAlternative(msg, '2026-02-02T00:00:00.000Z');
  assert.deepEqual(msg, reply('', { send_date: '2026-02-02T00:00:00.000Z', swipes: ['first answer', ''], swipe_id: 1 }));
});

test('dropLastAlternative undoes pushAlternative: the one before is showing again', () => {
  const msg = reply('second', { swipes: ['first', 'second'], swipe_id: 1 });
  pushAlternative(msg, 'later');
  dropLastAlternative(msg);
  assert.deepEqual([msg.swipes, msg.swipe_id, msg.mes], [['first', 'second'], 1, 'second']);
  // The date is the caller's to put back: it knows what it was
  assert.equal(msg.send_date, 'later');
});

test('showAlternative: the text follows the index', () => {
  const msg = reply('c', { swipes: ['a', 'b', 'c'], swipe_id: 2 });
  showAlternative(msg, 0);
  assert.deepEqual([msg.swipe_id, msg.mes], [0, 'a']);
  assert.deepEqual(msg.swipes, ['a', 'b', 'c']);
});

test('hasNewAttachments: more attachments than the message had before the attempt', () => {
  const image = { file: 'a.png', name: 'a.png', mime: 'image/png', kind: 'image' };
  assert.equal(hasNewAttachments(reply(''), 0), false);
  assert.equal(hasNewAttachments(reply('', { extra: { attachments: [image] } }), 0), true);
  // The image a regenerated reply already carried is not this attempt's
  assert.equal(hasNewAttachments(reply('', { extra: { attachments: [image] } }), 1), false);
  assert.equal(hasNewAttachments(reply('', { extra: { attachments: [image, image] } }), 1), true);
  // No count given counts from nothing; no message has nothing
  assert.equal(hasNewAttachments(reply('', { extra: { attachments: [image] } })), true);
  assert.equal(hasNewAttachments(null, 0), false);
  assert.equal(hasNewAttachments(undefined), false);
});

test('withoutStreamingFlag: a copy without the in-memory flag; the message itself is not touched', () => {
  const msg = reply('text', { __streaming: true, extra: { sources: [] } });
  const stored = withoutStreamingFlag(msg);
  assert.deepEqual(stored, reply('text', { extra: { sources: [] } }));
  assert.equal(msg.__streaming, true);
  assert.notEqual(stored, msg);
  // A shallow copy: what the message holds is shared, as the write needs nothing else
  assert.equal(stored.extra, msg.extra);
  assert.deepEqual(withoutStreamingFlag(user('hi')), user('hi'));
});

test('lastAssistantIndex: the newest message that is a reply', () => {
  const chat = (...messages) => ({ file: 'c.jsonl', metadata: {}, messages });
  assert.equal(lastAssistantIndex(chat(user('q'), reply('a'), user('q2'))), 1);
  assert.equal(lastAssistantIndex(chat(user('q'), reply('a'), reply('b'))), 2);
  // A line marked is_system is not part of the exchange
  assert.equal(lastAssistantIndex(chat(user('q'), reply('a'), reply('note', { is_system: true }))), 1);
  assert.equal(lastAssistantIndex(chat(user('q'))), -1);
  assert.equal(lastAssistantIndex(chat()), -1);
  assert.equal(lastAssistantIndex(null), -1);
  assert.equal(lastAssistantIndex(undefined), -1);
  assert.deepEqual(lastTurnMessage(chat(user('q'), reply('note', { is_system: true }))), user('q'));
  assert.equal(lastTurnMessage(chat(reply('note', { is_system: true }))), null);
});
