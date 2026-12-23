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
// This file is the table (which the Rust side reads too, at build time) and
// what the page needs to know about the agents. How a conversation becomes
// one prompt, the options each program is started with, how its output is
// read and how it is started are in src-tauri/crates/agents.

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

/** The ids of the agents, in the table's order. */
export const cliAgentIds = () => Object.keys(CLI_AGENTS);
/** Whether `id` names a command-line agent (and not a provider reached over an API). */
export const isCliAgent = (id) => typeof id === 'string' && Object.hasOwn(CLI_AGENTS, id);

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
