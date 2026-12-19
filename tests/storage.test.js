import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { spawnSync } from 'node:child_process';
import {
  initStorage,
  loadSettings,
  saveSettings,
  createChat,
  loadChat,
  appendMessage,
  rewriteChat,
  listChats,
  searchChats,
  exportChatJSONL,
  importChatJSONL,
  importDataFolder,
  discardStoredKeys,
  migrateLegacyNames,
  flushChatWrites,
  hasPendingChatWrites,
  listPresets,
  savePreset,
  mapSTPreset,
  importUpload,
  exportUpload,
  saveUploadData,
  readUploadData,
  deleteChat,
  deletePreset,
  setCliAgents,
  sanitizeFilename,
  safeChild,
  DEFAULT_SETTINGS,
} from '../src/main/storage.js';

const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'etavern-test-'));
initStorage(tmp);
test.after(() => fs.rmSync(tmp, { recursive: true, force: true }));

test('settings: defaults on missing file, round-trip on save', () => {
  const fresh = loadSettings();
  assert.equal(fresh.activeAPI, 'openrouter');
  assert.equal(fresh.uiMode, 'regular');
  fresh.apiKeys.openrouter = 'sk-test';
  fresh.uiMode = 'advanced';
  saveSettings(fresh);
  const reloaded = loadSettings();
  assert.equal(reloaded.apiKeys.openrouter, 'sk-test');
  assert.equal(reloaded.uiMode, 'advanced');
  // New default fields merge into older settings files
  assert.equal(typeof reloaded.generationParams.temperature, 'number');
});

test('settings: feature defaults are present', () => {
  fs.rmSync(path.join(tmp, 'user', 'settings.json'), { force: true });
  const fresh = loadSettings();
  assert.deepEqual(fresh.pinnedConversations, []);
  assert.deepEqual(fresh.modelPricingCache, {});
  assert.equal(fresh.showCostEstimates, true);
});

test('chats: listChats cache stays fresh across append and rewrite', async () => {
  const { file } = createChat('CacheChar', 'User');
  const first = (await listChats('CacheChar')).find((c) => c.file === file);
  assert.equal(first.messageCount, 0);
  await appendMessage('CacheChar', file, { name: 'User', is_user: true, mes: 'hello cache' });
  const afterAppend = (await listChats('CacheChar')).find((c) => c.file === file);
  assert.equal(afterAppend.messageCount, 1);
  assert.equal(afterAppend.preview, 'hello cache');
  const meta = { ...afterAppend.metadata, title: 'Renamed' };
  await rewriteChat('CacheChar', file, meta, [{ name: 'User', is_user: true, mes: 'rewritten' }]);
  const afterRewrite = (await listChats('CacheChar')).find((c) => c.file === file);
  assert.equal(afterRewrite.metadata.title, 'Renamed');
  assert.equal(afterRewrite.preview, 'rewritten');
  // Unchanged files return the same cached entry object
  const again = (await listChats('CacheChar')).find((c) => c.file === file);
  assert.equal(again, afterRewrite);
});

test('settings: unread conversations default to empty and round-trip', () => {
  fs.rmSync(path.join(tmp, 'user', 'settings.json'), { force: true });
  const fresh = loadSettings();
  assert.deepEqual(fresh.unreadConversations, {});
  fresh.unreadConversations['Assistant/Assistant - 2026-08-11@10h30m00s.jsonl'] = true;
  saveSettings(fresh);
  const reloaded = loadSettings();
  assert.deepEqual(reloaded.unreadConversations, {
    'Assistant/Assistant - 2026-08-11@10h30m00s.jsonl': true,
  });
});

test('settings: an image-only provider cannot be the chat provider, but stays the image one', () => {
  fs.mkdirSync(path.join(tmp, 'user'), { recursive: true });
  fs.writeFileSync(
    path.join(tmp, 'user', 'settings.json'),
    JSON.stringify({ activeAPI: 'novelai', imageGen: { enabled: true, provider: 'novelai', model: '' } })
  );
  const s = loadSettings();
  assert.equal(s.activeAPI, 'openrouter');
  assert.equal(s.imageGen.provider, 'novelai');
  fs.rmSync(path.join(tmp, 'user', 'settings.json'), { force: true });
});

test('settings: NovelAI image options get defaults, and dropped sizes/samplers reset', () => {
  fs.mkdirSync(path.join(tmp, 'user'), { recursive: true });
  fs.writeFileSync(
    path.join(tmp, 'user', 'settings.json'),
    JSON.stringify({ imageGen: { enabled: true, provider: 'novelai', model: '', novelai: { size: 'nope', steps: 40, sampler: 'bogus' } } })
  );
  const s = loadSettings();
  assert.equal(s.imageGen.novelai.size, 'portrait');
  assert.equal(s.imageGen.novelai.sampler, 'k_euler_ancestral');
  assert.equal(s.imageGen.novelai.steps, 40); // user's valid value kept
  assert.equal(s.imageGen.novelai.scale, 5); // missing field filled from defaults
  assert.equal(s.imageGen.novelai.ucPreset, true);
  fs.rmSync(path.join(tmp, 'user', 'settings.json'), { force: true });
  // Settings files from before the option existed get the full default block
  assert.deepEqual(loadSettings().imageGen.novelai, DEFAULT_SETTINGS.imageGen.novelai);
});

test('settings: loaded objects never alias the shared defaults', () => {
  fs.rmSync(path.join(tmp, 'user', 'settings.json'), { force: true });
  const first = loadSettings();
  first.apiKeys.openrouter = 'polluted';
  first.pinnedConversations.push('x.jsonl');
  const second = loadSettings();
  assert.equal(second.apiKeys.openrouter, undefined);
  assert.deepEqual(second.pinnedConversations, []);
  assert.deepEqual(DEFAULT_SETTINGS.pinnedConversations, []);
});

test('chats: create, append, rewrite, list, search', async () => {
  const chat = createChat('Hero', 'User');
  assert.equal(chat.metadata.character_name, 'Hero');
  await appendMessage('Hero', chat.file, { name: 'User', is_user: true, mes: 'Hello world', send_date: '2026-01-01' });
  await appendMessage('Hero', chat.file, { name: 'Hero', is_user: false, mes: 'Greetings, traveler!', send_date: '2026-01-01' });
  let loaded = await loadChat('Hero', chat.file);
  assert.equal(loaded.messages.length, 2);

  loaded.messages[1].mes = 'Edited reply';
  loaded.messages[1].swipes = ['Edited reply', 'Alt reply'];
  await rewriteChat('Hero', chat.file, loaded.metadata, loaded.messages);
  loaded = await loadChat('Hero', chat.file);
  assert.equal(loaded.messages[1].mes, 'Edited reply');
  assert.deepEqual(loaded.messages[1].swipes, ['Edited reply', 'Alt reply']);

  const chats = await listChats('Hero');
  assert.equal(chats.length, 1);
  assert.equal(chats[0].messageCount, 2);

  const hits = await searchChats('hello', 'Hero');
  assert.equal(hits.length, 1);
  assert.equal(hits[0].index, 0);
  assert.equal(hits[0].file, chat.file);
  assert.equal(hits[0].title, ''); // the conversation's own title, when it has one
  // Without a folder name nothing is searched: there is no "every folder" scope
  assert.deepEqual(await searchChats('hello'), []);
  assert.deepEqual(await searchChats('hello', null), []);
  assert.equal((await searchChats('zzz-no-match', 'Hero')).length, 0);
});

test('settings: API keys encrypted at rest when secrets are provided', () => {
  const encrypt = (s) => Buffer.from(s, 'utf8').toString('base64');
  const decrypt = (s) => Buffer.from(s, 'base64').toString('utf8');
  initStorage(tmp, { encryptString: encrypt, decryptString: decrypt });
  const s = loadSettings();
  s.apiKeys.openai = 'sk-secret';
  saveSettings(s);
  const onDisk = JSON.parse(fs.readFileSync(path.join(tmp, 'user', 'settings.json'), 'utf8'));
  assert.equal(onDisk.apiKeys, undefined);
  assert.ok(!JSON.stringify(onDisk).includes('sk-secret'));
  const reloaded = loadSettings();
  assert.equal(reloaded.apiKeys.openai, 'sk-secret');
  initStorage(tmp); // restore plaintext mode for later tests
});

test('presets: default always present, ST field mapping', () => {
  let presets = listPresets();
  assert.equal(presets[0].name, 'Default');
  savePreset({ name: 'Creative', generationParams: { ...DEFAULT_SETTINGS.generationParams, temperature: 1.2 } });
  presets = listPresets();
  assert.equal(presets.find((p) => p.name === 'Creative').generationParams.temperature, 1.2);
  assert.throws(() => savePreset({ name: 'Default', generationParams: {} }));

  const mapped = mapSTPreset({ temp: 0.9, rep_pen: 1.1, genamt: 512, top_k: 40 });
  assert.equal(mapped.temperature, 0.9);
  assert.equal(mapped.repetition_penalty, 1.1);
  assert.equal(mapped.max_tokens, 512);
  assert.equal(mapped.top_k, 40);
  // No explicit context in the preset → auto context stays on
  assert.equal(mapped.context_size_auto, true);

  // An explicit ST context size means that context, not auto
  const withContext = mapSTPreset({ max_context: 32768 });
  assert.equal(withContext.context_size, 32768);
  assert.equal(withContext.context_size_auto, false);
});

test('uploads: import copies a file and classifies its kind', () => {
  const src = path.join(tmp, 'notes.md');
  fs.writeFileSync(src, '# hello');
  const info = importUpload(src);
  assert.equal(info.kind, 'text');
  assert.equal(info.mime, 'text/markdown');
  assert.equal(info.name, 'notes.md');
  assert.ok(fs.existsSync(path.join(tmp, 'uploads', info.file)));
  // Reading a text upload returns its contents
  assert.deepEqual(readUploadData(info.file), { kind: 'text', text: '# hello' });
});

test('uploads: data URL round-trips as an image', () => {
  const pixel =
    'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==';
  const info = saveUploadData('generated', pixel);
  assert.equal(info.kind, 'image');
  assert.equal(info.mime, 'image/png');
  assert.ok(info.file.endsWith('.png'));
  const back = readUploadData(info.file);
  assert.equal(back.kind, 'image');
  assert.equal(back.dataURL, pixel);
});

test('uploads: rejects non-data-URL payloads', () => {
  assert.throws(() => saveUploadData('x.png', 'not-a-data-url'), /data URL/);
});

test('settings: failed decryption never wipes the stored key blob', () => {
  const encrypt = (s) => Buffer.from(s, 'utf8').toString('base64');
  const decrypt = (s) => Buffer.from(s, 'base64').toString('utf8');
  initStorage(tmp, { encryptString: encrypt, decryptString: decrypt });
  const s = loadSettings();
  s.apiKeys = { openai: 'sk-keepme' };
  saveSettings(s);
  // Keychain locked/denied: decryption throws
  initStorage(tmp, {
    encryptString: encrypt,
    decryptString: () => {
      throw new Error('denied');
    },
  });
  const locked = loadSettings();
  assert.deepEqual(locked.apiKeys, {});
  assert.ok(locked.apiKeysEncrypted); // blob survived the load
  saveSettings(locked); // must not re-encrypt the empty map over the blob
  initStorage(tmp, { encryptString: encrypt, decryptString: decrypt });
  assert.equal(loadSettings().apiKeys.openai, 'sk-keepme');
  initStorage(tmp); // restore plaintext mode for later tests
});

test('chats: exported filenames are sanitized against traversal', async () => {
  await assert.rejects(() => exportChatJSONL('Hero', '../../user/settings.json', path.join(tmp, 'stolen.json')));
  assert.ok(!fs.existsSync(path.join(tmp, 'stolen.json')));
});

test('chats: SillyTavern JSONL import round-trips messages and swipes', async () => {
  const src = path.join(tmp, 'st-chat.jsonl');
  const lines = [
    { user_name: 'Traveler', character_name: 'Old Name', create_date: '2025-05-01', chat_metadata: { note: 'x' } },
    { name: 'Traveler', is_user: true, mes: 'Hello there', send_date: '2025-05-01' },
    { name: 'Old Name', is_user: false, mes: 'Well met', send_date: '2025-05-01', swipes: ['Well met', 'Greetings'], swipe_id: 1 },
  ];
  fs.writeFileSync(src, lines.map((l) => JSON.stringify(l)).join('\n') + '\n');
  const { file, badLines } = importChatJSONL('Hero', src);
  assert.equal(badLines, 0);
  const { metadata, messages } = await loadChat('Hero', file);
  assert.equal(metadata.character_name, 'Hero'); // rebound to the importing character
  assert.equal(metadata.user_name, 'Traveler');
  assert.deepEqual(metadata.chat_metadata, { note: 'x' });
  assert.equal(messages.length, 2);
  assert.equal(messages[0].mes, 'Hello there');
  assert.deepEqual(messages[1].swipes, ['Well met', 'Greetings']);
  assert.equal(messages[1].swipe_id, 1);

  // Headerless files (every line a message) are tolerated
  fs.writeFileSync(src, JSON.stringify({ name: 'X', is_user: true, mes: 'solo line' }) + '\n');
  const file2 = importChatJSONL('Hero', src).file;
  assert.equal((await loadChat('Hero', file2)).messages[0].mes, 'solo line');

  // A malformed line is skipped and reported; the rest of the chat survives
  fs.writeFileSync(
    src,
    JSON.stringify({ user_name: 'T', character_name: 'C', chat_metadata: {} }) + '\n' +
      JSON.stringify({ name: 'T', is_user: true, mes: 'kept 1' }) + '\n' +
      'truncated {"name": "T", "is_us\n' +
      JSON.stringify({ name: 'C', is_user: false, mes: 'kept 2' }) + '\n'
  );
  const tolerant = importChatJSONL('Hero', src);
  assert.equal(tolerant.badLines, 1);
  assert.deepEqual((await loadChat('Hero', tolerant.file)).messages.map((m) => m.mes), ['kept 1', 'kept 2']);

  // Entirely malformed files are still rejected
  fs.writeFileSync(src, 'not json at all\n');
  assert.throws(() => importChatJSONL('Hero', src), /JSONL/);
});

test('settings: no role-play or mode keys among the defaults', () => {
  for (const key of ['appMode', 'activePersonaId', 'characterPersonas', 'pinnedCharacters', 'systemPromptOverride', 'reminderPrompt', 'lastCharacterFilename']) {
    assert.ok(!(key in DEFAULT_SETTINGS), key);
  }
  assert.equal(DEFAULT_SETTINGS.requestImageOutput, false);
});

test('uploads: exportUpload copies the file to a chosen destination', () => {
  const info = saveUploadData('to-export.png',
    'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==');
  const dest = path.join(tmp, 'exported-copy.png');
  exportUpload(info.file, dest);
  assert.ok(fs.existsSync(dest));
  assert.deepEqual(fs.readFileSync(dest).subarray(0, 4), Buffer.from([0x89, 0x50, 0x4e, 0x47]));
});

test('filenames: dot names and traversal never escape their folder', async () => {
  assert.equal(sanitizeFilename('.'), 'Unnamed');
  assert.equal(sanitizeFilename('..'), 'Unnamed');
  assert.equal(sanitizeFilename(''), 'Unnamed');
  assert.equal(sanitizeFilename('  '), 'Unnamed');
  assert.equal(sanitizeFilename(null), 'Unnamed');
  // Slashes are neutralized, so "../x" becomes a plain sibling-free name
  assert.equal(sanitizeFilename('../x'), '.._x');

  // The path guard is the second layer: anything that still resolves outside
  // its parent (or onto the parent itself) throws.
  const parent = path.join(tmp, 'chats');
  assert.throws(() => safeChild(parent, '..'));
  assert.throws(() => safeChild(parent, '.'));
  assert.throws(() => safeChild(parent, ''));
  assert.throws(() => safeChild(parent, '../user/settings.json'));
  assert.throws(() => safeChild(parent, 'Hero/../../user/settings.json'));
  assert.throws(() => safeChild(parent, path.join(tmp, 'user', 'settings.json'))); // absolute
  assert.equal(safeChild(parent, 'Hero'), path.join(parent, 'Hero'));
  assert.equal(safeChild(parent, '.._x'), path.join(parent, '.._x'));

  // End to end: hostile names reach the delete/export paths without touching
  // anything outside their folder.
  const settings = path.join(tmp, 'user', 'settings.json');
  saveSettings(loadSettings());
  const before = fs.readFileSync(settings, 'utf8');
  await deleteChat('..', '../user/settings.json');
  await deleteChat('Hero', '../../user/settings.json');
  await deletePreset('../user/settings');
  assert.throws(() => exportUpload('../user/settings.json', path.join(tmp, 'stolen.json')), /ENOENT/);
  assert.equal(fs.readFileSync(settings, 'utf8'), before);
  assert.ok(!fs.existsSync(path.join(tmp, 'stolen.json')));
});

test('settings: a corrupt settings.json is quarantined and its key blob survives', () => {
  const encrypt = (s) => Buffer.from(s, 'utf8').toString('base64');
  const decrypt = (s) => Buffer.from(s, 'base64').toString('utf8');
  const file = path.join(tmp, 'user', 'settings.json');
  initStorage(tmp, { encryptString: encrypt, decryptString: decrypt });
  const s = loadSettings();
  s.apiKeys = { openai: 'sk-survivor' };
  s.uiMode = 'advanced';
  saveSettings(s);
  const blob = JSON.parse(fs.readFileSync(file, 'utf8')).apiKeysEncrypted;
  // Truncate the file mid-way: valid blob, invalid JSON
  const good = fs.readFileSync(file, 'utf8');
  const corrupt = good.slice(0, good.lastIndexOf('}')) + ',\n  "trailing": ';
  fs.writeFileSync(file, corrupt);
  const listBackups = () => fs.readdirSync(path.join(tmp, 'user')).filter((f) => f.startsWith('settings.json.corrupt-'));

  // Keychain unavailable: the salvaged blob is kept verbatim and marked
  initStorage(tmp, { encryptString: encrypt, decryptString: () => { throw new Error('denied'); } });
  const locked = loadSettings();
  assert.equal(locked.uiMode, 'regular'); // defaults for everything else
  assert.equal(locked.apiKeysEncrypted, blob);
  assert.equal(locked.apiKeysDecryptFailed, true);
  assert.deepEqual(locked.apiKeys, {});
  assert.equal(listBackups().length, 1);
  // Re-reading the same corrupt file does not pile up more backups
  loadSettings();
  assert.equal(listBackups().length, 1);
  // Saving (even with a new key typed in) keeps the undecrypted blob intact
  locked.apiKeys = { gemini: 'new-key' };
  saveSettings(locked);
  initStorage(tmp, { encryptString: encrypt, decryptString: decrypt });
  assert.equal(loadSettings().apiKeys.openai, 'sk-survivor');

  // Keychain available: the keys come straight back out of the corrupt file,
  // unflagged — there is nothing for the user to discard
  fs.writeFileSync(file, corrupt);
  const recovered = loadSettings();
  assert.equal(recovered.apiKeys.openai, 'sk-survivor');
  assert.equal(recovered.apiKeysDecryptFailed, undefined);
  assert.equal(recovered.apiKeysEncrypted, undefined);
  saveSettings(recovered);
  assert.equal(loadSettings().apiKeys.openai, 'sk-survivor');

  for (const b of listBackups()) fs.rmSync(path.join(tmp, 'user', b));
  initStorage(tmp);
});

test('settings: discardStoredKeys drops only a blob that cannot be decrypted', () => {
  const encrypt = (s) => Buffer.from(s, 'utf8').toString('base64');
  const decrypt = (s) => Buffer.from(s, 'base64').toString('utf8');
  const denied = () => { throw new Error('denied'); };
  initStorage(tmp, { encryptString: encrypt, decryptString: decrypt });
  const s = loadSettings();
  s.apiKeys = { openai: 'sk-old' };
  s.uiMode = 'advanced';
  saveSettings(s);

  // A blob that still decrypts is not touched
  assert.equal(discardStoredKeys().apiKeys.openai, 'sk-old');

  initStorage(tmp, { encryptString: encrypt, decryptString: denied });
  assert.equal(loadSettings().apiKeysDecryptFailed, true);
  const fresh = discardStoredKeys();
  assert.equal(fresh.apiKeysDecryptFailed, undefined);
  assert.equal(fresh.apiKeysEncrypted, undefined);
  assert.deepEqual(fresh.apiKeys, {});
  assert.equal(fresh.uiMode, 'advanced'); // every other setting survives

  // Keys typed afterwards are stored again
  initStorage(tmp, { encryptString: encrypt, decryptString: decrypt });
  const next = loadSettings();
  next.apiKeys = { gemini: 'typed-after-discard' };
  saveSettings(next);
  assert.deepEqual(loadSettings().apiKeys, { gemini: 'typed-after-discard' });

  // Plaintext mode with a leftover blob: same escape hatch
  initStorage(tmp);
  assert.equal(loadSettings().apiKeysDecryptFailed, true);
  assert.equal(discardStoredKeys().apiKeysDecryptFailed, undefined);
  fs.rmSync(path.join(tmp, 'user', 'settings.json'), { force: true });
});

test('settings: a new key entered while the keychain is locked never replaces the blob', () => {
  const encrypt = (s) => Buffer.from(s, 'utf8').toString('base64');
  const decrypt = (s) => Buffer.from(s, 'base64').toString('utf8');
  initStorage(tmp, { encryptString: encrypt, decryptString: decrypt });
  const s = loadSettings();
  s.apiKeys = { openai: 'sk-keepme', claude: 'sk-me-too' };
  saveSettings(s);
  initStorage(tmp, { encryptString: encrypt, decryptString: () => { throw new Error('denied'); } });
  const locked = loadSettings();
  assert.equal(locked.apiKeysDecryptFailed, true);
  locked.apiKeys = { gemini: 'typed-while-locked' };
  saveSettings(locked); // must not encrypt {gemini} over {openai, claude}
  initStorage(tmp, { encryptString: encrypt, decryptString: decrypt });
  const back = loadSettings();
  assert.equal(back.apiKeys.openai, 'sk-keepme');
  assert.equal(back.apiKeys.claude, 'sk-me-too');
  assert.equal(back.apiKeysDecryptFailed, undefined);
  initStorage(tmp);
});

test('importDataFolder: copies assistant chats and presets only, and skips files that already exist locally', async () => {
  const src = fs.mkdtempSync(path.join(os.tmpdir(), 'etavern-import-src-'));
  try {
    for (const sub of ['characters', 'worlds', 'presets', 'user', path.join('chats', 'Imp'), path.join('chats', 'Assistant')]) {
      fs.mkdirSync(path.join(src, sub), { recursive: true });
    }
    fs.writeFileSync(path.join(src, 'characters', 'Imp.png'), 'not read');
    fs.writeFileSync(path.join(src, 'worlds', 'imp-world.json'), JSON.stringify({ name: 'Imp World', entries: {} }));
    fs.writeFileSync(path.join(src, 'user', 'personas.json'), JSON.stringify([{ id: 'p', name: 'Imp Persona' }]));
    fs.writeFileSync(path.join(src, 'presets', 'imp-preset.json'), JSON.stringify({ name: 'Imp Preset', generationParams: {} }));
    fs.writeFileSync(path.join(src, 'chats', 'Imp', 'imp.jsonl'), `${JSON.stringify({ character_name: 'Imp' })}\n`);
    fs.writeFileSync(path.join(src, 'chats', 'Assistant', 'talk.jsonl'), `${JSON.stringify({ character_name: 'Assistant', title: 'theirs' })}\n`);
    const first = await importDataFolder(src);
    assert.deepEqual(first, { chats: 1, presets: 1, uploads: 0, documents: 0, skipped: 0 });
    // Role-play data in the source is not brought across
    for (const gone of ['characters', 'worlds', path.join('chats', 'Imp'), path.join('user', 'personas.json')]) {
      assert.ok(!fs.existsSync(path.join(tmp, gone)), gone);
    }
    // A newer local edit must survive a second import of the same folder
    const local = path.join(tmp, 'chats', 'Assistant', 'talk.jsonl');
    fs.writeFileSync(local, `${JSON.stringify({ character_name: 'Assistant', title: 'mine' })}\n`);
    const second = await importDataFolder(src);
    assert.deepEqual(second, { chats: 0, presets: 0, uploads: 0, documents: 0, skipped: 2 });
    assert.equal(JSON.parse(fs.readFileSync(local, 'utf8').split('\n')[0]).title, 'mine');
    fs.rmSync(local);
    await deletePreset('imp-preset');
  } finally {
    fs.rmSync(src, { recursive: true, force: true });
  }
});

test('leftover role-play data: startup, migration and search never touch it', async () => {
  // What a data folder from before the split can hold. The chat folder has a
  // name the old startup migration would have renamed.
  const left = {
    card: path.join(tmp, 'characters', 'Old Friend.png'),
    world: path.join(tmp, 'worlds', 'Lore.json'),
    avatar: path.join(tmp, 'User Avatars', 'me.png'),
    personas: path.join(tmp, 'user', 'personas.json'),
    chat: path.join(tmp, 'chats', 'Old Friend', 'chat.jsonl'),
    archived: path.join(tmp, 'chats', '_archived', 'Gone', 'chat.jsonl'),
  };
  for (const file of Object.values(left)) {
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, `${JSON.stringify({ character_name: 'Old Friend' })}\n${JSON.stringify({ name: 'Old Friend', mes: 'leftover-marker' })}\n`);
  }
  const snapshot = () => Object.values(left).map((file) => [fs.readFileSync(file, 'utf8'), fs.statSync(file).mtimeMs]);
  const before = snapshot();

  migrateLegacyNames();
  initStorage(tmp);
  assert.deepEqual(snapshot(), before);
  // Not listed, not found: the assistant's folder is the only one searched
  assert.deepEqual(await searchChats('leftover-marker', 'Assistant'), []);
  assert.deepEqual(await searchChats('leftover-marker'), []);
  assert.equal((await listChats('Assistant')).some((c) => c.file === 'chat.jsonl'), false);
  assert.deepEqual(snapshot(), before);
  for (const dir of ['characters', 'worlds', 'User Avatars', path.join('chats', 'Old Friend'), path.join('chats', '_archived')]) {
    fs.rmSync(path.join(tmp, dir), { recursive: true, force: true });
  }
  fs.rmSync(left.personas);
});

test('startup creates only the folders this app uses', () => {
  const fresh = fs.mkdtempSync(path.join(os.tmpdir(), 'etavern-fresh-'));
  try {
    initStorage(fresh);
    assert.deepEqual(fs.readdirSync(fresh).sort(), ['chats', 'presets', 'uploads', 'user']);
  } finally {
    initStorage(tmp);
    fs.rmSync(fresh, { recursive: true, force: true });
  }
});

test('startup migration: preset names the old sanitizer allowed are renamed, never overwritten', (t) => {
  const presets = path.join(tmp, 'presets');
  fs.writeFileSync(path.join(presets, 'legacy..json'), JSON.stringify({ name: 'legacy.', generationParams: {} }));
  if (!fs.readdirSync(presets).includes('legacy..json')) {
    fs.rmSync(path.join(presets, 'legacy.json'), { force: true });
    t.skip('this filesystem drops trailing dots itself');
    return;
  }
  fs.writeFileSync(path.join(presets, 'taken..json'), JSON.stringify({ name: 'taken.', generationParams: { temperature: 0.1 } }));
  fs.writeFileSync(path.join(presets, 'taken.json'), JSON.stringify({ name: 'taken', generationParams: { temperature: 0.9 } }));

  migrateLegacyNames();
  assert.ok(fs.existsSync(path.join(presets, 'legacy.json')));
  assert.ok(!fs.readdirSync(presets).includes('legacy..json'));
  // Target taken: both files stay exactly as they were
  assert.equal(JSON.parse(fs.readFileSync(path.join(presets, 'taken..json'), 'utf8')).generationParams.temperature, 0.1);
  assert.equal(JSON.parse(fs.readFileSync(path.join(presets, 'taken.json'), 'utf8')).generationParams.temperature, 0.9);

  // Idempotent, and part of every startup
  const snapshot = () => fs.readdirSync(presets).sort();
  const before = snapshot();
  migrateLegacyNames();
  initStorage(tmp);
  assert.deepEqual(snapshot(), before);
  for (const file of ['legacy.json', 'taken..json', 'taken.json']) fs.rmSync(path.join(presets, file));
});

test('chats: writes to a chat deleted this session are dropped instead of recreating it', async () => {
  const msg = { name: 'User', is_user: true, mes: 'late write' };
  const chat = createChat('Tomb', 'User');
  const full = path.join(tmp, 'chats', 'Tomb', chat.file);
  await appendMessage('Tomb', chat.file, msg);
  await deleteChat('Tomb', chat.file);
  // A compression or generation still in flight finishes by persisting
  assert.equal(await rewriteChat('Tomb', chat.file, { ...chat.metadata, summary: { text: 's' } }, [msg]), true);
  assert.equal(await appendMessage('Tomb', chat.file, msg), true);
  assert.ok(!fs.existsSync(full));
  assert.equal((await listChats('Tomb')).length, 0);

  // New chats, branches (create + rewrite) and imports are unaffected
  const branch = createChat('Tomb', 'User');
  await rewriteChat('Tomb', branch.file, { ...branch.metadata, title: 'Branch' }, [msg]);
  await appendMessage('Tomb', branch.file, msg);
  const src = path.join(tmp, 'tomb-import.jsonl');
  fs.writeFileSync(src, `${JSON.stringify({ user_name: 'U', character_name: 'Tomb' })}\n${JSON.stringify(msg)}\n`);
  const imported = importChatJSONL('Tomb', src);
  await appendMessage('Tomb', imported.file, msg);
  const listed = await listChats('Tomb');
  assert.equal(listed.find((c) => c.file === branch.file).messageCount, 2);
  assert.equal(listed.find((c) => c.file === imported.file).messageCount, 2);
});

test('chats: append never fuses onto a partial line or writes a headerless file', async () => {
  const dir = path.join(tmp, 'chats', 'Crashy');
  fs.mkdirSync(dir, { recursive: true });
  // A crash mid-append left the last line unterminated
  fs.writeFileSync(
    path.join(dir, 'torn.jsonl'),
    `${JSON.stringify({ character_name: 'Crashy' })}\n${JSON.stringify({ name: 'User', mes: 'whole' })}\n{"name":"Crashy","mes":"cut o`
  );
  await appendMessage('Crashy', 'torn.jsonl', { name: 'User', is_user: true, mes: 'after the crash' });
  const torn = await loadChat('Crashy', 'torn.jsonl');
  assert.deepEqual(torn.messages.map((m) => m.mes), ['whole', 'after the crash']);
  assert.equal(torn.badLines, 1); // the torn line is reported, not silently gone

  // A file that vanished from under an open chat comes back with a header
  // line, so the first message is not read as the chat's metadata
  await appendMessage('Crashy', 'vanished.jsonl', { name: 'User', is_user: true, mes: 'first' });
  const vanished = await loadChat('Crashy', 'vanished.jsonl');
  assert.deepEqual(vanished.metadata, {});
  assert.deepEqual(vanished.messages.map((m) => m.mes), ['first']);
  assert.equal(vanished.badLines, 0);
});

test('chats: a list taken while an append is in flight does not double-count it', async () => {
  const chat = createChat('Racer', 'User');
  await listChats('Racer'); // prime the cache
  const pending = appendMessage('Racer', chat.file, { name: 'User', is_user: true, mes: 'one' });
  // Hold the event loop so the worker finishes the write before its reply is handled
  const until = Date.now() + 150;
  while (Date.now() < until);
  const [mid] = await Promise.all([listChats('Racer'), pending]);
  assert.equal(mid[0].messageCount, 1);
  assert.equal((await listChats('Racer'))[0].messageCount, 1);
  await appendMessage('Racer', chat.file, { name: 'User', is_user: true, mes: 'two' });
  assert.equal((await listChats('Racer'))[0].messageCount, 2);
});

test('chats: flushChatWrites waits for queued writes, within its bound', async () => {
  const chat = createChat('Flusher', 'User');
  const messages = Array.from({ length: 200 }, (_, i) => ({ name: 'User', is_user: true, mes: `message ${i}` }));
  const write = rewriteChat('Flusher', chat.file, chat.metadata, messages);
  assert.equal(hasPendingChatWrites(), true);
  await flushChatWrites(5000);
  assert.equal(hasPendingChatWrites(), false);
  const onDisk = fs.readFileSync(path.join(tmp, 'chats', 'Flusher', chat.file), 'utf8').trim().split('\n');
  assert.equal(onDisk.length, 201);
  await write;
  // Nothing queued: returns at once, and a zero bound never hangs
  await flushChatWrites(0);
});

test('uploads: an oversized file is rejected before it is read', () => {
  const big = path.join(tmp, 'huge.bin');
  fs.writeFileSync(big, '');
  fs.truncateSync(big, 26 * 1024 * 1024); // sparse — no real 26 MB on disk
  assert.throws(() => importUpload(big), /too large/i);
  fs.rmSync(big);
});

test('uploads: only provider-readable image formats count as images; PDFs read back as files to send', () => {
  const svg = saveUploadData('drawing.svg', `data:image/svg+xml;base64,${Buffer.from('<svg/>').toString('base64')}`);
  assert.equal(svg.kind, 'text'); // sent as its markup, never as an image part
  assert.deepEqual(readUploadData(svg.file), { kind: 'text', text: '<svg/>' });
  const bmp = saveUploadData('scan.bmp', 'data:image/bmp;base64,Qk0=');
  assert.equal(bmp.kind, 'file');
  assert.deepEqual(readUploadData(bmp.file), { kind: 'file' });
  const pdf = saveUploadData('paper.pdf', 'data:application/pdf;base64,JVBERi0=');
  assert.equal(pdf.kind, 'file');
  assert.deepEqual(readUploadData(pdf.file), { kind: 'pdf', dataURL: 'data:application/pdf;base64,JVBERi0=' });
});

test('importDataFolder: brings the uploads its conversations attach, and nothing else from uploads/', async () => {
  const src = fs.mkdtempSync(path.join(os.tmpdir(), 'etavern-import-uploads-'));
  try {
    fs.mkdirSync(path.join(src, 'chats', 'Assistant'), { recursive: true });
    fs.mkdirSync(path.join(src, 'uploads'));
    const attach = (file) => ({ name: 'User', is_user: true, mes: 'look', extra: { attachments: [{ file, name: file, kind: 'image' }] } });
    fs.writeFileSync(
      path.join(src, 'chats', 'Assistant', 'pics.jsonl'),
      [{}, attach('kept-1.png'), attach('missing-2.png'), attach('../escape.png')].map((l) => JSON.stringify(l)).join('\n') + '\n'
    );
    fs.writeFileSync(path.join(src, 'uploads', 'kept-1.png'), 'image bytes');
    fs.writeFileSync(path.join(src, 'uploads', 'unreferenced.png'), 'someone else\'s');
    fs.writeFileSync(path.join(src, 'escape.png'), 'outside uploads');
    const first = await importDataFolder(src);
    assert.deepEqual(first, { chats: 1, presets: 0, uploads: 1, documents: 0, skipped: 0 });
    assert.equal(fs.readFileSync(path.join(tmp, 'uploads', 'kept-1.png'), 'utf8'), 'image bytes');
    assert.ok(!fs.existsSync(path.join(tmp, 'uploads', 'unreferenced.png')));
    assert.ok(!fs.existsSync(path.join(tmp, 'escape.png')));
    // A conversation imported earlier without its files gets them on a second import
    fs.rmSync(path.join(tmp, 'uploads', 'kept-1.png'));
    const second = await importDataFolder(src);
    assert.deepEqual(second, { chats: 0, presets: 0, uploads: 1, documents: 0, skipped: 1 });
    await deleteChat('Assistant', 'pics.jsonl');
  } finally {
    fs.rmSync(src, { recursive: true, force: true });
  }
});

test('chats: a damaged or missing header line does not hide the conversation', async () => {
  const dir = path.join(tmp, 'chats', 'Headers');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'damaged.jsonl'), '{"user_name":"U","chat_met\n{"name":"A","mes":"still here"}\n');
  const damaged = await loadChat('Headers', 'damaged.jsonl');
  assert.deepEqual(damaged.metadata, {});
  assert.deepEqual(damaged.messages.map((m) => m.mes), ['still here']);
  assert.equal(damaged.badLines, 1);
  // No header at all: the first line is a message, not metadata
  fs.writeFileSync(path.join(dir, 'headerless.jsonl'), '{"name":"A","mes":"first"}\n{"name":"B","mes":"second"}\n');
  const headerless = await loadChat('Headers', 'headerless.jsonl');
  assert.deepEqual(headerless.messages.map((m) => m.mes), ['first', 'second']);
  const listed = await listChats('Headers');
  assert.deepEqual(listed.map((c) => c.file).sort(), ['damaged.jsonl', 'headerless.jsonl']);
  assert.equal(listed.find((c) => c.file === 'headerless.jsonl').messageCount, 2);
});

test('search: a line that is not a message does not end the scan of its conversation', async () => {
  const dir = path.join(tmp, 'chats', 'Oddlines');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, 'odd.jsonl'), '{}\nnull\n"text"\n{"name":"A","mes":42}\n{"name":"A","mes":"oddline-needle here"}\n');
  const hits = await searchChats('oddline-needle', 'Oddlines');
  assert.equal(hits.length, 1);
  assert.equal(hits[0].index, 1); // as the conversation is loaded: null and "text" are no messages
});

test('importDataFolder: brings the library documents, text files only, and never the index', async () => {
  const src = fs.mkdtempSync(path.join(os.tmpdir(), 'etavern-import-docs-'));
  try {
    fs.mkdirSync(path.join(src, 'documents'));
    fs.mkdirSync(path.join(src, 'index'));
    fs.writeFileSync(path.join(src, 'documents', 'handbook.md'), 'theirs');
    fs.writeFileSync(path.join(src, 'documents', 'Notes.TXT'), 'notes');
    fs.writeFileSync(path.join(src, 'documents', 'scan.pdf'), '%PDF'); // not a library format
    fs.writeFileSync(path.join(src, 'documents', '.DS_Store'), 'x');
    fs.mkdirSync(path.join(src, 'documents', 'nested.md')); // a folder, whatever its name
    fs.writeFileSync(path.join(src, 'index', 'memory.db'), 'their index');
    const first = await importDataFolder(src);
    assert.deepEqual(first, { chats: 0, presets: 0, uploads: 0, documents: 2, skipped: 0 });
    assert.deepEqual(fs.readdirSync(path.join(tmp, 'documents')).sort(), ['Notes.TXT', 'handbook.md']);
    assert.ok(!fs.existsSync(path.join(tmp, 'index')));
    // A document already here is kept as it is, and counted as skipped
    fs.writeFileSync(path.join(tmp, 'documents', 'handbook.md'), 'mine');
    const second = await importDataFolder(src);
    assert.deepEqual(second, { chats: 0, presets: 0, uploads: 0, documents: 0, skipped: 2 });
    assert.equal(fs.readFileSync(path.join(tmp, 'documents', 'handbook.md'), 'utf8'), 'mine');
  } finally {
    fs.rmSync(src, { recursive: true, force: true });
    fs.rmSync(path.join(tmp, 'documents'), { recursive: true, force: true });
  }
});

test('settings: recall is off until turned on, and its options survive an older settings file', () => {
  fs.rmSync(path.join(tmp, 'user', 'settings.json'), { force: true });
  assert.deepEqual(loadSettings().memory, { enabled: false, conversations: true, documents: true });
  const settings = loadSettings();
  settings.memory = { enabled: true }; // written before an option existed
  saveSettings(settings);
  assert.deepEqual(loadSettings().memory, { enabled: true, conversations: true, documents: true });
  fs.rmSync(path.join(tmp, 'user', 'settings.json'), { force: true });
});

test('a conversation deleted and then brought back by a data folder import takes writes again', async () => {
  // The delete leaves a marker so that a reply still streaming cannot bring
  // the file back; the import must take that marker off, or every later
  // message would be dropped without a word
  const chat = createChat('Assistant', 'User');
  await appendMessage('Assistant', chat.file, { name: 'User', is_user: true, mes: 'before', send_date: '' });
  const src = fs.mkdtempSync(path.join(os.tmpdir(), 'etavern-import-back-'));
  try {
    fs.mkdirSync(path.join(src, 'chats', 'Assistant'), { recursive: true });
    fs.copyFileSync(path.join(tmp, 'chats', 'Assistant', chat.file), path.join(src, 'chats', 'Assistant', chat.file));
    await deleteChat('Assistant', chat.file);
    await appendMessage('Assistant', chat.file, { name: 'User', is_user: true, mes: 'dropped', send_date: '' });
    assert.ok(!fs.existsSync(path.join(tmp, 'chats', 'Assistant', chat.file)));

    assert.equal((await importDataFolder(src)).chats, 1);
    await appendMessage('Assistant', chat.file, { name: 'User', is_user: true, mes: 'after', send_date: '' });
    assert.deepEqual((await loadChat('Assistant', chat.file)).messages.map((m) => m.mes), ['before', 'after']);
    assert.equal((await listChats('Assistant')).find((c) => c.file === chat.file).messageCount, 2);
  } finally {
    fs.rmSync(src, { recursive: true, force: true });
    await deleteChat('Assistant', chat.file);
  }
});

test('a conversation file is one whatever the case of its extension', async () => {
  const dir = path.join(tmp, 'chats', 'Cased');
  fs.mkdirSync(dir, { recursive: true });
  const header = JSON.stringify({ user_name: 'User', character_name: 'Cased', title: 'Upper' });
  fs.writeFileSync(path.join(dir, 'Old.JSONL'), `${header}\n${JSON.stringify({ name: 'User', is_user: true, mes: 'quokka', send_date: '' })}\n`);
  assert.deepEqual((await listChats('Cased')).map((c) => c.file), ['Old.JSONL']);
  const hits = await searchChats('quokka', 'Cased');
  assert.deepEqual(hits.map((h) => [h.file, h.title]), [['Old.JSONL', 'Upper']]);
});

test('chats: what is no message is left out of a loaded conversation, and a message without a text gets an empty one', async () => {
  const dir = path.join(tmp, 'chats', 'Damaged');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(
    path.join(dir, 'odd.jsonl'),
    '{"title":"T"}\n{"name":"User","is_user":true,"mes":"hello"}\nnull\n7\n"text"\n[1]\n{"name":"A","mes":42}\n{"name":"A","is_user":false}\n'
  );
  const { metadata, messages, badLines } = await loadChat('Damaged', 'odd.jsonl');
  assert.equal(metadata.title, 'T');
  assert.deepEqual(messages.map((m) => m.mes), ['hello', '42', '']);
  assert.equal(badLines, 4);
});

test('chats: a file is found under the name the list has for it', { skip: process.platform === 'win32' && 'no such name can exist there' }, async () => {
  const name = 'Is it 2:1?.jsonl';
  const dir = path.join(tmp, 'chats', 'Named');
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, name), '{"title":"T"}\n{"name":"User","is_user":true,"mes":"first"}\n');
  assert.deepEqual((await listChats('Named')).map((c) => c.file), [name]);
  const chat = await loadChat('Named', name);
  await appendMessage('Named', name, { name: 'User', is_user: true, mes: 'second' });
  assert.deepEqual((await loadChat('Named', name)).messages.map((m) => m.mes), ['first', 'second']);
  await rewriteChat('Named', name, chat.metadata, chat.messages);
  assert.deepEqual(fs.readdirSync(dir), [name]); // no second file under a cleaned-up name
  await deleteChat('Named', name);
  await appendMessage('Named', name, { name: 'User', is_user: true, mes: 'late' });
  assert.deepEqual(fs.readdirSync(dir), []);
});

test('chats: a conversation put back from the trash in the same session takes writes again', async () => {
  const chat = createChat('Restored', 'User');
  const full = path.join(tmp, 'chats', 'Restored', chat.file);
  const copy = fs.readFileSync(full);
  await deleteChat('Restored', chat.file);
  await appendMessage('Restored', chat.file, { name: 'User', is_user: true, mes: 'late' });
  assert.ok(!fs.existsSync(full)); // still dropped while the file is gone
  fs.writeFileSync(full, copy);
  await appendMessage('Restored', chat.file, { name: 'User', is_user: true, mes: 'after' });
  assert.deepEqual((await loadChat('Restored', chat.file)).messages.map((m) => m.mes), ['after']);
});

test('chats: an exported conversation comes back with its title, instructions, model and summary', async () => {
  const chat = createChat('Trip', 'User');
  const own = {
    title: 'My title',
    authorsNote: { text: 'Answer in French', depth: 2 },
    model: { provider: 'openai', model: 'gpt-4o' },
    summary: { text: 'S', upToIndex: 1 },
  };
  await rewriteChat('Trip', chat.file, { ...chat.metadata, ...own }, [
    { name: 'User', is_user: true, mes: 'hi' },
    { name: 'A', is_user: false, mes: 'hello' },
  ]);
  const out = path.join(tmp, 'trip.jsonl');
  await exportChatJSONL('Trip', chat.file, out);
  const pickOwn = ({ title, authorsNote, model, summary }) => ({ title, authorsNote, model, summary });
  assert.deepEqual(pickOwn((await loadChat('Trip', importChatJSONL('Trip', out).file)).metadata), own);

  // A line that was left out shifts the messages the summary counts; the rest still holds
  fs.writeFileSync(out, fs.readFileSync(out, 'utf8').replace('\n', '\nbroken\n'));
  const partial = (await loadChat('Trip', importChatJSONL('Trip', out).file)).metadata;
  assert.equal(partial.summary, undefined);
  assert.equal(partial.title, 'My title');

  // Values of another shape, and a provider that cannot chat, are not taken over
  const odd = { title: 7, authorsNote: 'x', model: { provider: 'constructor', model: 'm' }, summary: { text: 'S', upToIndex: 99 } };
  fs.writeFileSync(out, `${JSON.stringify(odd)}\n{"name":"User","is_user":true,"mes":"hi"}\n`);
  const cleaned = (await loadChat('Trip', importChatJSONL('Trip', out).file)).metadata;
  for (const key of Object.keys(odd)) assert.ok(!(key in cleaned), key);
});

test('a write that runs out of room fails, and leaves the file as it was', { skip: process.platform === 'win32' && 'needs a shell with ulimit' }, async () => {
  // A limit on the size of a file stands in for a full disk: there too the
  // system takes what still fits, and only the write after that is an error
  const room = fs.mkdtempSync(path.join(os.tmpdir(), 'etavern-room-'));
  try {
    const script = `
      import fs from 'node:fs';
      import path from 'node:path';
      import * as storage from ${JSON.stringify(new URL('../src/main/storage.js', import.meta.url).href)};
      const dir = process.argv[2];
      storage.initStorage(dir);
      const chat = storage.createChat('Full', 'User');
      const message = (mes) => ({ name: 'User', is_user: true, mes });
      const outcome = (promise) => promise.then(() => 'written', (err) => err.message);
      const big = 'x'.repeat(2_000_000);
      const out = {};
      await storage.rewriteChat('Full', chat.file, chat.metadata, [message('kept')]);
      out.rewrite = await outcome(storage.rewriteChat('Full', chat.file, chat.metadata, [message(big)]));
      out.afterRewrite = (await storage.loadChat('Full', chat.file)).messages.map((m) => m.mes.length);
      out.append = await outcome(storage.appendMessage('Full', chat.file, message(big)));
      storage.saveSettings({ ...storage.loadSettings(), userName: 'Kept' });
      out.settings = await outcome((async () => storage.saveSettings({ ...storage.loadSettings(), userName: big }))());
      out.userName = storage.loadSettings().userName;
      out.leftovers = fs.readdirSync(path.join(dir, 'chats', 'Full')).length + fs.readdirSync(path.join(dir, 'user')).length;
      console.log(JSON.stringify(out));
      process.exit(0);`;
    const program = path.join(room, 'writes.mjs');
    fs.writeFileSync(program, script);
    const run = spawnSync('sh', ['-c', 'ulimit -f 1024 && exec "$0" "$1" "$2"', process.execPath, program, path.join(room, 'data')], { encoding: 'utf8' });
    assert.equal(run.status, 0, run.stderr);
    const out = JSON.parse(run.stdout);
    for (const write of ['rewrite', 'append', 'settings']) assert.match(out[write], /EFBIG/, write);
    assert.deepEqual(out.afterRewrite, [4]);
    assert.equal(out.userName, 'Kept');
    assert.equal(out.leftovers, 2); // the conversation and the settings, no temporary files
  } finally {
    fs.rmSync(room, { recursive: true, force: true });
  }
});

test('uploads: extension is sanitized so readUploadData always finds the stored file', () => {
  const saved = saveUploadData('note.txt ', 'data:text/plain;base64,aGk=');
  assert.equal(saved.file.endsWith('.txt'), true);
  assert.deepEqual(readUploadData(saved.file), { kind: 'text', text: 'hi' });
});

test('presets: case-insensitive .JSON listing, mismatched filename deletion, and Default. guard', async () => {
  const dir = path.join(tmp, 'presets');
  fs.writeFileSync(path.join(dir, 'UPPER.JSON'), JSON.stringify({ name: 'Upper Preset', generationParams: {} }));
  fs.writeFileSync(path.join(dir, 'mismatch-file.json'), JSON.stringify({ name: 'Imported Name', generationParams: {} }));
  const names = listPresets().map((p) => p.name);
  assert.ok(names.includes('Upper Preset'));
  assert.ok(names.includes('Imported Name'));
  await deletePreset('Imported Name');
  assert.ok(!listPresets().some((p) => p.name === 'Imported Name'));
  await deletePreset('Upper Preset');
  assert.throws(() => savePreset({ name: 'Default.', generationParams: {} }));
});

test('setCliAgents: preserves salvaged apiKeysEncrypted when settings.json on disk is corrupt', () => {
  const file = path.join(tmp, 'user', 'settings.json');
  fs.writeFileSync(file, '{"apiKeysEncrypted": "SALVAGED_BLOB", broken');
  setCliAgents({ enabled: true, dataAccess: false });
  const written = JSON.parse(fs.readFileSync(file, 'utf8'));
  assert.equal(written.apiKeysEncrypted, 'SALVAGED_BLOB');
  assert.deepEqual(written.cliAgents, { enabled: true, dataAccess: false });
  // Restore clean switches for any later tests
  setCliAgents({ enabled: false, dataAccess: false });
});
