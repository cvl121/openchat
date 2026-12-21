// What the app does when something is wrong: a conversation it cannot show, a
// reply with nothing in it, a choice that is no longer one. Run with
// `npm run test:e2e`.

// Functions handed to evaluate() and waitFor() run in the app's window
/* global document */

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { makeDataFolder, startProvider, launchApp } from './harness.js';

const line = (value) => `${JSON.stringify(value)}\n`;
const hello = line({ name: 'User', is_user: true, mes: 'hello' });

/** Conversation files, oldest first: { name: text }. */
function seedConversations(dir, files) {
  const chats = path.join(dir, 'chats', 'Assistant');
  fs.mkdirSync(chats, { recursive: true });
  Object.entries(files).forEach(([name, text], i) => {
    const file = path.join(chats, name);
    fs.writeFileSync(file, text);
    const at = new Date(Date.UTC(2026, 0, 1 + i));
    fs.utimesSync(file, at, at);
  });
}

test('recovery: the app starts whatever the newest conversation holds', { timeout: 120_000 }, async (t) => {
  const shown = (app) =>
    app.evaluate(() => ({
      title: document.querySelector('.chat-title-text')?.textContent,
      messages: document.querySelectorAll('.msg').length,
      startError: document.querySelector('body > pre')?.textContent ?? null,
    }));
  const startOn = async (files) => {
    const dataDir = makeDataFolder((dir) => seedConversations(dir, files));
    const app = await launchApp(dataDir);
    t.after(async () => {
      await app.close();
      fs.rmSync(dataDir, { recursive: true, force: true });
    });
    return app;
  };

  await t.test('lines that are no messages, and a reply without a text', async () => {
    const app = await startOn({ 'odd.jsonl': `${line({ title: 'Odd lines' })}${hello}null\n${line({ name: 'Assistant', is_user: false })}` });
    assert.deepEqual(await shown(app), { title: 'Odd lines', messages: 2, startError: null });
  });

  await t.test('a file name the app would not have given it', { skip: process.platform === 'win32' }, async () => {
    const app = await startOn({ 'Is it 2:1?.jsonl': `${line({ title: 'Odd name' })}${hello}` });
    assert.deepEqual(await shown(app), { title: 'Odd name', messages: 1, startError: null });
  });

  await t.test('one that cannot be drawn is named, and the next one opens', async () => {
    const broken = line({ name: 'Assistant', is_user: false, mes: 'x', extra: { cost: {} } });
    const app = await startOn({ 'fine.jsonl': `${line({ title: 'Fine' })}${hello}`, 'broken.jsonl': `${line({ title: 'Broken' })}${broken}` });
    await app.waitFor(() => document.querySelector('.chat-title-text')?.textContent === 'Fine', null, { what: 'the older conversation' });
    assert.deepEqual(await shown(app), { title: 'Fine', messages: 1, startError: null });
    assert.match(await app.evaluate(() => document.querySelector('#toast').textContent), /Could not open “Broken”/);
  });
});

test('recovery: a blank reply, and a model that is no longer a choice', { timeout: 120_000 }, async (t) => {
  const provider = await startProvider();
  const dataDir = makeDataFolder();
  const app = await launchApp(dataDir);
  t.after(async () => {
    await app.close();
    await provider.close();
    fs.rmSync(dataDir, { recursive: true, force: true });
  });
  await app.useProvider(provider);
  const texts = () => app.evaluate(() => [...document.querySelectorAll('.msg .msg-content')].map((el) => el.textContent.trim()));
  const banner = (text) => app.waitFor((wanted) => document.querySelector('.error-banner')?.textContent.includes(wanted), text, { what: `the notice "${text}"` });

  await t.test('a blocked reply says so and leaves no blank message; Retry asks again', async () => {
    provider.reply = '';
    provider.finishReason = 'content_filter';
    await app.sendMessage('first question');
    await banner('blocked this reply (content_filter)');
    assert.deepEqual(await texts(), ['first question']);
    provider.reply = 'An answer.';
    provider.finishReason = 'stop';
    await app.click('.error-banner button', 'Retry');
    await app.waitFor(() => document.querySelectorAll('.msg').length === 2 && !document.querySelector('.send-btn.stop'), null, { what: 'the reply' });
    assert.deepEqual(await texts(), ['first question', 'An answer.']);
  });

  await t.test('regenerating into nothing keeps the reply there was', async () => {
    provider.reply = '';
    await app.click('button[aria-label^="Regenerate"]');
    await banner('empty reply');
    assert.deepEqual(await texts(), ['first question', 'An answer.']);
  });

  await t.test('the model switcher offers no agent while the agents are off', async () => {
    await app.evaluate(async () => {
      (await import('./js/state.js')).state.settings.recentModels = [
        { provider: 'claude-code', model: 'sonnet' },
        { provider: 'openrouter', model: 'some/model' },
      ];
    });
    await app.click('.model-chip');
    await app.waitFor(() => !!document.querySelector('.modal-box .list-row'), null, { what: 'the recent models' });
    const offered = await app.evaluate(() => [...document.querySelectorAll('.modal-box .list-title')].map((el) => el.textContent));
    assert.ok(offered.includes('some/model') && !offered.includes('sonnet'), JSON.stringify(offered));
  });
});
