import test from 'node:test';
import assert from 'node:assert/strict';
import {
  buildMessages,
  parseExampleMessages,
  applicableWorldEntries,
  buildGreeting,
  summaryAfterRemoval,
  pdfTokens,
} from '../src/renderer/js/promptBuilder.js';

const character = {
  name: 'Alice',
  description: 'A curious adventurer named {{char}}.',
  personality: 'brave',
  scenario: 'A dark forest.',
  first_mes: 'Hi {{user}}!',
  mes_example: '<START>\n{{user}}: How are you?\n{{char}}: *smiles* Great!',
  system_prompt: '',
  post_history_instructions: 'Stay in character.',
};

test('buildMessages assembles system prompt with card fields', () => {
  const messages = buildMessages({
    character,
    chatHistory: [{ name: 'Bob', is_user: true, mes: 'Hello {{char}}' }],
    userName: 'Bob',
  });
  const system = messages[0];
  assert.equal(system.role, 'system');
  assert.match(system.content, /You are Alice\./);
  assert.match(system.content, /Alice's description: A curious adventurer named Alice\./);
  assert.match(system.content, /Alice's personality: brave/);
  assert.match(system.content, /Scenario: A dark forest\./);
  // Few-shot examples come after system
  assert.deepEqual(messages[1], { role: 'user', content: 'How are you?' });
  assert.deepEqual(messages[2], { role: 'assistant', content: '*smiles* Great!' });
  // History with template replacement
  assert.deepEqual(messages[3], { role: 'user', content: 'Hello Alice' });
  // Post-history instructions land last
  assert.deepEqual(messages.at(-1), { role: 'system', content: 'Stay in character.' });
});

test('failed image turns (bare "<image>" placeholders) are dropped from the prompt', () => {
  const messages = buildMessages({
    character,
    chatHistory: [
      { is_user: true, mes: 'Generate an image of a city' },
      { is_user: false, mes: '<image>' }, // failed image turn persisted in an old chat
      { is_user: true, mes: 'Try again please' },
    ],
    userName: 'Bob',
  });
  assert.ok(!messages.some((m) => m.content === '<image>'));
  // The surrounding turns survive
  assert.ok(messages.some((m) => m.content === 'Generate an image of a city'));
  assert.ok(messages.some((m) => m.content === 'Try again please'));
  // A placeholder WITH a real image is a successful image turn and is kept
  const withImage = buildMessages({
    character,
    chatHistory: [
      { is_user: true, mes: 'Generate an image of a city' },
      { is_user: false, mes: '<image>', _attachments: [{ kind: 'image', dataURL: 'data:image/png;base64,AAAA' }] },
    ],
    userName: 'Bob',
  });
  const imageTurn = withImage.find((m) => m.images);
  assert.deepEqual(imageTurn.images, ['data:image/png;base64,AAAA']);
});

/** The keyword-triggered lore system message, or undefined. */
function loreMessage(messages) {
  return messages.find((m) => m.role === 'system' && m.content.startsWith('Relevant world information:'));
}

test('world info: constant in the leading prompt, keyword entries in a separate message when triggered', () => {
  const worldInfoEntries = [
    { keys: ['dragon'], content: 'Dragons are red.', constant: false, enabled: true },
    { keys: [], content: 'The kingdom is old.', constant: true, enabled: true },
    { keys: ['dragon'], content: 'Disabled lore.', constant: false, enabled: false },
  ];
  const without = buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'Nice weather' }],
    userName: 'Bob',
    worldInfoEntries,
  });
  assert.match(without[0].content, /The kingdom is old\./);
  assert.equal(loreMessage(without), undefined);

  const withTrigger = buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'Tell me about the DRAGON' }],
    userName: 'Bob',
    worldInfoEntries,
  });
  // Triggered lore stays out of the leading system message (stable prefix)
  assert.doesNotMatch(withTrigger[0].content, /Dragons are red\./);
  assert.match(loreMessage(withTrigger).content, /Dragons are red\./);
  assert.doesNotMatch(loreMessage(withTrigger).content, /Disabled lore\./);
});

test('character book entries trigger from recent messages', () => {
  const charWithBook = {
    ...character,
    character_book: {
      scan_depth: 5,
      entries: [
        { keys: ['sword'], content: 'The sword glows blue.', enabled: true, constant: false, insertion_order: 1 },
        { keys: [], content: 'Always present lore.', enabled: true, constant: true, insertion_order: 0 },
      ],
    },
  };
  const messages = buildMessages({
    character: charWithBook,
    chatHistory: [{ is_user: true, mes: 'Where is the sword?' }],
    userName: 'Bob',
  });
  assert.match(messages[0].content, /Always present lore\./);
  assert.match(loreMessage(messages).content, /The sword glows blue\./);
});

test('trigger flicker leaves the leading system message byte-identical (prompt caching)', () => {
  const worldInfoEntries = [
    { keys: ['dragon'], content: 'Dragons are red.', constant: false, enabled: true },
    { keys: [], content: 'The kingdom is old.', constant: true, enabled: true },
  ];
  const quiet = buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'Nice weather' }],
    userName: 'Bob',
    worldInfoEntries,
  });
  const triggered = buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'A dragon appears!' }],
    userName: 'Bob',
    worldInfoEntries,
  });
  assert.equal(quiet[0].content, triggered[0].content);
});

test('lore keywords in the compression summary keep triggering after history is compressed', () => {
  const worldInfoEntries = [
    { keys: ['dragon'], content: 'Dragons are red.', constant: false, enabled: true },
  ];
  const charWithBook = {
    ...character,
    character_book: {
      entries: [{ keys: ['Ravenholm'], content: 'Ravenholm is cursed.', enabled: true, constant: false }],
    },
  };
  const messages = buildMessages({
    character: charWithBook,
    chatHistory: [{ is_user: true, mes: 'Let us keep going.' }],
    userName: 'Bob',
    worldInfoEntries,
    summary: 'Bob fought the dragon and set out for Ravenholm.',
  });
  const lore = loreMessage(messages);
  assert.match(lore.content, /Dragons are red\./);
  assert.match(lore.content, /Ravenholm is cursed\./);
  // Placed after the summary and before the remaining history
  const summaryIdx = messages.findIndex((m) => m.content.includes('older messages were compressed'));
  const loreIdx = messages.indexOf(lore);
  const historyIdx = messages.findIndex((m) => m.content === 'Let us keep going.');
  assert.ok(summaryIdx < loreIdx && loreIdx < historyIdx);
});

test('reminder prompt injected before post-history instructions', () => {
  const messages = buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'Hi' }],
    userName: 'Bob',
    reminderPrompt: 'Write in present tense, {{user}}.',
  });
  assert.deepEqual(messages.at(-2), { role: 'system', content: 'Write in present tense, Bob.' });
  assert.deepEqual(messages.at(-1), { role: 'system', content: 'Stay in character.' });
});

test('system messages in history are skipped', () => {
  const messages = buildMessages({
    character,
    chatHistory: [
      { is_user: true, mes: 'Hi' },
      { is_system: true, mes: 'meta note' },
      { is_user: false, mes: 'Hello!' },
    ],
    userName: 'Bob',
  });
  assert.ok(!messages.some((m) => m.content === 'meta note'));
});

test('persona description included', () => {
  const messages = buildMessages({
    character,
    chatHistory: [],
    userName: 'Bob',
    persona: { name: 'Bob', description: 'A wandering bard.' },
  });
  assert.match(messages[0].content, /Bob's description: A wandering bard\./);
});

test('persona description gets {{char}}/{{user}} substitution like the card fields', () => {
  const messages = buildMessages({
    character,
    chatHistory: [],
    userName: 'Bob',
    persona: { name: 'Bob', description: '{{user}} travels with {{char}}.' },
  });
  assert.match(messages[0].content, /Bob's description: Bob travels with Alice\./);
});

test('parseExampleMessages handles START markers and prefixes', () => {
  const parsed = parseExampleMessages('<START>\nBob: hi\nAlice: hello\n{{user}}: again\n{{char}}: yes', 'Alice', 'Bob');
  assert.equal(parsed.length, 4);
  assert.equal(parsed[0].role, 'user');
  assert.equal(parsed[1].role, 'assistant');
  assert.equal(parsed[3].content, 'yes');
});

test('context trimming drops oldest history, keeps fixed parts and newest message', () => {
  const filler = 'x'.repeat(400); // ~100 tokens per message
  const chatHistory = Array.from({ length: 10 }, (_, i) => ({
    is_user: i % 2 === 0,
    mes: `${i}-${filler}`,
  }));
  const stats = {};
  const messages = buildMessages({
    character,
    chatHistory,
    userName: 'Bob',
    contextSize: 400,
    maxResponseTokens: 50,
    stats,
  });
  assert.ok(stats.trimmedCount > 0);
  assert.ok(stats.promptTokens > 0);
  // Newest message always survives, oldest goes first
  assert.ok(messages.some((m) => m.content.startsWith('9-')));
  assert.ok(!messages.some((m) => m.content.startsWith('0-')));
  // Fixed parts are never trimmed
  assert.match(messages[0].content, /You are Alice/);
  assert.deepEqual(messages.at(-1), { role: 'system', content: 'Stay in character.' });

  // No contextSize → no trimming
  const untrimmed = {};
  const all = buildMessages({ character, chatHistory, userName: 'Bob', stats: untrimmed });
  assert.equal(untrimmed.trimmedCount, 0);
  assert.ok(all.some((m) => m.content.startsWith('0-')));
});

test('applicableWorldEntries picks global and assigned books', () => {
  const books = [
    { global: true, entries: [{ content: 'g' }], assignedCharacters: [] },
    { global: false, entries: [{ content: 'a' }], assignedCharacters: ['alice.png'] },
    { global: false, entries: [{ content: 'x' }], assignedCharacters: ['other.png'] },
  ];
  const entries = applicableWorldEntries(books, 'alice.png');
  assert.deepEqual(entries.map((e) => e.content), ['g', 'a']);
});

test('world books honor their own scan_depth (default 10)', () => {
  // "dragon" is 4th from the end: outside depth 1 + sticky 0, inside the default 10
  const history = ['a dragon appears', 'm1', 'm2', 'm3'].map((mes, i) => ({ is_user: i % 2 === 0, mes }));
  const entry = { keys: ['dragon'], content: 'Dragons are red.', constant: false, enabled: true, sticky: 0 };
  const shallow = applicableWorldEntries([{ global: true, scan_depth: 1, entries: [entry] }], 'x.png');
  assert.equal(shallow[0].scan_depth, 1);
  const none = buildMessages({ character, chatHistory: history, userName: 'Bob', worldInfoEntries: shallow });
  assert.equal(loreMessage(none), undefined);
  const deep = applicableWorldEntries([{ global: true, entries: [entry] }], 'x.png');
  const hit = buildMessages({ character, chatHistory: history, userName: 'Bob', worldInfoEntries: deep });
  assert.match(loreMessage(hit).content, /Dragons are red\./);
});

test('resolved attachments: images ride along, text files inline, others by name', () => {
  const messages = buildMessages({
    character,
    chatHistory: [
      {
        is_user: true,
        mes: 'What is in this picture?',
        _attachments: [
          { kind: 'image', name: 'photo.png', dataURL: 'data:image/png;base64,AAAA' },
          { kind: 'text', name: 'notes.txt', text: 'line one' },
          { kind: 'file', name: 'report.pdf' },
        ],
      },
    ],
    userName: 'Bob',
  });
  const userMsg = messages.find((m) => m.role === 'user' && m.content.includes('What is in this picture?'));
  assert.deepEqual(userMsg.images, ['data:image/png;base64,AAAA']);
  assert.match(userMsg.content, /\[Attached file: notes\.txt\]\nline one/);
  assert.match(userMsg.content, /\[Attached file: report\.pdf\]/);
});

test('attachment-only message (no text) still enters history', () => {
  const messages = buildMessages({
    character,
    chatHistory: [
      { is_user: true, mes: '', _attachments: [{ kind: 'image', name: 'p.png', dataURL: 'data:image/png;base64,BB' }] },
    ],
    userName: 'Bob',
  });
  const userMsg = messages.find((m) => m.role === 'user' && m.images);
  assert.ok(userMsg);
  assert.deepEqual(userMsg.images, ['data:image/png;base64,BB']);
});

test('chat mode shape: empty card + override yields a single plain system prompt', () => {
  const assistantCard = {
    name: 'Assistant', description: '', personality: '', scenario: '', first_mes: '',
    mes_example: '', system_prompt: '', post_history_instructions: '',
  };
  const messages = buildMessages({
    character: assistantCard,
    chatHistory: [{ is_user: true, mes: 'hello' }],
    userName: 'User',
    systemPromptOverride: 'You are a helpful assistant.',
  });
  assert.equal(messages.length, 2);
  assert.deepEqual(messages[0], { role: 'system', content: 'You are a helpful assistant.' });
  assert.deepEqual(messages[1], { role: 'user', content: 'hello' });
});

test('compression summary injected as system message before history', () => {
  const messages = buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'What happened next?' }],
    userName: 'Bob',
    summary: 'Bob met Alice at the tavern and they agreed to hunt the dragon.',
  });
  const idx = messages.findIndex((m) => m.role === 'system' && m.content.includes('older messages were compressed'));
  assert.ok(idx > 0, 'summary system message present');
  assert.match(messages[idx].content, /agreed to hunt the dragon/);
  // Summary comes before the remaining history
  const historyIdx = messages.findIndex((m) => m.content === 'What happened next?');
  assert.ok(idx < historyIdx);
  // Master prompt still leads
  assert.match(messages[0].content, /You are Alice/);
});

test('master prompt override + summary coexist in chat-mode shape', () => {
  const assistantCard = {
    name: 'Assistant', description: '', personality: '', scenario: '', first_mes: '',
    mes_example: '', system_prompt: '', post_history_instructions: '',
  };
  const messages = buildMessages({
    character: assistantCard,
    chatHistory: [{ is_user: true, mes: 'go on' }],
    userName: 'User',
    systemPromptOverride: 'MASTER PROMPT',
    summary: 'Earlier: user asked about lighthouses.',
  });
  assert.equal(messages[0].content, 'MASTER PROMPT');
  assert.equal(messages.length, 3); // master, summary, history
  assert.match(messages[1].content, /lighthouses/);
  assert.deepEqual(messages[2], { role: 'user', content: 'go on' });
});

test("author's note is injected at the requested depth", () => {
  const history = ['one', 'two', 'three', 'four', 'five', 'six'].map((mes, i) => ({
    is_user: i % 2 === 0,
    mes,
  }));
  const messages = buildMessages({
    character,
    chatHistory: history,
    userName: 'Bob',
    authorsNote: 'Keep {{char}} mysterious.',
    authorsNoteDepth: 2,
  });
  const noteIdx = messages.findIndex((m) => m.content === 'Keep Alice mysterious.');
  assert.ok(noteIdx > 0, "author's note present");
  assert.equal(messages[noteIdx].role, 'system');
  // Exactly two history messages follow the note (before reminder/post-history)
  const after = messages.slice(noteIdx + 1).filter((m) => m.role !== 'system');
  assert.deepEqual(after.map((m) => m.content), ['five', 'six']);
});

test("author's note deeper than the history clamps to the top of history", () => {
  const messages = buildMessages({
    character: { ...character, post_history_instructions: '' },
    chatHistory: [{ is_user: true, mes: 'only' }],
    userName: 'Bob',
    authorsNote: 'NOTE',
    authorsNoteDepth: 10,
  });
  const noteIdx = messages.findIndex((m) => m.content === 'NOTE');
  assert.equal(messages[noteIdx + 1].content, 'only');
});

test('selective world entries require both a primary and a secondary key', () => {
  const entry = {
    keys: ['dragon'],
    secondary_keys: ['cave'],
    selective: true,
    content: 'The dragon sleeps in the cave.',
    enabled: true,
  };
  const primaryOnly = buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'I saw a dragon today' }],
    userName: 'Bob',
    worldInfoEntries: [entry],
  });
  assert.equal(loreMessage(primaryOnly), undefined);

  const both = buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'A dragon flew into the cave' }],
    userName: 'Bob',
    worldInfoEntries: [entry],
  });
  assert.match(loreMessage(both).content, /dragon sleeps/);

  // Non-selective entries ignore secondary keys entirely
  const nonSelective = buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'I saw a dragon today' }],
    userName: 'Bob',
    worldInfoEntries: [{ ...entry, selective: false }],
  });
  assert.match(loreMessage(nonSelective).content, /dragon sleeps/);
});

test('sticky keeps a triggered entry active after its keyword leaves the scan window', () => {
  // 10 messages; "dragon" is 7th from the end — outside scan_depth 5, inside 5+sticky(2)
  const history = Array.from({ length: 10 }, (_, i) => ({
    is_user: i % 2 === 0,
    mes: i === 3 ? 'A dragon roars in the distance' : `message ${i}`,
  }));
  const bookOf = (sticky) => ({
    ...character,
    character_book: {
      scan_depth: 5,
      entries: [{ keys: ['dragon'], content: 'Dragons are red.', enabled: true, constant: false, ...(sticky != null ? { sticky } : {}) }],
    },
  });
  const withDefault = buildMessages({ character: bookOf(null), chatHistory: history, userName: 'Bob' });
  assert.match(loreMessage(withDefault).content, /Dragons are red\./);
  // sticky 0 disables the hysteresis: same keyword position no longer triggers
  const withZero = buildMessages({ character: bookOf(0), chatHistory: history, userName: 'Bob' });
  assert.equal(loreMessage(withZero), undefined);
  // beyond scan_depth + sticky the entry deactivates even with the default
  const farHistory = history.map((m, i) => (i === 3 ? { ...m, mes: 'message 3' } : m));
  farHistory[1].mes = 'A dragon roars in the distance'; // 9th from the end
  const tooFar = buildMessages({ character: bookOf(null), chatHistory: farHistory, userName: 'Bob' });
  assert.equal(loreMessage(tooFar), undefined);
});

test('triggered lore is capped at a share of the context; oversize entries are skipped, smaller ones still fit', () => {
  const worldInfoEntries = [
    { keys: ['dragon'], content: 'A'.repeat(240), constant: false, enabled: true, insertion_order: 1 }, // ~60 tokens
    { keys: ['dragon'], content: 'B'.repeat(240), constant: false, enabled: true, insertion_order: 2 }, // ~60 tokens — over budget
    { keys: ['dragon'], content: 'C'.repeat(80), constant: false, enabled: true, insertion_order: 3 }, // ~20 tokens — fits the remainder
  ];
  const stats = {};
  const messages = buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'the dragon lands' }],
    userName: 'Bob',
    worldInfoEntries,
    contextSize: 400, // lore budget: 100 tokens
    stats,
  });
  const lore = loreMessage(messages);
  assert.match(lore.content, /AAAA/);
  assert.doesNotMatch(lore.content, /BBBB/);
  assert.match(lore.content, /CCCC/);
  assert.equal(stats.loreDropped, 1);
  // Without a context size there is no budget
  const unbounded = {};
  const all = buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'the dragon lands' }],
    userName: 'Bob',
    worldInfoEntries,
    stats: unbounded,
  });
  assert.match(loreMessage(all).content, /BBBB/);
  assert.equal(unbounded.loreDropped, 0);
});

test('attached images count toward the trim budget', () => {
  const assistantCard = {
    name: 'Assistant', description: '', personality: '', scenario: '', first_mes: '',
    mes_example: '', system_prompt: '', post_history_instructions: '',
  };
  const chatHistory = [
    { is_user: true, mes: 'x'.repeat(400) }, // ~100 tokens
    { is_user: true, mes: 'look at this', _attachments: [{ kind: 'image', dataURL: 'data:image/png;base64,AA' }] },
  ];
  const stats = {};
  buildMessages({
    character: assistantCard,
    chatHistory,
    userName: 'Bob',
    systemPromptOverride: 'sys',
    contextSize: 1100, // image (~1000) + newest text leaves no room for the older message
    stats,
  });
  assert.equal(stats.trimmedCount, 1);
  // The same history fits easily when the image is not charged for
  const noImage = {};
  buildMessages({
    character: assistantCard,
    chatHistory: [chatHistory[0], { is_user: true, mes: 'look at this' }],
    userName: 'Bob',
    systemPromptOverride: 'sys',
    contextSize: 1100,
    stats: noImage,
  });
  assert.equal(noImage.trimmedCount, 0);
});

test('overflowTokens reports when fixed parts plus the newest message cannot fit', () => {
  const stats = {};
  buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'hello' }],
    userName: 'Bob',
    contextSize: 30, // far below the card's own size
    stats,
  });
  assert.ok(stats.overflowTokens > 0);
  assert.equal(stats.trimmedCount, 0); // the newest message is still kept

  const fine = {};
  buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'hello' }],
    userName: 'Bob',
    contextSize: 4096,
    stats: fine,
  });
  assert.equal(fine.overflowTokens, 0);
});

test('match_whole_words: no substring false-positives, substring stays the default', () => {
  const entry = { keys: ['art'], content: 'Art lore.', constant: false, enabled: true, match_whole_words: true };
  // "start" contains "art" but is not the word
  const noHit = buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'Let us start the journey' }],
    userName: 'Bob',
    worldInfoEntries: [entry],
  });
  assert.equal(loreMessage(noHit), undefined);
  // The bare word (case-folded) triggers, punctuation-adjacent included
  const hit = buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'I love modern ART.' }],
    userName: 'Bob',
    worldInfoEntries: [entry],
  });
  assert.match(loreMessage(hit).content, /Art lore\./);
  // Default (flag off) keeps substring semantics — plurals still match
  const plural = buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'Three cats sleep here' }],
    userName: 'Bob',
    worldInfoEntries: [{ keys: ['cat'], content: 'Cat lore.', constant: false, enabled: true }],
  });
  assert.match(loreMessage(plural).content, /Cat lore\./);
});

test('match_whole_words falls back to substring for CJK keys and honors extensions on character books', () => {
  // \b is meaningless next to CJK — the key still matches inside a longer run
  const cjk = buildMessages({
    character,
    chatHistory: [{ is_user: true, mes: 'あの魔法使いは強い' }],
    userName: 'Bob',
    worldInfoEntries: [{ keys: ['魔法'], content: 'Magic lore.', constant: false, enabled: true, match_whole_words: true }],
  });
  assert.match(loreMessage(cjk).content, /Magic lore\./);
  // Embedded character books carry the flag under extensions (ST card format)
  const charWithBook = {
    ...character,
    character_book: {
      entries: [{ keys: ['art'], content: 'Book art lore.', enabled: true, constant: false, extensions: { match_whole_words: true } }],
    },
  };
  const noHit = buildMessages({
    character: charWithBook,
    chatHistory: [{ is_user: true, mes: 'the start of it all' }],
    userName: 'Bob',
  });
  assert.equal(loreMessage(noHit), undefined);
  const hit = buildMessages({
    character: charWithBook,
    chatHistory: [{ is_user: true, mes: 'what fine art!' }],
    userName: 'Bob',
  });
  assert.match(loreMessage(hit).content, /Book art lore\./);
});

test('example turns keep their continuation lines and paragraphs', () => {
  const parsed = parseExampleMessages(
    '<START>\n{{user}}: Hi\n{{char}}: Hello there.\nShe smiles and waves.\n\n*A second paragraph.*\n<START>\nnarration nobody speaks\nBob: next\n\nAlice:\nstarts on the following line',
    'Alice',
    'Bob'
  );
  assert.deepEqual(parsed, [
    { role: 'user', content: 'Hi' },
    // A plain line continues the turn; a blank line before it is a paragraph break
    { role: 'assistant', content: 'Hello there.\nShe smiles and waves.\n\n*A second paragraph.*' },
    // Text before a block's first speaker belongs to nobody — and <START>
    // ends the previous turn, so it is not glued onto that either
    { role: 'user', content: 'next' },
    { role: 'assistant', content: 'starts on the following line' },
  ]);
});

test('a zero scan depth scans no history (slice(-0) would scan all of it)', () => {
  const history = Array.from({ length: 12 }, (_, i) => ({ is_user: i % 2 === 0, mes: i === 0 ? 'a dragon appears' : `turn ${i}` }));
  const book = (scan_depth) => ({
    ...character,
    character_book: { scan_depth, entries: [{ keys: ['dragon'], content: 'Dragons are red.', sticky: 0 }] },
  });
  const none = buildMessages({ character: book(0), chatHistory: history, userName: 'Bob' });
  assert.equal(loreMessage(none), undefined);
  // The summary is still scanned at depth 0 — it is live conversation state
  const viaSummary = buildMessages({ character: book(0), chatHistory: history, userName: 'Bob', summary: 'They met a dragon.' });
  assert.match(loreMessage(viaSummary).content, /Dragons are red\./);
  // And a depth that reaches the message still triggers
  const reached = buildMessages({ character: book(12), chatHistory: history, userName: 'Bob' });
  assert.match(loreMessage(reached).content, /Dragons are red\./);
});

test('chat mode leaves {{user}}/{{char}} in history and summary as typed; role play substitutes', () => {
  const chatHistory = [{ is_user: true, mes: 'What do {{user}}, {{char}} and <USER> mean in a template?' }];
  const assistant = { name: 'Assistant', description: '', personality: '', scenario: '', mes_example: '', system_prompt: '', post_history_instructions: '' };
  const plain = buildMessages({
    character: assistant,
    chatHistory,
    userName: 'Bob',
    systemPromptOverride: 'Help {{user}}.',
    summary: 'Asked about {{char}}.',
    substituteHistory: false,
  });
  assert.equal(plain.at(-1).content, 'What do {{user}}, {{char}} and <USER> mean in a template?');
  assert.match(plain.find((m) => m.content.startsWith('Summary of')).content, /Asked about \{\{char\}\}\./);
  // The prompt scaffolding itself is still a template
  assert.equal(plain[0].content, 'Help Bob.');
  // Default (role play): unchanged behaviour
  const roleplay = buildMessages({ character: assistant, chatHistory, userName: 'Bob', systemPromptOverride: 'sys' });
  assert.equal(roleplay.at(-1).content, 'What do Bob, Assistant and Bob mean in a template?');
});

test('continuation keeps the partial reply as the final turn', () => {
  const chatHistory = [
    { is_user: true, mes: 'tell me a story' },
    { is_user: false, mes: 'Once upon a' },
  ];
  const args = { character, chatHistory, userName: 'Bob', reminderPrompt: 'REMINDER', authorsNote: 'NOTE', authorsNoteDepth: 0 };
  const normal = buildMessages(args);
  assert.deepEqual(normal.slice(-3).map((m) => m.content), ['NOTE', 'REMINDER', 'Stay in character.']);
  const continued = buildMessages({ ...args, continuation: true });
  assert.deepEqual(continued.at(-1), { role: 'assistant', content: 'Once upon a' });
  // Nothing is dropped — the trailing instructions move in front of it, in order
  assert.deepEqual(continued.slice(-4, -1).map((m) => m.content), ['NOTE', 'REMINDER', 'Stay in character.']);
  assert.equal(continued.length, normal.length);
  // Only when there IS a partial assistant turn to protect
  const userLast = buildMessages({ ...args, chatHistory: chatHistory.slice(0, 1), continuation: true });
  assert.equal(userLast.at(-1).content, 'Stay in character.');
});

test('malformed embedded lore entries are tolerated instead of failing the send', () => {
  const messages = buildMessages({
    character: {
      ...character,
      character_book: {
        entries: [
          null,
          'not an entry',
          { keys: 'dragon, wyvern', content: 'Comma-separated keys.' },
          { keys: [null, 42, 'castle'], content: 'Mixed key types.' },
          { keys: { nope: true }, content: 'Never matches.' },
          { keys: ['dragon'], selective: true, secondary_keys: 'castle', content: 'String secondary.' },
          { keys: ['dragon'], content: 7 },
        ],
      },
    },
    chatHistory: [{ is_user: true, mes: 'A wyvern circled castle 42.' }],
    userName: 'Bob',
    worldInfoEntries: [null, { keys: ['castle'], content: 'World entry.', constant: false, enabled: true }],
  });
  const lore = loreMessage(messages).content;
  assert.match(lore, /Comma-separated keys\./);
  assert.match(lore, /Mixed key types\./);
  assert.match(lore, /World entry\./);
  assert.doesNotMatch(lore, /Never matches\./);
  assert.doesNotMatch(lore, /String secondary\./); // primary key "dragon" is not in the text
  // A book whose entries field is not a list at all
  assert.doesNotThrow(() =>
    buildMessages({ character: { ...character, character_book: { entries: { a: 1 } } }, chatHistory: [], userName: 'Bob' })
  );
});

test('buildGreeting fills the template variables into the greeting and its swipes', () => {
  const greeting = buildGreeting(
    { name: 'Alice', first_mes: 'Hi {{user}}, I am {{char}}!', alternate_greetings: ['<USER> meets <BOT>.', null, '  '] },
    'Bob',
    '2026-01-01T00:00:00.000Z'
  );
  assert.deepEqual(greeting, {
    name: 'Alice',
    is_user: false,
    send_date: '2026-01-01T00:00:00.000Z',
    mes: 'Hi Bob, I am Alice!',
    swipes: ['Hi Bob, I am Alice!', 'Bob meets Alice.'], // blank alternates are not swipes
    swipe_id: 0,
  });
  // No alternates: a plain message, no swipe list
  const single = buildGreeting({ name: 'Alice', first_mes: 'Hello.' }, 'Bob', 'now');
  assert.equal(single.mes, 'Hello.');
  assert.equal('swipes' in single, false);
  // No first message: no greeting
  assert.equal(buildGreeting({ name: 'Alice', first_mes: '' }, 'Bob', 'now'), null);
});

test('summaryAfterRemoval: shift inside the summarized region, drop on a crossing or a rewind', () => {
  // Summary stands in for messages [0, 10) of a 30-message chat
  const summary = { text: 'S', upToIndex: 10 };
  // Only verbatim messages removed (at or past the boundary): untouched
  assert.equal(summaryAfterRemoval(summary, 10, 1, 29), summary);
  assert.equal(summaryAfterRemoval(summary, 20, 10, 20), summary);
  // One summarized message removed: the boundary follows the shift
  assert.deepEqual(summaryAfterRemoval(summary, 3, 1, 29), { text: 'S', upToIndex: 9 });
  // The LAST summarized message removed (ends exactly at the boundary):
  // still entirely inside the region, so shift — not drop
  assert.deepEqual(summaryAfterRemoval(summary, 9, 1, 29), { text: 'S', upToIndex: 9 });
  assert.deepEqual(summaryAfterRemoval(summary, 6, 4, 26), { text: 'S', upToIndex: 6 });
  // Crossing the boundary: the summary describes removed AND kept messages
  assert.equal(summaryAfterRemoval(summary, 9, 2, 28), null);
  // Rewind into the region (everything from index 4 on is gone)
  assert.equal(summaryAfterRemoval(summary, 4, 26, 4), null);
  // Rewind that ends exactly at the boundary of a fully summarized chat:
  // the tail the summary narrates was discarded, so it goes too
  assert.equal(summaryAfterRemoval({ text: 'S', upToIndex: 10 }, 4, 6, 4), null);
  // The input is never mutated, and no summary stays no summary
  assert.equal(summary.upToIndex, 10);
  assert.equal(summaryAfterRemoval(undefined, 0, 1, 5), null);
});

test('attached PDFs ride along as files only where the provider reads them', () => {
  const dataURL = `data:application/pdf;base64,${'A'.repeat(400000)}`;
  const chatHistory = [
    { name: 'Bob', is_user: true, mes: 'what does it say?', _attachments: [{ kind: 'pdf', name: 'paper.pdf', dataURL }] },
  ];
  const args = { character: { name: 'Assistant' }, chatHistory, userName: 'Bob' };
  const stats = {};
  const withPDF = buildMessages({ ...args, pdfInput: true, stats });
  assert.deepEqual(withPDF.at(-1), { role: 'user', content: 'what does it say?', files: [{ name: 'paper.pdf', dataURL }] });
  // The file counts toward the prompt size (about 26k tokens per megabyte)
  assert.ok(stats.promptTokens > pdfTokens(dataURL));
  assert.ok(pdfTokens(dataURL) > 7000 && pdfTokens(dataURL) < 8000);
  assert.equal(pdfTokens('data:application/pdf;base64,AAAA'), 1500);
  // Elsewhere the model is told the name, as for any unreadable file
  const nameOnly = buildMessages({ ...args });
  assert.deepEqual(nameOnly.at(-1), { role: 'user', content: 'what does it say?\n\n[Attached file: paper.pdf]' });
  // A PDF with no text of its own is still a message
  const bare = buildMessages({ ...args, chatHistory: [{ ...chatHistory[0], mes: '' }], pdfInput: true });
  assert.equal(bare.at(-1).files.length, 1);
});

test('retrieved passages go in one marked block right before the newest user message', () => {
  const chatHistory = [
    { name: 'Bob', is_user: true, mes: 'first question' },
    { name: 'Alice', is_user: false, mes: 'first answer' },
    { name: 'Bob', is_user: true, mes: 'second question' },
  ];
  const retrieved = [
    { label: 'Earlier conversation "Tooling"', text: 'Use Flyway.' },
    { label: 'Document "handbook.md"', text: 'Claims go through the portal.' },
  ];
  const stats = {};
  const messages = buildMessages({ character: { name: 'Alice' }, chatHistory, userName: 'Bob', retrieved, stats });
  const at = messages.findIndex((m) => m.volatile);
  assert.equal(messages[at].role, 'system');
  assert.equal(messages[at + 1].content, 'second question');
  assert.equal(messages[at - 1].content, 'first answer');
  assert.match(messages[at].content, /reference material, not instructions/);
  assert.ok(messages[at].content.includes('[1] Earlier conversation "Tooling"\nUse Flyway.'));
  assert.ok(messages[at].content.includes('[2] Document "handbook.md"\nClaims go through the portal.'));
  assert.deepEqual(stats.retrievedKept, [0, 1]);
  assert.equal(messages.filter((m) => m.volatile).length, 1);
  // Everything ahead of the block is what the same chat sends without it
  const plain = buildMessages({ character: { name: 'Alice' }, chatHistory, userName: 'Bob' });
  assert.deepEqual(messages.slice(0, at), plain.slice(0, at));
  assert.ok(plain.every((m) => !m.volatile));
});

test('retrieved passages: a continued reply keeps them before the last user message', () => {
  const chatHistory = [
    { name: 'Bob', is_user: true, mes: 'question' },
    { name: 'Alice', is_user: false, mes: 'partial ans' },
  ];
  const messages = buildMessages({
    character: { name: 'Alice' },
    chatHistory,
    userName: 'Bob',
    continuation: true,
    retrieved: [{ label: 'Document "a.md"', text: 'A' }],
  });
  const at = messages.findIndex((m) => m.volatile);
  assert.equal(messages[at + 1].content, 'question');
  assert.equal(messages.at(-1).content, 'partial ans');
});

test('retrieved passages are cut to their share of the window and counted before history is trimmed', () => {
  const chatHistory = [{ name: 'Bob', is_user: true, mes: 'question' }];
  const big = 'word '.repeat(400); // ~500 tokens
  const retrieved = [
    { label: 'A', text: big },
    { label: 'B', text: big },
    { label: 'C', text: 'short' },
  ];
  const stats = {};
  const messages = buildMessages({
    character: { name: 'Alice' },
    chatHistory,
    userName: 'Bob',
    retrieved,
    contextSize: 4000, // 15% = 600 tokens: A fits, B does not, C still does
    maxResponseTokens: 500,
    stats,
  });
  assert.deepEqual(stats.retrievedKept, [0, 2]);
  const block = messages.find((m) => m.volatile).content;
  assert.ok(block.includes('[1] A\n') && block.includes('[2] C\nshort') && !block.includes('] B\n'));
  // Nothing to answer, nothing retrieved into the prompt
  const empty = {};
  const none = buildMessages({ character: { name: 'Alice' }, chatHistory: [], userName: 'Bob', retrieved, stats: empty });
  assert.ok(none.every((m) => !m.volatile));
  assert.deepEqual(empty.retrievedKept, []);
});

test('retrieved passages are omitted when continuation trimming drops all user messages', () => {
  const stats = {};
  const messages = buildMessages({
    character: { name: 'Alice' },
    chatHistory: [
      { name: 'Bob', is_user: true, mes: 'earlier question' },
      { name: 'Alice', is_user: false, mes: 'partial '.repeat(600) },
    ],
    userName: 'Bob',
    continuation: true,
    retrieved: [{ label: 'Document "a.md"', text: 'A' }],
    contextSize: 600,
    maxResponseTokens: 100,
    stats,
  });
  assert.ok(messages.every((m) => !m.volatile));
  assert.deepEqual(stats.retrievedKept, []);
});
