// Command-line agents: coding assistants the user has installed and signed in
// to themselves (Claude Code, Codex CLI), which this app can ask for a reply
// in place of calling a provider's API.
//
// What this app does with them, and what it does not:
// - It starts the program the user installed, as published, with documented
//   options. It never ships, patches or wraps a copy of it.
// - It never reads, stores or forwards the program's sign-in. The user signs
//   in with the program itself; usage is on their own account.
// - It asks for a reply, with no tools that run commands or change files.
//
// This file is the Electron-free part: the table, how a conversation becomes
// one prompt, the options each program is started with, and how each
// program's output stream is read. src/main/cliAgents.js starts the programs.

/**
 * Fields the provider table's consumers read (label, requiresKey,
 * defaultModel) plus: command (the program's name on PATH), models (aliases
 * the program accepts; no model means "whatever the program is set to"),
 * context (tokens every model the program offers can take, used to decide
 * how much history to send), homeURL (where to get it), signIn (what the user
 * types in a terminal to sign in).
 */
export const CLI_AGENTS = {
  'claude-code': {
    label: 'Claude Code',
    command: 'claude',
    requiresKey: false,
    defaultModel: '',
    models: ['sonnet', 'opus', 'haiku'],
    context: 200000,
    homeURL: 'https://claude.com/claude-code',
    signIn: 'claude',
  },
  'codex-cli': {
    label: 'Codex CLI',
    command: 'codex',
    requiresKey: false,
    defaultModel: '',
    models: [],
    context: 200000,
    homeURL: 'https://developers.openai.com/codex/cli',
    signIn: 'codex login',
  },
};

export const cliAgentIds = () => Object.keys(CLI_AGENTS);
export const isCliAgent = (id) => typeof id === 'string' && Object.hasOwn(CLI_AGENTS, id);

/** A system prompt longer than this travels in the prompt, not as an argument (argument lists have a size limit). */
export const MAX_SYSTEM_ARG_CHARS = 8000;

const ROLE_LABEL = { user: 'User', assistant: 'Assistant' };

function attachmentNote(message) {
  const images = message.images?.length ?? 0;
  const files = message.files?.length ?? 0;
  if (!images && !files) return '';
  const parts = [];
  if (images) parts.push(images === 1 ? '1 image' : `${images} images`);
  if (files) parts.push(files === 1 ? '1 file' : `${files} files`);
  return `\n[${parts.join(' and ')} attached in the app; attachments are not passed to command-line agents]`;
}

/**
 * The app keeps the conversation; the program gets all of it on every turn,
 * as one prompt. That is what makes edit, regenerate and branch work the same
 * as with an API provider: nothing about the conversation lives in the
 * program.
 *
 * Leading system messages become the system prompt. A system message further
 * down (recalled passages, a summary, the conversation's instructions) stays
 * in its place, marked as coming from the app.
 */
export function promptFromMessages(messages) {
  const list = (messages ?? []).filter((m) => m && typeof m.content === 'string');
  let start = 0;
  const system = [];
  // Stop at volatile system blocks (e.g. turn-1 recalled passages) so they stay
  // inline as "[Note from the app]" instead of entering --system-prompt.
  while (start < list.length && list[start].role === 'system' && !list[start].volatile) system.push(list[start++].content.trim());
  const rest = list.slice(start);
  // The request is the last user message; everything before it is history
  let last = rest.length - 1;
  while (last >= 0 && rest[last].role !== 'user') last--;
  const block = (m) => {
    if (m.role === 'system') return `[Note from the app]\n${m.content.trim()}`;
    return `${ROLE_LABEL[m.role] ?? 'User'}: ${m.content.trim()}${attachmentNote(m)}`;
  };
  if (last < 0) {
    // Nothing from the user to answer (a continuation): hand over what there is
    return { system: system.filter(Boolean).join('\n\n'), prompt: rest.map(block).join('\n\n') };
  }
  const history = rest.slice(0, last);
  const after = rest.slice(last + 1); // an assistant message to continue, or a trailing note
  const parts = [];
  if (history.length) {
    parts.push(
      'This is the conversation so far between the user and you (the assistant). ' +
        'It is given for context; answer only the latest message.',
      `<conversation>\n${history.map(block).join('\n\n')}\n</conversation>`,
      'Latest message from the user:'
    );
  }
  parts.push(`${rest[last].content.trim()}${attachmentNote(rest[last])}`);
  for (const m of after) {
    parts.push(m.role === 'assistant' ? `Your reply so far, to be continued from where it stops:\n${m.content}` : block(m));
  }
  return { system: system.filter(Boolean).join('\n\n'), prompt: parts.join('\n\n') };
}

/**
 * How a message's attachment reaches a command-line agent. The app cannot
 * hand a program an image or a PDF the way it hands one to an API; what it
 * can do, where the user lets the program read the app's data, is say where
 * the file is. The result goes through the prompt builder like any resolved
 * attachment and comes out as "[Attached file: <name>]".
 * `attachment` is the record a message keeps ({ file, name, kind });
 * `readable` is whether the program may read the uploads folder.
 */
export function attachmentForAgent(attachment, readable) {
  const name = readable ? `uploads/${attachment.file}` : `${attachment.name} (not readable from here)`;
  return { kind: 'file', name };
}

/** What the program is told about the folders it may read, when the user has allowed that. */
export function dataAccessNote(dirs) {
  if (!dirs?.length) return '';
  const lines = dirs.map((d) => `- ${d.path}: ${d.what}`);
  return (
    'You may read (never change) these folders of the chat app the user is writing to you from, when it helps to answer:\n' +
    lines.join('\n')
  );
}

/**
 * Options Claude Code is started with. All are documented options of the
 * published program.
 * - No tools at all, or the three that only read, and those only inside the
 *   folders named here (--restricted confines the file tools to the working
 *   folders and takes away everything that runs commands or code).
 * - Nothing is asked of a person who is not there (--permission-prompts none
 *   denies what would otherwise wait for an answer).
 * - The user's own Claude Code setup (CLAUDE.md, plugins, hooks, MCP
 *   servers, skills) stays out of a chat that is not about a project.
 * - The conversation is kept by this app, not saved again as a session.
 */
export function claudeCodeArgs({ model = '', system = '', readDirs = [] } = {}) {
  const args = ['-p', '--output-format', 'stream-json', '--include-partial-messages', '--verbose'];
  args.push('--tools', readDirs.length ? 'Read,Glob,Grep' : '');
  if (readDirs.length) args.push('--add-dir', ...readDirs);
  args.push(
    '--restricted',
    '--safe-mode',
    '--strict-mcp-config',
    '--permission-prompts',
    'none',
    '--no-session-persistence',
    '--disable-slash-commands'
  );
  if (system) args.push('--system-prompt', system);
  if (model) args.push('--model', model);
  return args;
}

/**
 * Options Codex CLI is started with (`codex exec`, its documented mode for
 * being run by another program). The read-only sandbox is its default; it is
 * named anyway so that a changed default or a user's config cannot widen it.
 * The prompt is read from standard input ("-").
 */
export function codexCliArgs({ model = '', cwd = '' } = {}) {
  const args = ['exec', '--json', '--skip-git-repo-check', '--sandbox', 'read-only', '--ephemeral'];
  if (cwd) args.push('-C', cwd);
  if (model) args.push('-m', model);
  args.push('-');
  return args;
}

const INSTRUCTIONS_HEADING = '[Instructions for this conversation]';

/**
 * Everything needed to start the program `id` for one reply: its options, the
 * prompt for its standard input, and the reader for its output lines.
 * `readDirs` are folders it may read (Claude Code only: Codex CLI's reach is
 * its own sandbox's); `cwd` is the folder it is started in.
 */
export function invocationFor(id, { messages, model = '', readDirs = [], readNote = '', cwd = '' } = {}) {
  let { system, prompt } = promptFromMessages(messages);
  if (readNote) system = [system, readNote].filter(Boolean).join('\n\n');
  const lead = () => {
    if (system) prompt = `${INSTRUCTIONS_HEADING}\n${system}\n\n${prompt}`;
    system = '';
  };
  if (id === 'claude-code') {
    // A leading '-' could be misparsed by CLI option parsers as a flag
    if (system.length > MAX_SYSTEM_ARG_CHARS || system.startsWith('-')) lead();
    return { args: claudeCodeArgs({ model, system, readDirs }), prompt, readLine: readClaudeCodeLine };
  }
  // Codex CLI documents no option for a system prompt: it leads the prompt
  lead();
  return { args: codexCliArgs({ model, cwd }), prompt, readLine: readCodexCliLine };
}

const parseLine = (line) => {
  const text = line.trim();
  if (!text.startsWith('{')) return null;
  try {
    return JSON.parse(text);
  } catch {
    return null;
  }
};

/**
 * One line of Claude Code's stream (--output-format stream-json) as events
 * for the app: {text} and {reasoning} as they are produced, then {usage},
 * {finishReason}, and either {final} (the whole reply, for a program version
 * that streamed none of it) or {error}. Lines that say nothing the app shows
 * are an empty list.
 */
export function readClaudeCodeLine(line) {
  const o = parseLine(line);
  if (!o) return [];
  if (o.type === 'stream_event') {
    const e = o.event ?? {};
    if (e.type === 'content_block_start' && e.content_block?.type === 'text') return [{ textBreak: true }];
    if (e.type === 'content_block_delta') {
      if (e.delta?.type === 'text_delta' && e.delta.text) return [{ text: e.delta.text }];
      if (e.delta?.type === 'thinking_delta' && e.delta.thinking) return [{ reasoning: e.delta.thinking }];
    }
    return [];
  }
  if (o.type === 'result') {
    const events = [];
    const u = o.usage;
    if (u) {
      const inTokens = (u.input_tokens ?? 0) + (u.cache_creation_input_tokens ?? 0) + (u.cache_read_input_tokens ?? 0);
      events.push({ usage: { inTokens, outTokens: u.output_tokens ?? 0 } });
    }
    if (o.is_error || (o.subtype && o.subtype !== 'success')) {
      events.push({ error: typeof o.result === 'string' && o.result ? o.result : `Claude Code stopped: ${o.subtype ?? 'error'}` });
    } else {
      if (o.stop_reason === 'max_tokens') events.push({ finishReason: 'length' });
      events.push({ final: typeof o.result === 'string' ? o.result : '' });
    }
    return events;
  }
  return [];
}

const errorText = (value) => {
  if (!value) return '';
  if (typeof value === 'string') return value;
  return value.message ?? value.error?.message ?? JSON.stringify(value);
};

/**
 * One line of Codex CLI's stream (`codex exec --json`) as the same events.
 * Codex delivers each message whole. It also reports as an `error` what it goes
 * on to recover from (a dropped connection it is reconnecting), so {completed}
 * marks the turn that ended well: an error before it was not the end.
 */
export function readCodexCliLine(line) {
  const o = parseLine(line);
  if (!o) return [];
  if (o.type === 'item.completed') {
    const item = o.item ?? {};
    if (item.type === 'agent_message' && item.text) return [{ text: item.text, whole: true }];
    if (item.type === 'reasoning' && item.text) return [{ reasoning: `${item.text}\n` }];
    return [];
  }
  if (o.type === 'turn.completed') {
    const u = o.usage ?? {};
    return [{ usage: { inTokens: u.input_tokens ?? 0, outTokens: u.output_tokens ?? 0 } }, { completed: true }];
  }
  if (o.type === 'turn.failed') return [{ error: errorText(o.error) || 'Codex CLI could not finish the turn' }];
  if (o.type === 'error') return [{ error: errorText(o.message ?? o.error) || 'Codex CLI reported an error' }];
  return [];
}
