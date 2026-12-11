// The conversation view, end to end: what a person does to a conversation
// after the first message. Send, regenerate, page through alternatives, edit,
// continue, delete, undo, branch, rename, pin, search, history, instructions.
// One app, one story, told in order: each step builds on the state the one
// before it left. Run with `npm run test:e2e`.

// Functions handed to evaluate() and waitFor() run in the app's window
/* global document, KeyboardEvent, MouseEvent */

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { makeDataFolder, startProvider, launchApp } from './harness.js';

test('chat: everything done to a conversation after its first message', { timeout: 240_000 }, async (t) => {
  const provider = await startProvider();
  const dataDir = makeDataFolder();
  const app = await launchApp(dataDir);
  t.after(async () => {
    await app.close();
    await provider.close();
    fs.rmSync(dataDir, { recursive: true, force: true });
  });

  const chatsDir = path.join(dataDir, 'chats', 'Assistant');
  const texts = () =>
    app.evaluate(() => [...document.querySelectorAll('#messages .msg')].map((m) => `${m.classList.contains('user') ? 'U' : 'A'}: ${(m.querySelector('.msg-content')?.innerText ?? '(being edited)').trim()}`));
  const settled = () => app.waitFor(() => !document.querySelector('.send-btn.stop'), null, { what: 'the reply to finish' });
  const waitForTexts = (expected) =>
    app.waitFor(
      (wanted) => {
        const now = [...document.querySelectorAll('#messages .msg')].map((m) => `${m.classList.contains('user') ? 'U' : 'A'}: ${(m.querySelector('.msg-content')?.innerText ?? '(being edited)').trim()}`);
        return JSON.stringify(now) === JSON.stringify(wanted);
      },
      expected,
      { what: `the conversation to read ${JSON.stringify(expected)}` }
    );
  /** Send a message and wait for the stand-in provider's reply. */
  const ask = async (question, answer) => {
    provider.reply = answer;
    const before = provider.requests.length;
    await app.sendMessage(question);
    await app.waitFor((text) => [...document.querySelectorAll('.msg:not(.user) .msg-content')].some((el) => el.innerText.includes(text)), answer, { what: `the reply "${answer}"` });
    await settled();
    assert.equal(provider.requests.length, before + 1);
  };
  /** Click the control named `label` under the message at `index` (negative counts from the end). */
  const messageButton = (index, label) =>
    app.waitFor(
      ({ index, label }) => {
        const message = [...document.querySelectorAll('#messages .msg')].at(index);
        const button = message?.querySelector(`.msg-footer button[aria-label="${label}"]`);
        if (!button || button.disabled) return false;
        button.click();
        return true;
      },
      { index, label },
      { what: `"${label}" under message ${index}` }
    );
  const savedMessages = (file) =>
    fs
      .readFileSync(path.join(chatsDir, file), 'utf8')
      .split('\n')
      .filter(Boolean)
      .slice(1)
      .map((entry) => JSON.parse(entry));
  const currentFile = () => app.evaluate(async () => (await import('./js/state.js')).state.currentChat.file);
  const sidebarTitles = () => app.evaluate(() => [...document.querySelectorAll('#sidebar-list .conv-row .conv-name')].map((el) => el.textContent));
  const sidebarMenu = async (title, item) => {
    await app.evaluate((wanted) => {
      const row = [...document.querySelectorAll('#sidebar-list .conv-row')].find((r) => r.textContent.includes(wanted));
      row.dispatchEvent(new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 60, clientY: 200 }));
    }, title);
    await app.click('.ctx-menu-item', item);
  };

  await t.test('two exchanges', async () => {
    await app.useProvider(provider);
    await app.click('.new-chat-btn');
    await ask('What is a heron?', 'A wading bird.');
    await ask('And an egret?', 'A white heron.');
    assert.deepEqual(await texts(), ['U: What is a heron?', 'A: A wading bird.', 'U: And an egret?', 'A: A white heron.']);
    // The second request carried the first exchange
    assert.deepEqual(provider.requests.at(-1).messages.filter((m) => m.role !== 'system').map((m) => m.content), ['What is a heron?', 'A wading bird.', 'And an egret?']);
  });

  await t.test('an alternative reply is written beside the first; both can be paged through', async () => {
    provider.reply = 'A small white heron.';
    await messageButton(-1, 'Generate alternative');
    await waitForTexts(['U: What is a heron?', 'A: A wading bird.', 'U: And an egret?', 'A: A small white heron.']);
    await settled();
    assert.equal(await app.evaluate(() => document.querySelector('#messages .msg:last-child .swipe-bar').innerText.replace(/\s+/g, ' ').trim()), '2 / 2');
    await messageButton(-1, 'Previous response');
    await waitForTexts(['U: What is a heron?', 'A: A wading bird.', 'U: And an egret?', 'A: A white heron.']);
    await messageButton(-1, 'Next response');
    await waitForTexts(['U: What is a heron?', 'A: A wading bird.', 'U: And an egret?', 'A: A small white heron.']);
    const last = savedMessages(await currentFile()).at(-1);
    assert.deepEqual(last.swipes, ['A white heron.', 'A small white heron.']);
    assert.equal(last.swipe_id, 1);
  });

  await t.test('regenerate rewrites the alternative on screen and keeps the other', async () => {
    provider.reply = 'A snowy heron.';
    await messageButton(-1, 'Regenerate response');
    await waitForTexts(['U: What is a heron?', 'A: A wading bird.', 'U: And an egret?', 'A: A snowy heron.']);
    await settled();
    await app.waitFor(() => true);
    assert.deepEqual(savedMessages(await currentFile()).at(-1).swipes, ['A white heron.', 'A snowy heron.']);
  });

  await t.test('editing a message and saving changes its text and sends nothing', async () => {
    const before = provider.requests.length;
    await messageButton(-2, 'Edit message');
    await app.waitFor(() => !!document.querySelector('.msg-edit-area textarea'), null, { what: 'the editor' });
    await app.evaluate(() => {
      const area = document.querySelector('.msg-edit-area textarea');
      area.value = 'And the great egret?';
      area.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await app.click('.msg-edit-actions .btn-primary');
    await waitForTexts(['U: What is a heron?', 'A: A wading bird.', 'U: And the great egret?', 'A: A snowy heron.']);
    assert.equal(provider.requests.length, before);
    assert.equal(savedMessages(await currentFile()).at(-2).mes, 'And the great egret?');
  });

  await t.test('editing with "Save & Regenerate" asks again with the new text', async () => {
    provider.reply = 'A large white heron.';
    await messageButton(-2, 'Edit message');
    await app.waitFor(() => !!document.querySelector('.msg-edit-area textarea'), null, { what: 'the editor' });
    await app.evaluate(() => {
      const area = document.querySelector('.msg-edit-area textarea');
      area.value = 'And the great white egret?';
      area.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await app.click('.msg-edit-actions .btn', 'Save & Regenerate');
    await waitForTexts(['U: What is a heron?', 'A: A wading bird.', 'U: And the great white egret?', 'A: A large white heron.']);
    await settled();
    assert.equal(provider.requests.at(-1).messages.at(-1).content, 'And the great white egret?');
  });

  await t.test('continue adds to the reply that is there', async () => {
    provider.reply = ' It stands a metre tall.';
    await messageButton(-1, 'Continue this response');
    await app.waitFor(() => document.querySelector('#messages .msg:last-child .msg-content').innerText.includes('metre tall'), null, { what: 'the continued reply' });
    await settled();
    assert.equal((await texts()).at(-1), 'A: A large white heron. It stands a metre tall.');
  });

  await t.test('deleting one message leaves the others, and undo brings it back', async () => {
    await messageButton(0, 'Delete message');
    await app.click('.modal-overlay .btn', 'Only this message');
    await waitForTexts(['A: A wading bird.', 'U: And the great white egret?', 'A: A large white heron. It stands a metre tall.']);
    assert.equal(savedMessages(await currentFile()).length, 3);
    await app.evaluate(() => document.dispatchEvent(new KeyboardEvent('keydown', { key: 'z', metaKey: true, ctrlKey: true, bubbles: true })));
    await waitForTexts(['U: What is a heron?', 'A: A wading bird.', 'U: And the great white egret?', 'A: A large white heron. It stands a metre tall.']);
    await app.waitFor(() => true);
    assert.equal(savedMessages(await currentFile()).length, 4);
  });

  await t.test('deleting a message "and those after" cuts the conversation there', async () => {
    await messageButton(2, 'Delete message');
    await app.click('.modal-overlay .btn', 'This and 1 after');
    await waitForTexts(['U: What is a heron?', 'A: A wading bird.']);
    await app.evaluate(() => document.dispatchEvent(new KeyboardEvent('keydown', { key: 'z', metaKey: true, ctrlKey: true, bubbles: true })));
    await app.waitFor(() => document.querySelectorAll('#messages .msg').length === 4, null, { what: 'the undo' });
  });

  let original;
  let branch;
  await t.test('a branch is a new conversation holding the messages up to that point', async () => {
    original = await currentFile();
    await messageButton(1, 'Branch a new chat from here');
    await app.waitFor(async (file) => (await import('./js/state.js')).state.currentChat?.file !== file, original, { what: 'the branch to open' });
    await waitForTexts(['U: What is a heron?', 'A: A wading bird.']);
    branch = await currentFile();
    assert.notEqual(branch, original);
    assert.deepEqual(savedMessages(branch).map((m) => m.mes), ['What is a heron?', 'A wading bird.']);
    assert.equal(savedMessages(original).length, 4, 'the original keeps all its messages');
    assert.equal((await sidebarTitles()).length, 2);
  });

  await t.test('a conversation is renamed and pinned from the sidebar menu', async () => {
    const title = await app.evaluate(() => document.querySelector('.chat-title-text').textContent);
    await sidebarMenu(title, 'Rename');
    await app.waitFor(() => !!document.querySelector('.modal-overlay input[type="text"]'), null, { what: 'the rename dialog' });
    await app.evaluate(() => {
      const input = document.querySelector('.modal-overlay input[type="text"]');
      input.value = 'Herons, branched';
      input.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await app.click('.modal-overlay .btn-primary');
    await app.waitFor(() => document.querySelector('.chat-title-text').textContent === 'Herons, branched', null, { what: 'the new title' });
    assert.equal(JSON.parse(fs.readFileSync(path.join(chatsDir, branch), 'utf8').split('\n')[0]).title, 'Herons, branched');

    await sidebarMenu('Herons, branched', 'Pin');
    await app.waitFor(() => document.querySelector('#sidebar-list .sidebar-section-title')?.textContent === 'Pinned', null, { what: 'the Pinned section' });
    assert.equal((await sidebarTitles())[0], 'Herons, branched');
    assert.deepEqual(await app.evaluate(async () => (await import('./js/state.js')).state.settings.pinnedConversations), [branch]);
  });

  await t.test('search finds a message in this conversation and goes to it', async () => {
    await app.click('.chat-toolbar button[aria-label="Search"]');
    await app.waitFor(() => !!document.querySelector('.modal-overlay input[type="text"]'), null, { what: 'the search dialog' });
    await app.evaluate(() => document.querySelector('.modal-overlay input[type="text"]').focus());
    await app.type('wading');
    await app.click('.modal-overlay .search-results .list-row');
    assert.match(await app.waitFor(() => document.querySelector('.msg.jump-target .msg-content')?.innerText.trim(), null, { what: 'the marked message' }), /A wading bird/);
    assert.equal(await app.evaluate(() => document.querySelectorAll('.modal-overlay').length), 0);
  });

  await t.test('instructions for the conversation are sent with its next message', async () => {
    await app.click('.chat-toolbar button[aria-label="Conversation instructions"]');
    await app.waitFor(() => !!document.querySelector('.modal-overlay textarea'), null, { what: 'the instructions dialog' });
    await app.evaluate(() => {
      const area = document.querySelector('.modal-overlay textarea');
      area.value = 'Answer in exactly four words.';
      area.dispatchEvent(new Event('input', { bubbles: true }));
    });
    await app.click('.modal-overlay .btn-primary');
    await app.waitFor(() => !document.querySelector('.modal-overlay'), null, { what: 'the dialog to close' });
    await ask('Where do herons nest?', 'High up in trees.');
    const sent = provider.requests.at(-1).messages.map((m) => m.content).join('\n');
    assert.match(sent, /Answer in exactly four words\./);
    // ...and are kept with the conversation (in the first line of its file)
    assert.match(fs.readFileSync(path.join(chatsDir, branch), 'utf8').split('\n')[0], /Answer in exactly four words\./);
  });

  await t.test('the history dialog lists the conversations; deleting one there removes it everywhere, its pin included', async () => {
    await app.click('.chat-toolbar button[aria-label="Chat history"]');
    await app.waitFor(() => document.querySelectorAll('.modal-overlay .search-results .list-row').length === 2, null, { what: 'both conversations in the history' });
    const rows = await app.evaluate(() => [...document.querySelectorAll('.modal-overlay .search-results .list-row .list-title')].map((el) => el.textContent));
    assert.match(rows[0], /^Herons, branched · current$/);
    // Delete the pinned, current conversation from the dialog
    await app.evaluate(() => {
      const row = [...document.querySelectorAll('.modal-overlay .search-results .list-row')].find((r) => r.textContent.includes('Herons, branched'));
      [...row.querySelectorAll('button')].at(-1).click();
    });
    await app.click('.modal-overlay .btn-danger');
    await app.waitFor((file) => !document.querySelector('.modal-overlay .btn-danger') && ![...document.querySelectorAll('#sidebar-list .conv-row')].some((r) => r.textContent.includes('Herons, branched')) && file, branch, {
      what: 'the conversation to go',
    });
    assert.ok(!fs.existsSync(path.join(chatsDir, branch)));
    assert.deepEqual(await app.evaluate(async () => (await import('./js/state.js')).state.settings.pinnedConversations), []);
    assert.equal(await app.evaluate(() => [...document.querySelectorAll('#sidebar-list .sidebar-section-title')].some((el) => el.textContent === 'Pinned')), false);
    await app.press('Escape');
  });

  await t.test('the remaining conversation is deleted from the sidebar menu, leaving a fresh one', async () => {
    await app.waitFor(() => !document.querySelector('.modal-overlay'), null, { what: 'no dialog open' });
    const [title] = await sidebarTitles();
    await sidebarMenu(title, 'Delete');
    await app.click('.modal-overlay .btn-danger');
    await app.waitFor((file) => !document.querySelector('.modal-overlay') && file, original, { what: 'the confirmation to close' });
    await app.waitFor(async (file) => (await import('./js/state.js')).state.currentChat?.file !== file, original, { what: 'another conversation to open' });
    assert.ok(!fs.existsSync(path.join(chatsDir, original)));
    assert.equal(await app.evaluate(() => document.querySelectorAll('#messages .msg').length), 0);
  });
});
