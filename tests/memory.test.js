// Local recall (src/main/memory.js): text handling, indexing of conversations
// and documents, and the search the chat view runs before every send.

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { initStorage, createChat, appendMessage, rewriteChat, deleteChat, loadChat } from '../src/main/storage.js';
import {
  segmentText,
  tokens,
  queryTerms,
  chunkText,
  parseChatLines,
  syncIndex,
  rebuildIndex,
  status,
  search,
  recall,
  forgetChat,
  addDocument,
  listDocuments,
  removeDocument,
  closeMemory,
  CHUNK_CHARS,
} from '../src/main/memory.js';
import { ASSISTANT_NAME } from '../src/shared/assistant.js';

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'openchat-memory-'));
initStorage(tmp);
test.after(() => {
  closeMemory(); // Windows cannot remove a folder with an open database in it
  fs.rmSync(tmp, { recursive: true, force: true });
});

const chatPath = (file) => path.join(tmp, 'chats', ASSISTANT_NAME, file);
const user = (mes) => ({ name: 'User', is_user: true, send_date: '2026-11-03T10:00:00.000Z', mes });
const reply = (mes) => ({ name: ASSISTANT_NAME, is_user: false, send_date: '2026-11-03T10:00:05.000Z', mes });

async function conversation(messages, title = '') {
  const { file } = createChat(ASSISTANT_NAME, 'User');
  if (title) await rewriteChat(ASSISTANT_NAME, file, { ...(await loadChat(ASSISTANT_NAME, file)).metadata, title }, []);
  for (const m of messages) await appendMessage(ASSISTANT_NAME, file, m);
  return file;
}

// --- Text ---------------------------------------------------------------------

test('segmentText: spaced scripts pass through, unspaced ones get word breaks', () => {
  assert.equal(segmentText('The quarterly budget report'), 'The quarterly budget report');
  const japanese = segmentText('東京都の予算について質問しました');
  assert.ok(japanese.split(' ').includes('予算'), japanese);
  // Nothing is lost: removing the added spaces gives the text back
  assert.equal(japanese.replaceAll(' ', ''), '東京都の予算について質問しました');
});

test('tokens: case and Latin accents fold, kana voicing marks stay', () => {
  assert.deepEqual(tokens('José asked: ¿Dónde ESTÁ?'), ['jose', 'asked', 'donde', 'esta']);
  assert.ok(tokens('ばら').join('').includes('ば'));
  assert.deepEqual(tokens('snake_case v2.1'), ['snake', 'case', 'v2', '1']);
});

test('queryTerms: drops filler and repeats, keeps what carries the question', () => {
  assert.deepEqual(queryTerms('What was the name of the Postgres migration tool, the tool we chose?'), [
    'name',
    'postgres',
    'migration',
    'tool',
    'chose',
  ]);
  assert.deepEqual(queryTerms('and what about it?'), []);
  assert.deepEqual(queryTerms('  '), []);
  // A lone ideograph can be a word; a lone kana or letter is not
  assert.ok(queryTerms('犬の名前').includes('犬'));
  assert.ok(!queryTerms('犬の名前').includes('の'));
  assert.ok(queryTerms(Array.from({ length: 80 }, (_, i) => `word${i}`).join(' ')).length <= 24);
});

test('chunkText: keeps paragraphs together and never exceeds the passage size', () => {
  assert.deepEqual(chunkText('one\n\ntwo'), ['one\n\ntwo']);
  assert.deepEqual(chunkText(''), []);
  const paragraphs = Array.from({ length: 12 }, (_, i) => `Paragraph ${i}. ${'lorem ipsum '.repeat(30)}`.trim());
  const chunks = chunkText(paragraphs.join('\n\n'));
  assert.ok(chunks.length > 1);
  for (const chunk of chunks) assert.ok(chunk.length <= CHUNK_CHARS, `${chunk.length}`);
  for (const paragraph of paragraphs) assert.ok(chunks.some((chunk) => chunk.includes(paragraph)));
  // One unbroken run longer than a passage is still cut, and nothing is dropped
  const run = 'x'.repeat(CHUNK_CHARS * 2 + 10);
  const cut = chunkText(run);
  assert.equal(cut.join(''), run);
  for (const chunk of cut) assert.ok(chunk.length <= CHUNK_CHARS);
  // An emoji on the cut is not split in half
  const emoji = '😀'.repeat(CHUNK_CHARS);
  assert.equal(chunkText(emoji).join(''), emoji);
  for (const chunk of chunkText(emoji)) assert.ok(!/[\ud800-\udbff]$/.test(chunk));
});

test('parseChatLines: message indexes match the way the chat is loaded', () => {
  const lines = [
    JSON.stringify({ user_name: 'User', title: 'Planning' }),
    JSON.stringify(user('first')),
    '{"broken',
    JSON.stringify({ name: 'System', is_system: true, mes: 'note' }),
    'null',
    JSON.stringify(reply('second')),
  ];
  const parsed = parseChatLines(lines);
  assert.equal(parsed.title, 'Planning');
  // The broken line and the null line take no index; the system note does
  assert.deepEqual(parsed.messages.map((m) => [m.seq, m.role, m.text]), [[0, 'user', 'first'], [2, 'assistant', 'second']]);
  assert.equal(parsed.nextSeq, 3);
  // A file with no header starts with a message
  const headerless = parseChatLines([JSON.stringify(user('a')), JSON.stringify(reply('b'))]);
  assert.deepEqual(headerless.messages.map((m) => m.seq), [0, 1]);
});

// --- Index and search -----------------------------------------------------------

test('search: nothing is indexed, and no index file made, until a sync runs', () => {
  assert.deepEqual(search({ query: 'anything at all' }), []);
  assert.deepEqual(status(), { conversations: 0, documents: 0, passages: 0, indexing: false });
  assert.ok(!fs.existsSync(path.join(tmp, 'index', 'memory.db')));
});

test('search: finds a passage of an earlier conversation, with the question it answered', async () => {
  const file = await conversation(
    [
      user('Which migration tool should we use for the Postgres schema?'),
      reply('Use Flyway: versioned SQL files, and it runs the same way in CI and on a laptop.'),
      user('Thanks. And what is a good name for the staging cluster?'),
      reply('Call it heron-staging, to match the heron-prod naming.'),
    ],
    'Database tooling'
  );
  await syncIndex();
  assert.equal(status().conversations, 1);
  const hits = search({ query: 'what did we decide about Flyway for migrations?' });
  assert.ok(hits.length >= 1);
  const hit = hits.find((h) => h.text.includes('Flyway'));
  assert.deepEqual(
    { kind: hit.kind, ref: hit.ref, title: hit.title, seq: hit.seq, role: hit.role },
    { kind: 'chat', ref: file, title: 'Database tooling', seq: 1, role: 'assistant' }
  );
  assert.equal(hit.context.role, 'user');
  assert.match(hit.context.text, /migration tool/);
  assert.equal(hit.date, '2026-11-03T10:00:05.000Z');
});

test('search: sharing a common word with the question is not enough', async () => {
  await conversation([user('Please make the report shorter.'), reply('Here is a shorter report.')]);
  await conversation([user('Is the kettle descaler safe for aluminium?'), reply('Citric acid descaler is safe for aluminium kettles.')]);
  await syncIndex();
  // "report" is in the index, but the question is about something else
  assert.deepEqual(search({ query: 'report on xylophone tuning frequencies' }), []);
  assert.ok(search({ query: 'descaler for aluminium kettle' }).length >= 1);
  assert.deepEqual(search({ query: 'thanks, and how about that?' }), []);
});

test('search: accents and case do not matter; Japanese is found by word', async () => {
  await conversation([user('¿Cuál es la contraseña del módem de José?'), reply('La contraseña del módem está en la etiqueta inferior.')]);
  await conversation([user('東京都の予算について教えてください'), reply('東京都の予算は一般会計と特別会計に分かれています。')]);
  await syncIndex();
  assert.ok(search({ query: 'CONTRASENA MODEM' }).some((h) => h.text.includes('contraseña')));
  const japanese = search({ query: '予算 一般会計' });
  assert.ok(japanese.some((h) => h.text === '東京都の予算は一般会計と特別会計に分かれています。'), JSON.stringify(japanese));
});

test('search: the messages the prompt already carries are left out', async () => {
  const file = await conversation([
    user('The warehouse door code is 4471, remember it.'),
    reply('Noted: warehouse door code 4471.'),
    user('And the loading bay code is 9920.'),
    reply('Noted: loading bay code 9920.'),
  ]);
  await syncIndex();
  const query = 'warehouse door code';
  assert.ok(search({ query }).some((h) => h.ref === file));
  // Whole conversation in the prompt: nothing from it
  assert.ok(!search({ query, exclude: { file, fromSeq: 0 } }).some((h) => h.ref === file));
  // Only its tail in the prompt (the rest was compressed): the head is fair game
  const partial = search({ query, exclude: { file, fromSeq: 2 } }).filter((h) => h.ref === file);
  assert.ok(partial.length >= 1);
  assert.ok(partial.every((h) => h.seq < 2));
  // Other conversations are untouched by the exclusion
  assert.ok(search({ query: 'descaler aluminium kettle', exclude: { file, fromSeq: 0 } }).length >= 1);
});

test('index: appended messages are picked up without re-reading the conversation', async () => {
  const file = await conversation([user('Remind me what a zeugma is.'), reply('A zeugma yokes two phrases to one verb.')]);
  await syncIndex();
  const before = status().passages;
  await appendMessage(ASSISTANT_NAME, file, user('Give me an example with the word umbrella.'));
  await appendMessage(ASSISTANT_NAME, file, reply('She opened her umbrella and her heart.'));
  assert.equal(await syncIndex(), 1);
  assert.equal(status().passages, before + 2);
  const hit = search({ query: 'umbrella heart example' }).find((h) => h.ref === file && h.role === 'assistant');
  assert.equal(hit.seq, 3); // the index in the chat, counted across both passes
  assert.equal(await syncIndex(), 0); // nothing changed: nothing re-read
});

test('index: an edit replaces what was indexed; a deleted conversation is gone at once', async () => {
  const file = await conversation([user('The launch codename is Marzipan.'), reply('Understood, Marzipan.')]);
  await syncIndex();
  assert.ok(search({ query: 'launch codename Marzipan' }).length >= 1);
  const chat = await loadChat(ASSISTANT_NAME, file);
  await rewriteChat(ASSISTANT_NAME, file, chat.metadata, [user('The launch codename is Nougat.'), reply('Understood, Nougat.')]);
  await syncIndex();
  assert.deepEqual(search({ query: 'launch codename Marzipan' }).filter((h) => h.text.includes('Marzipan')), []);
  assert.ok(search({ query: 'launch codename Nougat' }).some((h) => h.ref === file));

  await deleteChat(ASSISTANT_NAME, file);
  forgetChat(file); // what the delete handler does
  assert.ok(!search({ query: 'launch codename Nougat' }).some((h) => h.ref === file));
});

test('index: a conversation removed behind the app\'s back is not recalled', async () => {
  const file = await conversation([user('The gate remote frequency is 433 megahertz.'), reply('433 megahertz, noted.')]);
  await syncIndex();
  fs.rmSync(chatPath(file));
  assert.ok(!search({ query: 'gate remote frequency megahertz' }).some((h) => h.ref === file));
  await syncIndex();
});

test('index: only this app\'s conversations are read', async () => {
  // Folders an older data directory may hold: never indexed
  const other = path.join(tmp, 'chats', 'Somebody');
  fs.mkdirSync(other, { recursive: true });
  fs.writeFileSync(path.join(other, 'old.jsonl'), `{}\n${JSON.stringify(user('The vault passphrase is quetzalcoatl.'))}\n`);
  await syncIndex();
  assert.deepEqual(search({ query: 'vault passphrase quetzalcoatl' }), []);
});

// --- Documents ------------------------------------------------------------------

test('documents: a text file is copied into the library, indexed, searchable and removable', async () => {
  const source = path.join(tmp, 'handbook.md');
  fs.writeFileSync(source, '# Handbook\n\nExpense claims are filed through the Ledgerly portal within thirty days.\n\nTravel is booked by the office.\n');
  const { file } = addDocument(source);
  assert.equal(file, 'handbook.md');
  assert.ok(fs.existsSync(path.join(tmp, 'documents', 'handbook.md')));
  assert.deepEqual(listDocuments().map((d) => [d.file, d.passages > 0]), [['handbook.md', true]]);

  const hit = search({ query: 'how do I file expense claims?' }).find((h) => h.kind === 'doc');
  assert.equal(hit.ref, 'handbook.md');
  assert.equal(hit.title, 'handbook.md');
  assert.equal(hit.context, null);
  assert.match(hit.text, /Ledgerly/);
  // Scope switches
  assert.ok(!search({ query: 'file expense claims Ledgerly', documents: false }).some((h) => h.kind === 'doc'));
  assert.ok(search({ query: 'file expense claims Ledgerly', conversations: false }).every((h) => h.kind === 'doc'));

  // The same name again is a second document, not an overwrite
  assert.equal(addDocument(source).file, 'handbook (2).md');
  await removeDocument('handbook (2).md');
  await removeDocument('handbook.md');
  assert.deepEqual(listDocuments(), []);
  assert.ok(!search({ query: 'file expense claims Ledgerly' }).some((h) => h.kind === 'doc'));
  assert.ok(!fs.existsSync(path.join(tmp, 'documents', 'handbook.md')));
});

test('documents: what is not readable text is refused', () => {
  const pdf = path.join(tmp, 'paper.pdf');
  fs.writeFileSync(pdf, '%PDF-1.7');
  assert.throws(() => addDocument(pdf), /paper\.pdf/);
  const binary = path.join(tmp, 'blob.txt');
  fs.writeFileSync(binary, Buffer.from([0x50, 0x4b, 0x00, 0x03, 0x04]));
  assert.throws(() => addDocument(binary), /blob\.txt/);
  const big = path.join(tmp, 'big.txt');
  fs.writeFileSync(big, '');
  fs.truncateSync(big, 6 * 1024 * 1024);
  assert.throws(() => addDocument(big), /big\.txt/);
  assert.deepEqual(listDocuments(), []);
});

test('documents: a file dropped into the folder by hand is indexed on the next sync', async () => {
  fs.mkdirSync(path.join(tmp, 'documents'), { recursive: true });
  fs.writeFileSync(path.join(tmp, 'documents', 'notes.txt'), 'The greenhouse thermostat is set to nineteen degrees.');
  fs.writeFileSync(path.join(tmp, 'documents', 'ignored.pdf'), '%PDF');
  await syncIndex();
  assert.deepEqual(listDocuments().map((d) => d.file), ['notes.txt']);
  assert.ok(search({ query: 'greenhouse thermostat degrees' }).some((h) => h.ref === 'notes.txt'));
  await removeDocument('notes.txt');
});

// --- Rebuild ---------------------------------------------------------------------

test('rebuild: the index is derived data and comes back from the files', async () => {
  await syncIndex();
  const before = status();
  assert.ok(before.conversations > 0);
  const after = await rebuildIndex();
  assert.deepEqual({ ...after, indexing: false }, { ...before, indexing: false });
  // A damaged index file is replaced, not fatal
  closeMemory();
  fs.writeFileSync(path.join(tmp, 'index', 'memory.db'), 'not a database');
  for (const suffix of ['-wal', '-shm']) fs.rmSync(path.join(tmp, 'index', `memory.db${suffix}`), { force: true });
  await syncIndex();
  assert.equal(status().conversations, before.conversations);
  assert.ok(search({ query: 'descaler aluminium kettle' }).length >= 1);
});

test('search: a question about two things finds a passage on each', async () => {
  // Neither passage covers half of the question; each holds two of its distinctive words
  const hits = search({ query: 'What did we decide about Flyway for migrations? And is the descaler safe for an aluminium kettle?' });
  assert.ok(hits.some((h) => h.text.includes('Flyway')), JSON.stringify(hits.map((h) => h.text)));
  assert.ok(hits.some((h) => h.text.includes('descaler')));
});

test('search: in a large index a word found everywhere does not make a passage relevant', async () => {
  // Sixty conversations that all mention the same two words, one of them about the question
  for (let i = 0; i < 60; i++) {
    await conversation([user(`Sprint review number ${i}: planning notes for the team.`), reply(`Review ${i} noted, planning continues.`)]);
  }
  await conversation([user('Which caterer did we book for the offsite?'), reply('Saffron Table is booked for the offsite, vegetarian menu.')]);
  await syncIndex();
  assert.ok(status().passages > 100);
  // "review" and "planning" are everywhere: sharing them is not being about the question
  const generic = search({ query: 'In the review of the budget, what did the planning committee say about xenon lamps and krypton filters?' });
  assert.deepEqual(generic, []);
  // Two words few passages hold are enough, even in a long question
  const specific = search({ query: 'Before the sprint review, remind me which caterer we booked for the offsite and what the menu was?' });
  assert.ok(specific.some((h) => h.text.includes('Saffron Table')), JSON.stringify(specific.map((h) => h.text)));
});

test('recall: a reply that has just landed is found without a sync in between', async () => {
  const file = await conversation([user('Where does the marmalade quokka live?'), reply('The marmalade quokka lives on Rottnest.')]);
  assert.ok((await recall({ query: 'marmalade quokka home' })).some((h) => h.ref === file));
});

test('recall: a message that was just edited or deleted is not found, caught up or not', async () => {
  const file = await conversation([user('What is the vault codename?'), reply('The vault codename is Zanzibar heliotrope.')]);
  const query = 'vault codename Zanzibar heliotrope';
  assert.ok((await recall({ query })).some((h) => h.text.includes('Zanzibar')));
  const { metadata } = await loadChat(ASSISTANT_NAME, file);
  await rewriteChat(ASSISTANT_NAME, file, metadata, [user('never mind')]);
  // The index still holds the old text: search leaves the conversation out by itself
  assert.deepEqual(search({ query }).filter((h) => h.ref === file), []);
  assert.deepEqual((await recall({ query })).filter((h) => h.ref === file), []);
  // One that has only grown can still be used as it was indexed
  const grown = await conversation([user('The pergola paint is ultramarine.'), reply('Ultramarine pergola paint, noted.')]);
  await syncIndex();
  await appendMessage(ASSISTANT_NAME, grown, user('And the fence?'));
  assert.ok(search({ query: 'pergola paint ultramarine' }).some((h) => h.ref === grown));
});

test('recall: the question being in the index already does not raise the bar for what answers it', async () => {
  const earlier = await conversation([user('Which archive format?'), reply('Cobaltzip is the archive format.')]);
  const asked = await conversation([user('What did we conclude on Cobaltzip?')]);
  const query = 'What did we conclude on Cobaltzip?';
  const exclude = { file: asked, fromSeq: 0 };
  await syncIndex();
  const hits = await recall({ query, exclude });
  assert.ok(hits.some((h) => h.ref === earlier), JSON.stringify(hits));
  assert.ok(!hits.some((h) => h.ref === asked));
});

test('documents and conversations with a name the sanitizer would change can be removed', { skip: process.platform === 'win32' && 'no such name can exist there' }, async () => {
  fs.mkdirSync(path.join(tmp, 'documents'), { recursive: true });
  fs.writeFileSync(path.join(tmp, 'documents', 'what: now?.md'), 'The turbine inspection is on a Thursday.');
  fs.writeFileSync(chatPath('odd: name?.jsonl'), `{}\n${JSON.stringify(user('The gazebo lantern needs paraffin.'))}\n`);
  assert.ok((await recall({ query: 'turbine inspection Thursday' })).some((h) => h.ref === 'what: now?.md'));
  await removeDocument('what: now?.md');
  assert.deepEqual(listDocuments(), []);
  const before = status().conversations;
  await deleteChat(ASSISTANT_NAME, 'odd: name?.jsonl');
  forgetChat('odd: name?.jsonl');
  assert.equal(status().conversations, before - 1);
});

test('addDocument: dotfile documents are normalized so listDocuments and syncIndex keep them', async () => {
  const src = path.join(tmp, '.eslintrc.json');
  fs.writeFileSync(src, '{"rules": {"no-alert": "error", "custom": "zephyr-rule"}}');
  const { file } = addDocument(src);
  assert.ok(!file.startsWith('.'), `expected normalized name, got ${file}`);
  assert.ok(listDocuments().some((d) => d.file === file));
  await syncIndex();
  assert.ok(search({ query: 'zephyr-rule', conversations: false, documents: true }).some((h) => h.ref === file));
  await removeDocument(file);
});

test('indexChat: incremental append fills sources.title when the chat was indexed while empty', async () => {
  const chat = createChat(ASSISTANT_NAME, 'User');
  await syncIndex(); // indexed with empty messages and no title
  await appendMessage(ASSISTANT_NAME, chat.file, user('Where is the astrolabe blueprint stored?'));
  await appendMessage(ASSISTANT_NAME, chat.file, reply('The astrolabe blueprint is in locker nine.'));
  const hits = await recall({ query: 'astrolabe blueprint locker nine' });
  const hit = hits.find((h) => h.ref === chat.file);
  assert.ok(hit, 'should recall the incrementally appended chat');
  assert.ok(hit.title.includes('astrolabe blueprint'), `expected title from first user message, got "${hit.title}"`);
});

test('search: multi-chunk reply does not splice unrelated results when replacing its user prompt', async () => {
  const other = await conversation([
    user('Tell me about verdigris patina.'),
    reply('Verdigris patina forms on weathered bronze and copper.'),
  ]);
  // A user prompt + a multi-chunk (>1200 char) reply mentioning the same rare terms
  const longReply =
    `Verdigris patina notes part one: ${'filler '.repeat(210)}\n\n` +
    'Verdigris patina notes part two: bronze and copper carbonate layers.';
  const multi = await conversation([
    user('Explain verdigris patina on bronze and copper.'),
    reply(longReply),
  ]);
  await syncIndex();
  const hits = search({ query: 'verdigris patina bronze copper', limit: 6 });
  assert.ok(hits.some((h) => h.ref === multi), 'multi-chunk conversation should appear');
  assert.ok(hits.some((h) => h.ref === other), 'unrelated conversation must not be spliced out');
});

test('search: disabled source kind does not distort IDF or small-index threshold for the enabled kind', async () => {
  // The suite already has >60 chat conversations mentioning "planning" and "review".
  // Add one document mentioning those words and search documents only: with chats
  // excluded from corpus stats, the document index is small and matches cleanly.
  const src = path.join(tmp, 'doc-only-check.md');
  fs.writeFileSync(src, 'Quarterly planning review for the chrysalis observatory.');
  const { file } = addDocument(src);
  try {
    const hits = search({ query: 'planning review chrysalis', conversations: false, documents: true });
    assert.ok(hits.some((h) => h.ref === file), 'document hit should pass relevance gate when conversations are disabled');
  } finally {
    await removeDocument(file);
  }
});
