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

## Relation to StoryChat

This app and StoryChat (the role-play app, kept in the private repository `cvl121/storychat`) were one codebase until they were split. They are separate apps now: no file is kept identical between them, and a fix made here is ported to the other by hand only where it still applies. For the maintainer: to compare, fetch the other repository with `--no-tags` (its release tags must never be pushed here: a pushed `v*` tag starts a release build).
