# OpenChat — agent notes

Electron desktop app for general AI chat (one built-in assistant). Vanilla JS, ESM, no bundler, no framework, no build step.

Role-play (characters, personas, world lore) is NOT part of this app: it lives in the sibling repo `cvl121/storychat` (private), which was split off from this codebase. Do not add it back here.

`CLAUDE.md` only imports this file. Edit this file, not that one.

## Commands
- `npm ci` before anything else. Node 22+ (`.nvmrc`).
- `npm start` — run the app (`electron .`)
- `npm test` — `node --test tests/*.test.js` (pure Node; nothing needs Electron)
- `node --test tests/<name>.test.js` — one test file
- `npm run test:e2e` — `node --test tests/e2e/*.e2e.js`: starts the real app on a throwaway data folder and drives its window (about twenty seconds; windows open on screen). Four stories: `chat.e2e.js` (everything done to a conversation), `memory.e2e.js`, `agents.e2e.js`, `recovery.e2e.js` (a conversation that cannot be shown, a blank reply). Not part of `npm test` or CI.
- `npm run lint` — ESLint flat config (`eslint.config.js`)

## Before you call a change done
1. `npm run lint && npm test`. CI (`.github/workflows/test.yml`) runs both, lint first, on Ubuntu and Windows: no POSIX-only paths or shell assumptions in code or tests.
2. A change to what the user sees is not verified by `npm test`: it never opens a window. Run `npm run test:e2e`, and add a step to it for a new flow. For how something looks, run the app and look at it (skill `run-openchat`).
3. If you touched a sibling file (see Rules), say so in your summary. The maintainer carries it to StoryChat (skill `sync-sibling`).

## Architecture
- `src/main/` — main process (ESM).
  - `main.js` — window, menu, `tavern://` protocol, startup, the proxy-aware `systemFetch`.
  - `ipc.js` — every IPC handler, one `register…` function per area. `preload.cjs` — the only CommonJS file; exposes `window.tavern`, the renderer's whole reach.
  - `storage.js` — the store in one import: it re-exports `dataFolder.js` (where the data folder is, safe child paths, atomic write, trash), `settingsStore.js` (settings, API keys, the command-line agent switches) and `chatStore.js` (conversations as JSONL, written through a worker), and adds uploads, presets and data-folder import.
  - `llm.js` — request building and streaming for every provider.
  - `cliAgents.js` — command-line agents (Claude Code, Codex CLI): finds the program the user installed, starts it for one reply, reads its output stream. Answers the same calls as `llm.js`; `ipc.js` picks one by provider id.
  - `memory.js` — recall: a full-text index (`node:sqlite`, FTS5) over the conversations and the document library, brought up to date and searched before every send (`recall`). Lexical only; no embeddings, no dependency.
  - `openrouterAuth.js` — OpenRouter browser sign-in (PKCE with a loopback callback; the authorization URL is built in the main process, never taken from the renderer).
  - `updates.js`, `autoUpdate.js` — update check and in-app update. `zip.js` — archive reading.
- `src/renderer/` — sandboxed UI (`index.html`, `styles.css`, `js/`, `js/views/`); talks to main only through `window.tavern`.
  - `js/app.js` — startup, appearance, onboarding, shortcuts. `js/state.js` — the shared `state` object and settings helpers.
  - `js/views/chat.js` — the conversation: painting it, generating replies, editing. The rest of the chat view is in `js/views/chat/`, in layers that import only downwards: `session.js` (which conversation is on screen, per-conversation state, and the `hooks` through which lower modules ask for a repaint) ← `store.js` (saving), `messageCache.js`, `oneShot.js`, `attachments.js` ← `conversations.js` (list, open, new, delete, rename) ← `prompt.js`, `background.js` (title, compression) ← `dialogs/` (search, history and export, model switcher, instructions and summary) ← `chat.js`. `app.js` imports the chat view only through `chat.js`.
  - `js/views/sidebar.js`, `js/views/settings.js`.
  - `js/util.js` (`el()`, dialogs, toast), `components.js` (form rows, `iconBtn`), `icons.js`, `tooltips.js` (hover text: every `title` is shown by the app, not by the operating system), `markdown.js`, `streamSplit.js`, `promptBuilder.js`, `imageFlow.js`, `recall.js` (what to look up for a question, how a found passage reads in the prompt).
- `src/shared/` — Electron-free modules imported by both sides: `i18n.js` + `locales/`, `providers.js`, `whatsnew.js`, `version.js`, `filenames.js`, `text.js`, `dataurl.js`, `documentTypes.js`, `cliAgents.js` (the agent table, how a conversation becomes one prompt, each program's options and stream format), `appInfo.js` (product name and release repo), `assistant.js` (the assistant's name = its chat folder).
- `tests/e2e/` — end-to-end tests. `harness.js` launches Electron with `--user-data-dir` and `--remote-debugging-port` and drives the window over the DevTools protocol, against a stand-in provider on localhost; no extra dependency, and nothing in `src/` knows about it. A native dialog cannot be driven: `pickPath()` hands the app a path the way a drop does.
- `tests/` — `node:test` + `node:assert/strict`, one file per module. `imports.test.js` checks that every name imported between the app's modules is exported there (ESLint does not, and in the app a wrong name stops the page from starting). Renderer modules that are tested import nothing from the DOM at load time; keep it that way when you want a module testable.
- The only runtime dependency is `electron-updater`. Everything else is devDependencies. Do not add a dependency, a bundler or a framework without being asked.

## Rules
- Every user-facing string goes through `t('key')` from `src/shared/i18n.js`; add the key to all of `en`, `es`, `ja`, `zh-CN` in `src/shared/locales/` (the i18n test enforces key parity, placeholder preservation, that every key is used, and that every literal key passed to `t()` exists). Procedure: skill `add-ui-string`.
- Every conversation is stored under `chats/Assistant/`. The main process pins all `chats:*` IPC calls to that folder and serves only `uploads/` over `tavern://`. An existing data folder may still hold `characters/`, `worlds/`, `User Avatars/`, `user/personas.json` and other folders under `chats/` from before the split: never read, write, move or delete them (storage tests enforce this).
- Recall (`memory.js`): `index/memory.db` is derived data, rebuilt from `chats/Assistant/*.jsonl` and `documents/` at any time; never store anything only there. Recall is off until the user turns it on, because what it finds is sent to the provider. A deleted conversation or document must leave the index in the same step, and `search` uses nothing from a file that has changed since it was indexed (a deleted message must not be sent). What a reply was given is recorded on it (`extra.sources`) and shown.
- The renderer is untrusted. A new capability is an IPC handler in `ipc.js` plus its entry in `preload.cjs`; a path that comes from the renderer is accepted only if the user picked it (`assertMinted`). Procedure: skill `add-ipc-channel`.
- Files listed under "Sibling repository" in `CONTRIBUTING.md` stay byte-identical with StoryChat; a change to one of them goes to both repos. Keep such a change free of anything only one product has.
- Provider defaults, endpoints, and key URLs live only in `src/shared/providers.js`.
- Accounts with Anthropic and OpenAI (a Claude or ChatGPT subscription) are used only through their makers' own programs. The app has no sign-in of its own for them and must not get one (no "Sign in with ChatGPT", no Claude login, no reading of a program's stored tokens): their terms allow a subscription in their own programs, not in a third party's. An API key the user pastes is the only other way in. (OpenRouter's browser sign-in is a different thing: OpenRouter offers it to apps.)
- Command-line agents (`cliAgents.js`): the app starts the program the user installed, as published, with documented options, and nothing else. Never ship, patch or wrap the program; never read, store or pass on its sign-in or tokens; never start it with an option that lets it run commands or change files (`claudeCodeArgs`/`codexCliArgs` and their tests hold the list); never through a shell. The two switches (`settings.cliAgents`) belong to the main process: they change only in `storage.setCliAgents`, after a native confirmation, and `saveSettings` ignores what the page sends for them. The program's name comes from the table, never from the page. What a program may read, when the user allows it, is `readableDirs()`: documents, conversations, uploads; never `user/` (settings and API keys). They are not in `providers.js` (a sibling file): `state.js` joins the two tables for the views.
- Network requests in the main process go through the injected fetch (`setFetch` in `llm.js`, `fetchImpl` in `ipc.js`), not the global `fetch`: only the injected one follows the system proxy.
- Controls use the stroke icons in `src/renderer/js/icons.js` (`icon('name')`), never emoji or stray glyphs; every colour is one `light-dark(light, dark)` value in `styles.css`.
- Every release: add a `WHATS_NEW` entry at the top of `src/shared/whatsnew.js` (`en` required), then bump `package.json` version — the whatsnew test checks they match. Full procedure: `RELEASING.md` (skill `release`).
- Releases are created as DRAFTS by `build.yml` and published by hand only after every job has attached its assets (including `latest*.yml`), otherwise the in-app updater 404s. Never publish a release from the GitHub UI mid-build.
- Third-party GitHub Actions are pinned to commit SHAs; keep them pinned when updating.
- Commit messages are plain prose: no `Co-Authored-By`, no AI-attribution trailers, no emoji. Do not commit or push unless asked. Never push a `v*` tag unless asked: it starts a release build.

## Skills
Step-by-step procedures for recurring tasks live in `.claude/skills/<name>/SKILL.md`. `.claude/` is gitignored (local tooling), so a fresh clone does not have them. Any agent can read them as plain Markdown.

- `run-openchat` — launch and drive the real app (click, type, screenshot) to verify a UI change.
- `add-ui-string` — add, rename or remove a user-facing string in all four locales.
- `add-ipc-channel` — give the renderer a new main-process capability, or push an event to it.
- `sync-sibling` — find which sibling files have drifted from StoryChat and carry a change across.
- `release` — cut a release. Run it only when the maintainer asks for a release.
