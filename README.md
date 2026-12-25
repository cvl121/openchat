# OpenChat

[![Test](https://github.com/cvl121/openchat/actions/workflows/test.yml/badge.svg)](https://github.com/cvl121/openchat/actions/workflows/test.yml)
[![License: AGPL v3](https://img.shields.io/badge/License-AGPLv3-blue.svg)](LICENSE)
[![Status: Beta](https://img.shields.io/badge/status-beta-orange.svg)](https://github.com/cvl121/openchat/releases/latest)

> **OpenChat is in beta.** It's stable for daily use, but expect rough edges and occasional breaking changes before 1.0. The project currently has a single maintainer, who aims to ship updates roughly every one to four weeks on a best-effort basis.

**OpenChat** — a fast, local-first, open-source desktop AI chat app: a clean general-purpose assistant with conversation history, file uploads, and image generation. (Character role-play, which earlier versions bundled as "Story mode", is no longer part of OpenChat.)

OpenChat is built for instant startup, no server, no browser tabs, all data on your machine. It is a [Tauri](https://tauri.app) app: a small native program written in Rust that shows its interface in the webview your system already has, so there is no browser engine to download or keep in memory. The interface itself is plain JavaScript with no framework and nothing to compile.

| Light | Dark |
|---|---|
| ![OpenChat in light mode](docs/screenshot-light.png) | ![OpenChat in dark mode](docs/screenshot-dark.png) |

## Highlights

- **Speaks your language** — the entire UI is available in **English, Spanish, Simplified Chinese, and Japanese**. It follows your system language automatically, or pick one in Settings → General → Language. Dates, relative times, search, and token counting are locale-aware, and the app menu switches too.
- **Local & self-hosted first, or bring your own key** — built around running local or self-hosted models via **Local / Self-Hosted** (Ollama, LM Studio, llama.cpp, vLLM, or any OpenAI-compatible server — no API key required, with one-click address presets and live model discovery). If you choose a cloud API provider, **OpenRouter** is recommended (one key or browser sign-in unlocks hundreds of models), alongside **NanoGPT**, OpenAI, Anthropic Claude, and Google Gemini, plus **NovelAI** for image generation.
- **Attachments & images** — attach images, PDFs and text files to messages (multimodal models see the images, text files are inlined, PDFs go to the providers that read them), and image-capable models can reply with images that are saved locally.
- **Local-first** — conversations, settings, and API keys never leave your machine except as requests to your chosen AI provider. The only other network calls are an optional once-a-day version check against GitHub Releases (Settings → General) and an anonymous fetch of OpenRouter's public model catalog to show reference pricing for other providers' models (cached for ~6 hours).
- **Portable formats** — conversations are plain JSONL files (the SillyTavern chat format) that import and export one by one, and generation presets import from and export to SillyTavern preset JSON.
- **Two user modes** — Regular mode keeps the UI clean and simple; Advanced mode unlocks deep customization of AI responses (see below).

## Features

### Chat
- **Streaming responses** rendered live as tokens arrive, with a Stop button / Escape key — plus automatic retry with backoff on rate limits and server errors, and a stall timeout so a dead connection never hangs a chat
- **File uploads** — attach images, PDFs and text files via the attach button or drag-and-drop, or paste images from the clipboard; images go to multimodal models as image parts, text files are inlined into the prompt, and PDFs are sent as files to OpenRouter (text extraction), OpenAI, Claude and Gemini
- **Image generation** — enable in Settings → Images to get an image button that sends your prompt to a dedicated image provider/model (separate from your chat model) — an image-capable OpenRouter or Gemini model, or NovelAI's diffusion models with their canvas size, steps, guidance, sampler, and undesired-content options right there; generated images render in the chat and can be saved to Downloads or any folder. Asking the chat model for an image in a plain message also works: if the chat model can't produce one, the request is automatically re-routed to your image model
- **Assistant prompt & conversation instructions** — set the assistant's system prompt in Settings → General, and add per-conversation instructions with the note button in the toolbar
- **Chat compression** — long chats are summarized in the background (threshold configurable) so each new reply stops resending the full history; Advanced mode can customize the summarization prompt
- **Memory** — turn it on in Settings → Memory and the app keeps a searchable index of your conversations, and of text documents you add, on your computer. Before each message it looks up the passages that bear on your question and adds them to the prompt, so the same recall works with every provider. Each reply lists what it was given. Off by default: the passages it finds are sent to your AI provider with the message.
- **Token counters** — live token estimate for your draft, plus a per-conversation counter (with compressed-message count) in the toolbar; estimates are script-aware (CJK text is counted at ~1 token per character) so context trimming works correctly for Japanese, Chinese, and Korean chats
- **Account balance** — OpenRouter users see their remaining credits in Settings → API
- **Live model pickers** — model lists load automatically from your local server (or once an API key is entered for cloud providers), with context window sizes where reported
- **Swipes** — generate alternative responses and page between them; older messages with stored swipes stay pageable
- **Message editing** — edit, delete, or copy any message, and regenerate the last response; "Save & Regenerate" re-runs the reply after editing any of your messages (editing an older one rewinds the chat to it); undo up to 10 steps with Cmd+Z
- **Continue** — extend the last response in place
- **Branching** — fork any message into a new chat file; the original stays untouched in History
- **Quick model switcher** — click the model chip in the toolbar to search the provider's model list or jump back to a recent model, without a trip to Settings
- **Conversations** — every conversation auto-saves and gets an automatic title; rename, pin, export (Markdown or JSONL), or delete from the sidebar (right-click), and import SillyTavern/OpenChat `.jsonl` chats. Deletions go to the OS trash, not straight to oblivion
- **Unified search** — search the current conversation or all chats from one dialog; matching is case- and accent-insensitive ("jose" finds "José"), and results jump straight to the matching message
- **Markdown** — headers, bold, italics, blockquotes, nested and numbered lists, tables, strikethrough, links, rules, and code blocks with syntax highlighting and a copy button, with all input HTML-escaped
- **Links & code** — markdown and bare URLs open safely in your browser (http/https only); fenced code blocks get language-aware syntax highlighting (JS/TS, Python, JSON, Bash, CSS, HTML) and a one-click copy button — still zero dependencies
- **In-app updates** — a daily check against GitHub Releases shows a banner when a new version is out (toggle or run manually in Settings → General; no data about you is sent); one click downloads the update and restarts into it (macOS, Windows, and Linux AppImage — deb installs and source checkouts link to the release instead), and after you update, a one-time What's New dialog summarizes the changes in your language

## Regular vs. Advanced Mode

Switch in **Settings → General → User Mode**.

| | Regular | Advanced |
|---|---|---|
| Provider, API key, model picker | ✓ | ✓ |
| Temperature, max tokens, streaming toggle | ✓ | ✓ |
| Chat styling, themes, assistant prompt | ✓ | ✓ |
| Full samplers (top-p, top-k, min-p, top-a) | | ✓ |
| Repetition control (frequency/presence/repetition penalties) | | ✓ |
| Stop sequences, seed, context size | | ✓ |
| **Generation presets** (save/load, SillyTavern import/export) | | ✓ |
| Base URL overrides (proxies, OpenAI-compatible endpoints) | | ✓ |
| Developer mode (live API request/response log, command-line agents) | | ✓ |

Regular mode is the default — everything works out of the box with sensible parameters. Advanced mode is for users who want to tune exactly how the AI responds.

## AI Providers

| Provider | What you need | Notes |
|----------|---------------|-------|
| Local / Self-Hosted | Running server (API key optional) | **Default.** Ollama, LM Studio, llama.cpp, vLLM, or any OpenAI-compatible server (`http://localhost:11434/v1` by default, with one-click presets and live `/models` discovery). |
| [OpenRouter](https://openrouter.ai) | Sign in, or API key | **Recommended for cloud APIs.** Hundreds of models, live model list, credit balance display, advanced samplers passed through. |
| [NanoGPT](https://nano-gpt.com) | API key | Pay-as-you-go aggregator with hundreds of models; live model list with context sizes and pricing, advanced samplers passed through. |
| [OpenAI](https://platform.openai.com) | API key | GPT models via Chat Completions. |
| [Anthropic Claude](https://console.anthropic.com) | API key | Messages API with proper system-prompt and turn-alternation handling. |
| [Google Gemini](https://aistudio.google.com) | API key | Streaming via SSE. |
| [NovelAI](https://novelai.net) | Persistent API token | Image generation only (the image button): NAI Diffusion V3–V5 models with size/steps/sampler/guidance options, Anlas balance shown in Settings → Images. Pair it with any chat provider above. |

All requests are made by the app's native side, never by the page (no CORS issues), follow your system's proxy settings, and stream. Rate limits and server errors retry automatically with backoff; a stalled stream times out after two minutes. OpenAI reasoning models (o-series, GPT-5) get their parameter quirks (`max_completion_tokens`, unsupported sampler settings omitted) handled for you. Use **Settings → API → Test Connection** to verify a key with a tiny request.

### Command-line agents (Claude Code, Codex CLI)

If you have [Claude Code](https://claude.com/claude-code) or [Codex CLI](https://developers.openai.com/codex/cli) installed and signed in, OpenChat can ask it for replies in place of an API key. Switch it on under Settings → Developer (Advanced mode, with Developer mode on), confirm, then pick the program as the provider under Settings → API.

What OpenChat does, and does not do:

- It starts the program you installed, exactly as its maker published it, with documented options. It does not ship, modify or wrap a copy.
- It never reads, stores or forwards the program's sign-in. You sign in with the program itself, in a terminal (`claude`, `codex login`); usage is on your own account with its maker, under their terms. OpenChat has no sign-in of its own for a Claude or ChatGPT subscription: those are used only through their makers' programs.
- It asks for a reply only. Claude Code is started with no tools at all. Codex CLI is started in its read-only sandbox.
- The conversation stays in OpenChat and is handed over in full on each turn, so edit, regenerate, branch and memory work as with any provider. Sampling settings and attachments do not apply.

A second switch lets the program read (never change) what OpenChat stores for you: your document library, your conversations and the files attached to them. Your settings and API keys are never included. Claude Code is then given three reading tools, confined to those folders; an attached image, which cannot be sent to a program the way it is sent to an API, is named to it by where it is, so that it can open it. Codex CLI's read-only sandbox is set by Codex, not by OpenChat: OpenChat cannot narrow what it reads.

Both switches are off by default and each asks you to confirm in a system dialog. Whether a subscription plan covers this kind of use is between you and the program's maker; see [Anthropic's](https://code.claude.com/docs/en/legal-and-compliance) and [OpenAI's](https://openai.com/policies/) terms.

## Getting Started

**Download**: grab the installer for your platform from the [latest release](https://github.com/cvl121/openchat/releases/latest) — macOS builds (a DMG for Apple silicon; macOS 27 or later) are signed and notarized; a Windows 10/11 installer is included (unsigned for now, so SmartScreen may ask you to confirm via "More info → Run anyway"); Linux ships as AppImage and deb. Only the newest release is kept downloadable — older installers are pruned automatically, and the in-app updater always moves you to the current version.

**Or run from source**:

```bash
cd openchat
npm install
npm start
```

Running from source needs [Node.js](https://nodejs.org) 22 or later and [Rust](https://rustup.rs) (and, on Linux, the [packages Tauri builds against](https://tauri.app/start/prerequisites/)). The first `npm start` compiles the app, which takes a few minutes.

1. **Connect** — OpenChat defaults to **Local / Self-Hosted**: the first-run wizard lets you point at Ollama, LM Studio, llama.cpp, vLLM, or another OpenAI-compatible server and test the connection with no API key required. If you choose to use a cloud API provider instead, **OpenRouter** is recommended (and offers **Sign in with OpenRouter** in your browser so there is nothing to paste).
2. **Chat** — just send a message to the assistant.

### Importing an Existing Data Folder

Settings → Data → **Import Data Folder**: select an existing OpenChat data folder (same layout — `chats/`, `presets/`, `uploads/`, `documents/`) and its conversations, their attachments, its presets and its Memory documents are copied over. The memory index is not copied: it is rebuilt from what was imported. Anything else in that folder is left alone.

## FAQ

**Which provider should I start with?** If you run models on your own machine or network, start with **Local / Self-Hosted** (Ollama, LM Studio, llama.cpp, vLLM) — no account or API key needed. If you choose to use a cloud API provider, **OpenRouter** is recommended: one key (or browser sign-in) gives you hundreds of models (including some free ones), a live searchable model list, and a credit-balance display. [NanoGPT](https://nano-gpt.com) is a similar one-key aggregator if you prefer it.

**What does OpenChat cost?** The app is free and open source. Cloud providers bill you directly for what you use through your own API key; nothing goes through us.

**Is my chat data private?** Everything is stored on your machine (see [Data Storage](#data-storage)). Messages are sent only to the provider you configured, and API keys are encrypted at rest where the OS supports it. See the Local-first bullet above for the two other network calls the app makes.

**How do I move to a new machine?** Copy your data folder over, then Settings → Data → Import Data Folder. API keys are not part of the import (they're encrypted per-machine) — re-enter them once.

**Connection problems?** Use Settings → API → Test Connection — it verifies your key with a tiny request and reports the exact provider error if one comes back.

## Keyboard Shortcuts

| Shortcut | Action |
|----------|--------|
| Cmd/Ctrl + N | New chat |
| Cmd/Ctrl + F | Search |
| Cmd/Ctrl + Shift + H | Chat history |
| Cmd/Ctrl + R | Regenerate last response |
| Cmd/Ctrl + Z | Undo message edit/delete |
| Cmd/Ctrl + , | Settings |
| Cmd/Ctrl + \ | Toggle sidebar |
| Ctrl + Tab / Ctrl + Shift + Tab | Next / previous conversation |
| Enter / Shift+Enter | Send / newline (configurable; Cmd/Ctrl+Enter sends when send-on-Enter is off) |
| ↑ (in empty input) | Edit your last message |
| Cmd/Ctrl + Enter / Escape (while editing a message) | Save / cancel the edit |
| Escape | Stop generating / close dialog |

## Data Storage

Everything lives in one folder — macOS: `~/Library/Application Support/OpenChat/`, Windows: `%APPDATA%\OpenChat\`, Linux: `~/.config/OpenChat/`:

| Data | Format | Location |
|------|--------|----------|
| Conversations | JSONL (line 1 = metadata, then one message per line) | `chats/Assistant/` |
| Settings & API keys | JSON — keys encrypted at rest with a key the OS credential store keeps (macOS Keychain, Windows Credential Manager, Linux Secret Service/keyring); stored in plain text if no credential store is available | `user/settings.json` |
| Presets | JSON | `presets/` |
| Uploads & generated images | Original files | `uploads/` |
| Command-line agent workspace | An empty folder the programs are started in | `agent-workspace/` |

## Not (Yet) Implemented

These features were left out for now to keep OpenChat focused on core functionality, speed, and ease of use:

- Dedicated image-generation pipelines beyond NovelAI (DALL-E / Stability) — image responses from image-capable chat models are supported
- Message drag-reorder
- Per-conversation chat style overrides (global styling is supported)

## Contributing

Contributions are welcome, with one ground rule up front: **pull requests are by invitation**. To keep the project maintainable, PRs are only accepted from approved contributors, and PRs from other accounts are closed automatically — see [CONTRIBUTING.md](CONTRIBUTING.md). OpenChat has a single maintainer for now, so allow a few days for responses to issues.

Found a security vulnerability? Please report it privately — see [SECURITY.md](SECURITY.md).

**How to contribute:**

1. **Report bugs or request features** on the [issue tracker](https://github.com/cvl121/openchat/issues). For bugs, include your OS, the OpenChat version (Settings → General), and steps to reproduce.
2. **Want to submit code?** Open an issue first describing the change you have in mind. If it's a good fit, we'll discuss the approach there and invite you to contribute.
3. **Before a PR**: keep the interface dependency-free (plain JavaScript, no framework, nothing to compile) and add a Rust dependency only when there is no way around it, match the surrounding code style, and make sure `npm run lint` and `npm test` pass. Tests run on every pull request and on pushes to main.
4. **Translations**: the UI is localized via plain-JS dictionaries in `src/shared/locales/` (one flat `'key': 'string'` file per language, English as the source of truth). Fixing a translation is a normal code change; proposing a new language starts with an issue. A test enforces that every locale has exactly the English key set with all `{placeholders}` intact, so `npm test` will catch mistakes.
5. **Good first contributions**: translation fixes, bug reports with clear reproduction steps, and documentation improvements are the easiest ways to get involved — and the fastest route to a contributor invitation.
6. **Code conventions**: user-facing text never lives in components — add a key to `src/shared/locales/en.js` (and every other locale) and reference it with `t('key')`. Build DOM through the `el()` helper in `src/renderer/js/util.js` rather than `innerHTML`. New behavior should come with a unit test: in `tests/` for the interface, in its crate for the Rust side.

### Development

```bash
git clone https://github.com/cvl121/openchat && cd openchat
npm install
npm start     # build and run the app
npm test      # run the unit tests (node --test, then cargo test)
```

Layout: `src-tauri/` is the native side, in Rust (the window, the menu and the commands the interface can call in `src/`; LLM providers in `crates/llm`, the disk layer in `crates/store`, the memory index in `crates/memory`), `src/renderer/` is the UI (views in `js/views/`, prompt assembly in `js/promptBuilder.js`, its way to the native side in `js/bridge.js`), and `src/shared/` holds what both sides use (provider registry, i18n runtime and locale dictionaries, text helpers). [AGENTS.md](AGENTS.md) describes it in full.

Debugging tips: switch to Advanced mode and open Settings → Developer for a live log of every API request and response; app data (including chat JSONL you can inspect directly) lives in the user-data directory listed under [Data Storage](#data-storage); the JavaScript tests run in about a second (`npm run test:js`), so running them after every change to the interface is cheap.

## License

OpenChat is free software, licensed under the [GNU Affero General Public License v3.0](LICENSE). You may redistribute and/or modify it under the terms of the AGPL; any distributed modified version must also be licensed under the AGPL and make its source available — including when the modified version is offered to users over a network.
