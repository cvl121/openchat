// Memory, end to end: the real app on a data folder of its own, answering from
// a stand-in provider. One app, one story, told in order: each step builds on
// the state the one before it left. Run with `npm run test:e2e`.

// Functions handed to evaluate() and waitFor() run in the app's window
/* global document, window */

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { makeDataFolder, startProvider, launchApp } from './harness.js';

const line = (value) => `${JSON.stringify(value)}\n`;
const EXCERPTS = 'Excerpts found';
const OLD_CHAT = 'Assistant - 2026-11-03@10h00m00s-aaaa1111.jsonl';

/** A conversation file as the app writes them. */
function writeConversation(dir, file, title, exchanges) {
  fs.mkdirSync(path.join(dir, 'chats', 'Assistant'), { recursive: true });
  let text = line({ user_name: 'User', character_name: 'Assistant', title });
  for (const [question, answer] of exchanges) {
    text += line({ name: 'User', is_user: true, send_date: '2026-11-03T10:00:00.000Z', mes: question });
    text += line({ name: 'Assistant', is_user: false, send_date: '2026-11-03T10:00:05.000Z', mes: answer });
  }
  fs.writeFileSync(path.join(dir, 'chats', 'Assistant', file), text);
}

const excerptsOf = (request) => request.messages.find((m) => typeof m.content === 'string' && m.content.startsWith(EXCERPTS))?.content ?? null;

test('memory: from switching it on to recalling conversations and documents', { timeout: 240_000 }, async (t) => {
  const provider = await startProvider();
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'openchat-e2e-files-'));
  const dataDir = makeDataFolder((dir) => {
    writeConversation(dir, OLD_CHAT, 'Database tooling', [
      ['Which migration tool should we use for the Postgres schema?', 'Use Flyway: versioned SQL files, and it runs the same way in CI and on a laptop.'],
    ]);
  });
  let app = await launchApp(dataDir);
  t.after(async () => {
    await app.close();
    await provider.close();
    fs.rmSync(dataDir, { recursive: true, force: true });
    fs.rmSync(scratch, { recursive: true, force: true });
  });

  const lastRequest = () => provider.requests.at(-1);
  const replies = () => app.evaluate(() => [...document.querySelectorAll('.msg:not(.user) .msg-content')].map((el) => el.innerText.trim()));
  /** Send a message in the conversation on screen and wait for its reply. */
  const ask = async (question, answer) => {
    provider.reply = answer;
    const before = provider.requests.length;
    await app.sendMessage(question);
    await app.waitFor((expected) => [...document.querySelectorAll('.msg:not(.user) .msg-content')].some((el) => el.innerText.includes(expected)), answer, {
      what: `the reply "${answer}"`,
    });
    await app.waitFor(() => !document.querySelector('.send-btn.stop'), null, { what: 'the reply to finish' });
    assert.equal(provider.requests.length, before + 1);
    return lastRequest();
  };
  const openSettings = async (section) => {
    await app.click('#sidebar-nav .nav-btn');
    await app.click('.settings-nav button', section);
    await app.waitFor((title) => document.querySelector('.settings-content h2')?.textContent === title, section, { what: `Settings → ${section}` });
  };
  const newChat = async () => {
    await app.click('.new-chat-btn');
    await app.waitFor(() => !!document.querySelector('#chat-input') && !document.querySelector('.msg'), null, { what: 'an empty conversation' });
  };
  const memoryStatus = () => app.evaluate(() => window.tavern.memory.status());
  const indexPath = path.join(dataDir, 'index', 'memory.db');

  await t.test('the app starts on its own data folder, with memory off', async () => {
    assert.equal(fs.realpathSync(await app.evaluate(() => window.tavern.misc.dataDir())), fs.realpathSync(dataDir));
    await app.useProvider(provider);
    const settings = await app.evaluate(async () => (await import('./js/state.js')).state.settings.memory);
    assert.deepEqual(settings, { enabled: false, conversations: true, documents: true });
    assert.deepEqual(await memoryStatus(), { conversations: 0, documents: 0, passages: 0, indexing: false });
  });

  await t.test('with memory off a message is answered and nothing is looked up or indexed', async () => {
    await newChat();
    const request = await ask('What did we decide about Flyway for the Postgres migration?', 'No memory was used for this one.');
    assert.equal(excerptsOf(request), null);
    assert.deepEqual(await replies(), ['No memory was used for this one.']);
    assert.equal(await app.evaluate(() => document.querySelectorAll('.msg-sources').length), 0);
    assert.ok(!fs.existsSync(indexPath));
  });

  await t.test('switching memory on in Settings indexes the conversations there are', async () => {
    await openSettings('Memory');
    await app.click('.settings-content input[type="checkbox"]');
    const status = await app.waitFor(async () => {
      const s = await window.tavern.memory.status();
      return !s.indexing && s.conversations === 2 ? s : null;
    }, null, { what: 'both conversations to be indexed' });
    assert.equal(status.documents, 0);
    assert.ok(status.passages >= 3);
    assert.ok(fs.existsSync(indexPath));
    await app.waitFor(() => /conversations 2, documents 0/.test(document.querySelector('.settings-content').innerText), null, { what: 'the status line' });
    assert.equal(await app.evaluate(async () => (await import('./js/state.js')).state.settings.memory.enabled), true);
  });

  await t.test('a text document is added to the library; a PDF is refused with its name', async () => {
    const handbook = path.join(scratch, 'handbook.md');
    fs.writeFileSync(handbook, '# Handbook\n\nExpense claims are filed through the Ledgerly portal within thirty days.\n');
    const picked = await app.pickPath(handbook);
    const result = await app.evaluate((file) => window.tavern.memory.addDocuments([file]), picked);
    assert.deepEqual(result, { added: ['handbook.md'], failed: [] });
    assert.equal(fs.readFileSync(path.join(dataDir, 'documents', 'handbook.md'), 'utf8'), fs.readFileSync(handbook, 'utf8'));

    const pdf = path.join(scratch, 'paper.pdf');
    fs.writeFileSync(pdf, '%PDF-1.7');
    const refused = await app.evaluate((file) => window.tavern.memory.addDocuments([file]), await app.pickPath(pdf));
    assert.deepEqual(refused.added, []);
    assert.match(refused.failed[0], /paper\.pdf/);
    // A path the user never picked is not read, whatever it is
    const unpicked = await app.evaluate((file) => window.tavern.memory.addDocuments([file]), path.join(scratch, 'never-picked.md'));
    assert.deepEqual(unpicked.added, []);

    await openSettings('Data');
    await openSettings('Memory');
    await app.waitFor(() => document.querySelector('.document-list .list-title')?.textContent === 'handbook.md', null, { what: 'the document in the list' });
    assert.equal(await app.evaluate(() => document.querySelectorAll('.document-list .list-row').length), 1);
    assert.equal((await memoryStatus()).documents, 1);
  });

  await t.test('a question is answered with the passages that bear on it, and the reply says where they came from', async () => {
    await newChat();
    const request = await ask('What did we decide about Flyway for migrations? And how are expense claims filed?', 'Flyway it is, per the zebra-crossing decision.');
    const excerpts = excerptsOf(request);
    assert.ok(excerpts, 'the request carries an excerpts block');
    assert.match(excerpts, /From the document "handbook\.md"\n# Handbook\n\nExpense claims are filed through the Ledgerly portal/);
    assert.match(excerpts, /From the earlier conversation "Database tooling" \(2026-11-03\)\nUser: Which migration tool .*\nAssistant: Use Flyway/);
    // Right before the question, and marked for this app only: the flag does not leave it
    const at = request.messages.findIndex((m) => m.content === excerpts);
    assert.equal(request.messages[at + 1].role, 'user');
    assert.equal(at + 2, request.messages.length);
    assert.ok(request.messages.every((m) => !('volatile' in m)));
    // The first conversation of this run was about the same thing, and is a source too
    const chips = await app.evaluate(() => [...document.querySelectorAll('.msg-sources .msg-source')].map((el) => el.textContent.trim()));
    assert.ok(chips.includes('handbook.md') && chips.includes('Database tooling'), JSON.stringify(chips));
    assert.equal(await app.evaluate(() => document.querySelector('.msg-sources-label').textContent), 'Recalled from');
  });

  await t.test('the sources are saved with the reply', async () => {
    const file = await app.evaluate(async () => (await import('./js/state.js')).state.currentChat.file);
    await app.waitFor(() => true); // let the append reach the disk
    const saved = fs.readFileSync(path.join(dataDir, 'chats', 'Assistant', file), 'utf8').split('\n').filter(Boolean).map((l) => JSON.parse(l));
    const reply = saved.find((m) => m.mes === 'Flyway it is, per the zebra-crossing decision.');
    assert.ok(reply.extra.sources.some((s) => s.kind === 'doc' && s.ref === 'handbook.md'));
    assert.ok(reply.extra.sources.some((s) => s.kind === 'chat' && s.ref === OLD_CHAT && s.seq === 1));
  });

  await t.test('a button under a message says what it does when the pointer rests on it', async () => {
    const hoverText = () => {
      const tip = document.querySelector('.tooltip');
      return tip && !tip.hidden ? tip.textContent : null;
    };
    await app.hover('.msg:not(.user) .msg-actions button');
    assert.equal(await app.waitFor(hoverText, null, { what: 'the hover text' }), 'Copy');
    // Every button under a message has such a text, and a name for a screen reader
    const buttons = await app.evaluate(() =>
      [...document.querySelectorAll('.msg-footer button')].map((b) => ({ tip: b.dataset.tip ?? b.getAttribute('title') ?? '', name: b.getAttribute('aria-label') ?? '' }))
    );
    assert.ok(buttons.length >= 6);
    assert.deepEqual(buttons.filter((b) => !b.tip || !b.name), []);
    // The neighbouring button answers at once, and the text goes when the pointer does
    await app.hover('.msg:not(.user) .msg-actions button:nth-child(2)');
    assert.equal(await app.waitFor(() => (document.querySelector('.tooltip').textContent === 'Edit' ? 'Edit' : null), null, { what: 'the next hover text' }), 'Edit');
    await app.hover('#chat-input');
    await app.waitFor(() => document.querySelector('.tooltip').hidden, null, { what: 'the hover text to go' });
  });

  await t.test('a follow-up is not handed the messages its own prompt already carries', async () => {
    await app.evaluate(() => window.tavern.memory.sync()); // this conversation is in the index now
    const request = await ask('Remind me: what was the zebra-crossing decision about Flyway?', 'The same as before.');
    const excerpts = excerptsOf(request) ?? '';
    assert.ok(!excerpts.includes('zebra-crossing decision.'), excerpts);
    assert.ok(request.messages.some((m) => m.role === 'assistant' && m.content === 'Flyway it is, per the zebra-crossing decision.'));
  });

  await t.test('a source under a reply opens the earlier conversation at the message', async () => {
    await app.click('button.msg-source', 'Database tooling');
    await app.waitFor(() => document.querySelector('.chat-title-text')?.textContent === 'Database tooling', null, { what: 'the earlier conversation' });
    assert.deepEqual(await replies(), ['Use Flyway: versioned SQL files, and it runs the same way in CI and on a laptop.']);
    // The message it was taken from is the one that is marked, and marking it
    // moves nothing but the message list: the window itself must not scroll
    const marked = await app.waitFor(() => document.querySelector('.msg.jump-target .msg-content')?.innerText.trim(), null, { what: 'the marked message' });
    assert.match(marked, /^Use Flyway/);
    assert.deepEqual(await app.evaluate(() => [document.body.scrollTop, document.body.scrollHeight - window.innerHeight]), [0, 0]);
  });

  await t.test('a removed document is gone from the library, the disk and recall', async () => {
    await openSettings('Memory');
    await app.click('.document-list .list-row button');
    await app.click('.modal-overlay .btn-danger');
    await app.waitFor(() => document.querySelectorAll('.document-list .list-row').length === 0 && !!document.querySelector('.document-list .hint'), null, {
      what: 'the empty document list',
    });
    assert.ok(!fs.existsSync(path.join(dataDir, 'documents', 'handbook.md')));
    assert.equal((await memoryStatus()).documents, 0);
    await newChat();
    const request = await ask('How are expense claims filed through the Ledgerly portal?', 'I have no document on that.');
    assert.ok(!(excerptsOf(request) ?? '').includes('handbook.md'));
  });

  await t.test('importing a data folder brings its conversations and documents, and they are recalled', async () => {
    const source = path.join(scratch, 'other-data');
    writeConversation(source, 'Assistant - 2026-10-01@09h00m00s-bbbb2222.jsonl', 'Garden plans', [
      ['Where do the heliotrope seedlings go this spring?', 'Plant the heliotrope seedlings along the south wall, behind the lavender.'],
    ]);
    fs.mkdirSync(path.join(source, 'documents'));
    fs.writeFileSync(path.join(source, 'documents', 'greenhouse.md'), 'The greenhouse thermostat is set to nineteen degrees in winter.\n');
    fs.writeFileSync(path.join(source, 'documents', 'scan.pdf'), '%PDF');
    fs.mkdirSync(path.join(source, 'index'));
    fs.writeFileSync(path.join(source, 'index', 'memory.db'), 'not ours to copy');

    const picked = await app.pickPath(source);
    const copied = await app.evaluate((dir) => window.tavern.misc.importDataFolder(dir), picked);
    assert.deepEqual(copied, { chats: 1, presets: 0, uploads: 0, documents: 1, skipped: 0 });
    assert.deepEqual(fs.readdirSync(path.join(dataDir, 'documents')), ['greenhouse.md']);
    await app.waitFor(async () => {
      const s = await window.tavern.memory.status();
      return !s.indexing && s.documents === 1 && s.conversations === 5;
    }, null, { what: 'the imported files to be indexed' });

    await newChat();
    const request = await ask('What temperature is the greenhouse thermostat set to, and where do the heliotrope seedlings go?', 'Nineteen degrees; south wall.');
    const excerpts = excerptsOf(request);
    assert.match(excerpts, /From the document "greenhouse\.md"/);
    assert.match(excerpts, /From the earlier conversation "Garden plans"/);
    // Importing the same folder again changes nothing
    const again = await app.evaluate((dir) => window.tavern.misc.importDataFolder(dir), picked);
    assert.deepEqual(again, { chats: 0, presets: 0, uploads: 0, documents: 0, skipped: 2 });
  });

  await t.test('a deleted conversation is not recalled again', async () => {
    await app.evaluate(() => window.tavern.chats.delete('Assistant - 2026-10-01@09h00m00s-bbbb2222.jsonl'));
    const hits = await app.evaluate(() => window.tavern.memory.search({ query: 'where do the heliotrope seedlings go' }));
    assert.ok(hits.every((h) => h.title !== 'Garden plans'), JSON.stringify(hits));
  });

  await t.test('the index can be rebuilt from the files, to the same content', async () => {
    await app.evaluate(() => window.tavern.memory.sync());
    const before = await memoryStatus();
    await openSettings('Memory');
    await app.click('.settings-content button', 'Rebuild Index');
    await app.waitFor(() => document.querySelector('#toast.visible')?.textContent === 'Index rebuilt', null, { what: 'the rebuild to finish' });
    assert.deepEqual(await memoryStatus(), before);
    const hits = await app.evaluate(() => window.tavern.memory.search({ query: 'Flyway migration tool Postgres' }));
    assert.ok(hits.some((h) => h.title === 'Database tooling'));
  });

  await t.test('memory survives a restart: the setting, the index and recall', async () => {
    await app.close();
    app = await launchApp(dataDir);
    assert.equal(await app.evaluate(async () => (await import('./js/state.js')).state.settings.memory.enabled), true);
    assert.ok((await memoryStatus()).conversations >= 4);
    await newChat();
    const request = await ask('Which migration tool did we pick for the Postgres schema?', 'Still Flyway.');
    assert.match(excerptsOf(request), /Use Flyway/);
  });

  await t.test('switching memory off stops the lookup', async () => {
    await openSettings('Memory');
    await app.click('.settings-content input[type="checkbox"]');
    assert.equal(await app.evaluate(async () => (await import('./js/state.js')).state.settings.memory.enabled), false);
    await newChat();
    const request = await ask('Which migration tool did we pick for the Postgres schema, again?', 'I was not given anything.');
    assert.equal(excerptsOf(request), null);
    assert.equal(await app.evaluate(() => document.querySelectorAll('.msg-sources').length), 0);
  });
});
