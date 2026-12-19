// Command-line agents, end to end: the real app, with stand-in `claude` and
// `codex` programs first on its PATH. They answer in the real programs'
// stream formats and write down how they were started, which is what the
// steps check. Run with `npm run test:e2e`.
//
// One thing cannot be driven here: switching the agents on asks the user in a
// native dialog. The data folder therefore starts with them on, as it is
// after a user has confirmed; the question itself is covered by the unit
// tests (tests/cliAgents.test.js).

// Functions handed to evaluate() and waitFor() run in the app's window
/* global document, window */

import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { makeDataFolder, makeAgentPrograms, startProvider, launchApp } from './harness.js';

const posix = process.platform !== 'win32';

test('command-line agents: a reply from an installed program, start to finish', { timeout: 240_000, skip: !posix && 'the stand-in programs are scripts' }, async (t) => {
  const provider = await startProvider();
  const programs = makeAgentPrograms();
  const settingsFile = (dir) => path.join(dir, 'user', 'settings.json');
  const dataDir = makeDataFolder((dir) => {
    fs.writeFileSync(
      settingsFile(dir),
      JSON.stringify({ onboardingComplete: true, uiMode: 'advanced', developerMode: true, cliAgents: { enabled: true, dataAccess: false } })
    );
  });
  const env = { PATH: `${programs.dir}${path.delimiter}${process.env.PATH}` };
  let app = await launchApp(dataDir, { env });
  t.after(async () => {
    await app.close();
    await provider.close();
    fs.rmSync(dataDir, { recursive: true, force: true });
    fs.rmSync(programs.dir, { recursive: true, force: true });
  });

  const chatCalls = () => programs.calls().filter((call) => !/six words/.test(call.stdin));
  const replies = () => app.evaluate(() => [...document.querySelectorAll('.msg:not(.user) .msg-content')].map((el) => el.innerText.trim()));
  const openSettings = async (section) => {
    await app.click('#sidebar-nav .nav-btn');
    await app.click('.settings-nav button', section);
    await app.waitFor((title) => document.querySelector('.settings-content h2')?.textContent === title, section === 'API' ? 'AI Provider' : section === 'Developer' ? 'Developer Log' : section, {
      what: `Settings → ${section}`,
    });
  };
  const chooseProvider = async (label) => {
    await openSettings('API');
    await app.evaluate((wanted) => {
      const select = document.querySelector('.settings-content select');
      select.value = [...select.options].find((o) => o.textContent === wanted).value;
      select.dispatchEvent(new Event('change', { bubbles: true }));
    }, label);
  };
  const newChat = async () => {
    await app.click('.new-chat-btn');
    await app.waitFor(() => !!document.querySelector('#chat-input') && !document.querySelector('.msg'), null, { what: 'an empty conversation' });
  };
  const ask = async (question, expected) => {
    await app.sendMessage(question);
    await app.waitFor((text) => [...document.querySelectorAll('.msg:not(.user) .msg-content')].some((el) => el.innerText.includes(text)), expected, {
      what: `the reply "${expected}"`,
    });
    await app.waitFor(() => !document.querySelector('.send-btn.stop'), null, { what: 'the reply to finish' });
  };

  await t.test('Settings → Developer lists the programs that were found', async () => {
    await app.useProvider(provider);
    await openSettings('Developer');
    await app.waitFor(
      () => {
        const rows = [...document.querySelectorAll('.settings-content .document-list .list-row')].map((row) => row.innerText);
        return rows.length === 2 && rows.every((row) => row.includes('Found:')) ? rows : null;
      },
      null,
      { what: 'both programs to be found' }
    );
    const rows = await app.evaluate(() => [...document.querySelectorAll('.settings-content .document-list .list-row')].map((row) => row.innerText));
    assert.match(rows[0], /Claude Code\s+Found: 9\.9\.9 \(Stub Claude Code\) at .*claude/);
    assert.match(rows[1], /Codex CLI\s+Found: codex-cli 9\.9\.9-stub at .*codex/);
  });

  await t.test('Claude Code can be chosen as the provider; it asks for no key', async () => {
    await chooseProvider('Claude Code');
    await app.waitFor(() => /Found: 9\.9\.9/.test(document.querySelector('.settings-content').innerText), null, { what: 'the program line' });
    const page = await app.evaluate(() => document.querySelector('.settings-content').innerText);
    assert.match(page, /run “claude” in a terminal/);
    assert.equal(await app.evaluate(() => document.querySelectorAll('.settings-content input[type="password"]').length), 0);
    assert.equal(await app.evaluate(async () => (await import('./js/state.js')).state.settings.activeAPI), 'claude-code');
  });

  await t.test('a message is answered by the program, started read-only, with the message on standard input', async () => {
    await newChat();
    await ask('Is the heron a wading bird?', 'claude heard: Is the heron a wading bird?');
    assert.deepEqual(await replies(), ['claude heard: Is the heron a wading bird?']);
    assert.equal(provider.requests.length, 0, 'nothing went to the API provider');
    const [call] = chatCalls();
    assert.equal(call.program, 'claude');
    assert.equal(fs.realpathSync(call.cwd), fs.realpathSync(path.join(dataDir, 'agent-workspace')));
    assert.equal(call.args[call.args.indexOf('--tools') + 1], '');
    assert.ok(call.args.includes('--restricted'));
    assert.ok(!call.args.includes('--add-dir'));
    assert.match(call.args[call.args.indexOf('--system-prompt') + 1], /helpful assistant/);
    assert.equal(call.stdin, 'Is the heron a wading bird?');
    assert.equal(await app.evaluate(() => document.querySelector('.model-chip-label').textContent), 'Claude Code');
  });

  await t.test('the next message carries the conversation so far', async () => {
    await ask('And the egret?', 'claude heard: And the egret?');
    const call = chatCalls().at(-1);
    assert.match(call.stdin, /<conversation>\nUser: Is the heron a wading bird\?\n\nAssistant: claude heard: Is the heron a wading bird\?\n<\/conversation>/);
    assert.ok(call.stdin.endsWith('And the egret?'));
  });

  await t.test('Codex CLI answers the same way, in its own read-only mode', async () => {
    await chooseProvider('Codex CLI');
    await newChat();
    await ask('Is the stork one too?', 'codex heard: Is the stork one too?');
    const call = chatCalls().at(-1);
    assert.equal(call.program, 'codex');
    assert.deepEqual(call.args.slice(0, 6), ['exec', '--json', '--skip-git-repo-check', '--sandbox', 'read-only', '--ephemeral']);
    assert.equal(call.args.at(-1), '-');
    assert.ok(call.stdin.endsWith('Is the stork one too?'));
    assert.match(call.stdin, /^\[Instructions for this conversation\]\n/);
  });

  await t.test('the page cannot switch data access on by saving settings', async () => {
    await app.evaluate(async () => {
      const { state, saveSettingsNow } = await import('./js/state.js');
      state.settings.cliAgents = { enabled: true, dataAccess: true };
      await saveSettingsNow();
    });
    assert.deepEqual(JSON.parse(fs.readFileSync(settingsFile(dataDir), 'utf8')).cliAgents, { enabled: true, dataAccess: false });
    const status = await app.evaluate(() => window.tavern.agents.status());
    assert.equal(status.dataAccess, false);
  });

  await t.test('with data access confirmed, Claude Code may read the documents, the conversations and their attachments, and nothing else', async () => {
    await app.close();
    const settings = JSON.parse(fs.readFileSync(settingsFile(dataDir), 'utf8'));
    settings.cliAgents = { enabled: true, dataAccess: true };
    settings.activeAPI = 'claude-code';
    fs.writeFileSync(settingsFile(dataDir), JSON.stringify(settings));
    fs.mkdirSync(path.join(dataDir, 'documents'), { recursive: true });
    app = await launchApp(dataDir, { env });
    await newChat();
    await ask('What is in my notes?', 'claude heard: What is in my notes?');
    const call = chatCalls().at(-1);
    assert.equal(call.args[call.args.indexOf('--tools') + 1], 'Read,Glob,Grep');
    const at = call.args.indexOf('--add-dir');
    assert.deepEqual(call.args.slice(at + 1, at + 4).map((dir) => fs.realpathSync(dir)), [
      fs.realpathSync(path.join(dataDir, 'documents')),
      fs.realpathSync(path.join(dataDir, 'chats', 'Assistant')),
      fs.realpathSync(path.join(dataDir, 'uploads')),
    ]);
    assert.equal(call.args[at + 4], '--restricted');
    assert.match(call.args[call.args.indexOf('--system-prompt') + 1], /You may read \(never change\)/);
  });

  await t.test('an attached image is named to the program by where it is, not sent', async () => {
    const picture = path.join(programs.dir, 'heron.png');
    fs.writeFileSync(picture, Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==', 'base64'));
    const picked = await app.pickPath(picture);
    const stored = await app.evaluate(async (file) => {
      const upload = await window.tavern.files.importUpload(file);
      const { state } = await import('./js/state.js');
      const { addAttachment } = await import('./js/views/chat/session.js');
      addAttachment(state.currentChat.file, upload);
      return upload.file;
    }, picked);
    // The stand-in answers with the last line it was given: here, the line that names the file
    await ask('What bird is this?', 'claude heard: [Attached file: uploads/');
    const call = chatCalls().at(-1);
    assert.ok(call.stdin.includes(`What bird is this?\n\n[Attached file: uploads/${stored}]`));
    assert.ok(!call.stdin.includes('base64') && !call.stdin.includes('iVBOR'));
    assert.ok(fs.existsSync(path.join(dataDir, 'uploads', stored)));
    assert.match(call.args[call.args.indexOf('--system-prompt') + 1], /\[Attached file: uploads\/<name>\]/);
  });

  await t.test('switching the agents off takes them out of the provider list and back to an API provider', async () => {
    await openSettings('Developer');
    await app.evaluate(() => {
      const box = [...document.querySelectorAll('.settings-content label')].find((label) => label.textContent.includes('Allow command-line agents')).querySelector('input');
      box.click();
    });
    await app.waitFor(async () => (await window.tavern.agents.status()).enabled === false, null, { what: 'the agents to be off' });
    assert.deepEqual(JSON.parse(fs.readFileSync(settingsFile(dataDir), 'utf8')).cliAgents, { enabled: false, dataAccess: false });
    await openSettings('API');
    const options = await app.evaluate(() => [...document.querySelector('.settings-content select').options].map((o) => o.textContent));
    assert.ok(!options.includes('Claude Code') && !options.includes('Codex CLI'));
    assert.equal(await app.evaluate(async () => (await import('./js/state.js')).state.settings.activeAPI), 'openrouter');
    // Asked for an agent all the same, the main process starts nothing
    const before = programs.calls().length;
    const refusal = await app.evaluate(() =>
      window.tavern.llm.complete([{ role: 'user', content: 'hi' }], { provider: 'claude-code', params: {} }).then(
        () => 'answered',
        (err) => err.message
      )
    );
    assert.match(refusal, /switched off/);
    assert.equal(programs.calls().length, before);
  });
});
