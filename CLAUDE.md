# OpenChat — agent notes

Electron desktop app for general AI chat (one built-in assistant). Vanilla JS, ESM, no bundler.

Role-play (characters, personas, world lore) is NOT part of this app: it lives in the sibling repo `cvl121/storychat` (private), which was split off from this codebase. Do not add it back here.

## Commands
- `npm start` — run the app (`electron .`)
- `npm test` — `node --test tests/*.test.js` (pure Node; nothing needs Electron)
- `npm run lint` — ESLint flat config (`eslint.config.js`); CI runs lint before tests
- Node 22+ (`.nvmrc`); `npm ci` before anything else

## Architecture
- `src/main/` — main process (ESM): windows, IPC, storage, LLM/image requests, updates, the OpenRouter browser sign-in (`openrouterAuth.js`: PKCE with a loopback callback; the authorization URL is built in the main process, never taken from the renderer). `preload.cjs` is the only CommonJS file (Electron preload) and exposes `window.tavern`.
- `src/renderer/` — sandboxed UI (`index.html`, `js/`, `js/views/`); talks to main only through `window.tavern`.
- `src/shared/` — Electron-free modules imported by both sides: `i18n.js` + `locales/`, `providers.js`, `whatsnew.js`, `version.js`, `filenames.js`, `text.js`, `appInfo.js` (product name and release repo), `assistant.js` (the assistant's name = its chat folder).
- No bundler, no build step; the only runtime dependency is `electron-updater`. Everything else is devDependencies.
- `tests/` — `node:test` + `node:assert/strict`, one file per module.

## Rules
- Every user-facing string goes through `t('key')` from `src/shared/i18n.js`; add the key to all of `en`, `es`, `ja`, `zh-CN` in `src/shared/locales/` (the i18n test enforces key parity, placeholder preservation, that every key is used, and that every literal key passed to `t()` exists).
- Every conversation is stored under `chats/Assistant/`. The main process pins all `chats:*` IPC calls to that folder and serves only `uploads/` over `tavern://`. An existing data folder may still hold `characters/`, `worlds/`, `User Avatars/`, `user/personas.json` and other folders under `chats/` from before the split: never read, write, move or delete them (storage tests enforce this).
- Files listed under "Sibling repository" in `CONTRIBUTING.md` stay byte-identical with StoryChat; a change to one of them goes to both repos.
- Provider defaults, endpoints, and key URLs live only in `src/shared/providers.js`.
- Controls use the stroke icons in `src/renderer/js/icons.js` (`icon('name')`), never emoji or stray glyphs; every colour is one `light-dark(light, dark)` value in `styles.css`.
- Every release: add a `WHATS_NEW` entry at the top of `src/shared/whatsnew.js` (`en` required), then bump `package.json` version — the whatsnew test checks they match. Full procedure: `RELEASING.md`.
- Releases are created as DRAFTS by `build.yml` and published by hand only after every job has attached its assets (including `latest*.yml`), otherwise the in-app updater 404s. Never publish a release from the GitHub UI mid-build.
- Third-party GitHub Actions are pinned to commit SHAs; keep them pinned when updating.
- Commit messages are plain prose: no `Co-Authored-By`, no AI-attribution trailers, no emoji. Do not commit or push unless asked.
