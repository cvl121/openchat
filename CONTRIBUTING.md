# Contributing to OpenChat

Thanks for your interest in OpenChat!

## Pull requests are by invitation

To keep the project maintainable, **pull requests are only accepted from
approved contributors**. PRs from other accounts are closed automatically.

If you'd like to contribute:

1. **Open an issue first** describing the bug or the change you have in mind.
2. If it's a good fit for the project, we'll discuss the approach there and
   invite you to contribute.

## Bug reports

Bug reports are always welcome — the issue form asks for your OS, the OpenChat
version (Settings → General), and steps to reproduce.

## Security vulnerabilities

Please report vulnerabilities privately via
[GitHub's private vulnerability reporting](https://github.com/cvl121/openchat/security/advisories/new),
not the public issue tracker — see [SECURITY.md](SECURITY.md).

## Pace

OpenChat currently has a single maintainer. Releases aim for roughly every
one to four weeks on a best-effort basis, and responses to issues can take a
few days.

## Sibling repository

This app and StoryChat (the role-play app, kept in the private repository `cvl121/storychat`) were one codebase until they were split. These files are kept identical in both repositories so a fix can be carried across with `git cherry-pick -x` or `git format-patch` / `git am -3`:

- `src/main/llm.js`, `src/main/zip.js`, `src/main/updates.js`, `src/main/autoUpdate.js`
- `src/shared/providers.js`, `i18n.js`, `version.js`, `text.js`, `filenames.js`, `dataurl.js`
- `src/renderer/js/markdown.js`, `imageFlow.js`, `components.js`, `util.js`, `promptBuilder.js`
- their tests, `eslint.config.js`, and the workflows under `.github/workflows/`

A change to one of them is carried to the sibling by the maintainer; contributors do not need access to it, but a pull request that touches these files should say so. For the maintainer: to fetch the other repository for a cherry-pick, add it as a remote and fetch with `--no-tags` (its release tags must never be pushed here: a pushed `v*` tag starts a release build). Everything else has diverged and is ported by hand.
