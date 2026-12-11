# OpenChat — agent notes

Electron desktop app for general AI chat (one built-in assistant). Vanilla JS, ESM, no bundler, no framework, no build step.

Role-play (characters, personas, world lore) is NOT part of this app: it lives in the sibling repo `cvl121/storychat` (private), which was split off from this codebase. Do not add it back here.

`CLAUDE.md` only imports this file. Edit this file, not that one.

## Commands
- `npm ci` before anything else. Node 22+ (`.nvmrc`).
- `npm start` — run the app (`electron .`)
- `npm test` — `node --test tests/*.test.js` (pure Node; nothing needs Electron)
- `node --test tests/<name>.test.js` — one test file
- `npm run test:e2e` — `node --test tests/e2e/*.e2e.js`: starts the real app on a throwaway data folder and drives its window (about ten seconds; a window opens on screen). Not part of `npm test` or CI.
- `npm run lint` — ESLint flat config (`eslint.config.js`)

## Before you call a change done
1. `npm run lint && npm test`. CI (`.github/workflows/test.yml`) runs both, lint first, on Ubuntu and Windows: no POSIX-only paths or shell assumptions in code or tests.
2. A change to what the user sees is not verified by `npm test`: it never opens a window. Run `npm run test:e2e`, and add a step to it for a new flow. For how something looks, run the app and look at it (skill `run-openchat`).
3. If you touched a sibling file (see Rules), say so in your summary. The maintainer carries it to StoryChat (skill `sync-sibling`).

## Architecture
- `src/main/` — main process (ESM).
  - `main.js` — window, menu, `tavern://` protocol, startup, the proxy-aware `systemFetch`.
  - `ipc.js` — every IPC handler. `preload.cjs` — the only CommonJS file; exposes `window.tavern`, the renderer's whole reach.
  - `storage.js` — settings, chats (JSONL, written through a worker), presets, uploads, data-folder import.
  - `llm.js` — request building and streaming for every provider.
  - `memory.js` — recall: a full-text index (`node:sqlite`, FTS5) over the conversations and the document library, searched before every send. Lexical only; no embeddings, no dependency.
  - `openrouterAuth.js` — OpenRouter browser sign-in (PKCE with a loopback callback; the authorization URL is built in the main process, never taken from the renderer).
  - `updates.js`, `autoUpdate.js` — update check and in-app update. `zip.js` — archive reading.
- `src/renderer/` — sandboxed UI (`index.html`, `styles.css`, `js/`, `js/views/`); talks to main only through `window.tavern`.
  - `js/app.js` — startup, appearance, onboarding, shortcuts. `js/state.js` — the shared `state` object and settings helpers.
  - `js/views/chat.js` (the conversation, by far the largest file), `sidebar.js`, `settings.js`.
  - `js/util.js` (`el()`, dialogs, toast), `components.js` (form rows, `iconBtn`), `icons.js`, `markdown.js`, `streamSplit.js`, `promptBuilder.js`, `imageFlow.js`, `recall.js` (what to look up for a question, how a found passage reads in the prompt).
- `src/shared/` — Electron-free modules imported by both sides: `i18n.js` + `locales/`, `providers.js`, `whatsnew.js`, `version.js`, `filenames.js`, `text.js`, `dataurl.js`, `documentTypes.js`, `appInfo.js` (product name and release repo), `assistant.js` (the assistant's name = its chat folder).
- `tests/e2e/` — end-to-end tests. `harness.js` launches Electron with `--user-data-dir` and `--remote-debugging-port` and drives the window over the DevTools protocol, against a stand-in provider on localhost; no extra dependency, and nothing in `src/` knows about it. A native dialog cannot be driven: `pickPath()` hands the app a path the way a drop does.
- `tests/` — `node:test` + `node:assert/strict`, one file per module. Renderer modules that are tested import nothing from the DOM at load time; keep it that way when you want a module testable.
- The only runtime dependency is `electron-updater`. Everything else is devDependencies. Do not add a dependency, a bundler or a framework without being asked.

## Rules
- Every user-facing string goes through `t('key')` from `src/shared/i18n.js`; add the key to all of `en`, `es`, `ja`, `zh-CN` in `src/shared/locales/` (the i18n test enforces key parity, placeholder preservation, that every key is used, and that every literal key passed to `t()` exists). Procedure: skill `add-ui-string`.
- Every conversation is stored under `chats/Assistant/`. The main process pins all `chats:*` IPC calls to that folder and serves only `uploads/` over `tavern://`. An existing data folder may still hold `characters/`, `worlds/`, `User Avatars/`, `user/personas.json` and other folders under `chats/` from before the split: never read, write, move or delete them (storage tests enforce this).
- Recall (`memory.js`): `index/memory.db` is derived data, rebuilt from `chats/Assistant/*.jsonl` and `documents/` at any time; never store anything only there. Recall is off until the user turns it on, because what it finds is sent to the provider. A deleted conversation or document must leave the index in the same step. What a reply was given is recorded on it (`extra.sources`) and shown.
- The renderer is untrusted. A new capability is an IPC handler in `ipc.js` plus its entry in `preload.cjs`; a path that comes from the renderer is accepted only if the user picked it (`assertMinted`). Procedure: skill `add-ipc-channel`.
- Files listed under "Sibling repository" in `CONTRIBUTING.md` stay byte-identical with StoryChat; a change to one of them goes to both repos. Keep such a change free of anything only one product has.
- Provider defaults, endpoints, and key URLs live only in `src/shared/providers.js`.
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
