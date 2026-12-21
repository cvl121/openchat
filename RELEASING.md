# Releasing OpenChat

Releases are produced by `.github/workflows/build.yml` on a `v*` tag. The
release is created as a **draft** and must be published by hand at the end;
the in-app updater reads `latest.json` from the *latest published* release,
and that file is attached by the workflow's last job, once every platform has
attached its update. Publishing before it is there leaves "Download & Install"
with nothing to download.

## 1. Prepare the version

1. Add a `WHATS_NEW` entry at the top of `src/shared/whatsnew.js` for the new
   version. `en` is required; `es`, `ja`, `zh-CN` are optional and fall back
   to English. Keep items user-facing.
2. Bump `version` in `package.json` (and `package-lock.json`, e.g.
   `npm version X.Y.Z --no-git-tag-version`). It is the app's version
   everywhere: `src-tauri/tauri.conf.json` points at it, and the version in
   `src-tauri/Cargo.toml` is not used.
3. `npm run lint && npm test` — the whatsnew test fails if
   `WHATS_NEW[0].version` and `package.json` disagree.
4. Commit on `main`: `Release X.Y.Z: add What's New notes and bump version`.

## 2. Tag and push

```sh
git tag vX.Y.Z
git push origin main vX.Y.Z
```

The tag push starts `Build`: `build` (windows-latest: the NSIS installer;
ubuntu-22.04: AppImage and deb), `build-mac` (Apple silicon, Developer ID
signature, notarization) and, after both, `manifest`. Every job runs in the
`release-signing` environment. Each build job first checks that the tag equals
`v` + the `package.json` version (a mismatch fails the job before anything is
built), runs `npm test`, builds with `npx tauri build`, and attaches its
installers and the signature of its update (`*.sig`) to the GitHub Release for
the tag with `draft: 'true'`. The first job to finish creates the draft; later
jobs add to it. `manifest` then writes `latest.json` from the three signatures
(`.github/scripts/updater-manifest.mjs`) and attaches it: it fails if a
platform's update is missing.

## 3. Wait, then publish

1. Watch the run until **all four** jobs are green
   (`gh run watch` or the Actions tab).
2. Check the draft has everything:
   `gh release view vX.Y.Z --json assets --jq '.assets[].name'`
   - macOS: `OpenChat_X.Y.Z_aarch64.dmg`, `OpenChat_X.Y.Z_aarch64.app.tar.gz` + `.sig`
   - Windows: `OpenChat_X.Y.Z_x64-setup.exe` + `.sig`
   - Linux: `OpenChat_X.Y.Z_amd64.AppImage` + `.sig`, `OpenChat_X.Y.Z_amd64.deb`
   - `latest.json`, whose three `url`s name exactly those update files
3. Publish: `gh release edit vX.Y.Z --draft=false`
   (add release notes with `--notes` / `--notes-file` if wanted).

Publishing triggers `prune-releases.yml`, which deletes every other
*published* release so the Releases page only ever shows the newest build
(drafts and tags are untouched).

## If a job fails

Fix the cause, then re-run only what is needed from the Actions tab with
**Run workflow** on `Build`, setting `release_tag` to `vX.Y.Z`. Run it from
`main` (the signing environment only admits `main` or `v*` tags): the workflow
definition comes from the branch, but every job checks out and builds the
*tag's* source, so the installers match what the other platforms shipped. That
makes a dispatch the fix for a workflow or runner problem only — if the app
source itself needs a change, release a new version instead. Manual
dispatches also force `draft: 'true'` (an empty draft input would publish the
release as soon as the first job attached), so the draft stays a draft until
you run step 3. For the same reason, never dispatch against a tag whose
release is already published: it would be pulled back to a draft, and with
older releases pruned the updater would have no published release to read. Do not edit the draft's published state from the GitHub UI
while a build is running.

## Signing

Two things are signed, with different keys, both secrets of the
`release-signing` environment:

- **The updater key** signs every platform's update; the app checks an update
  against the public half in `src-tauri/tauri.conf.json`
  (`plugins.updater.pubkey`) and installs nothing that does not match.
  `TAURI_SIGNING_PRIVATE_KEY` is the private key's text (the file
  `npx tauri signer generate` wrote), `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` its
  password (empty if it has none). Keep the private key somewhere safe outside
  the repository: once a release is out, an app that is installed accepts
  updates signed with this key only, so losing it means every user has to
  download the next version by hand.
- **The Developer ID certificate** signs and notarizes the macOS app:
  `CSC_LINK` (the certificate as a base64-encoded `.p12`), `CSC_KEY_PASSWORD`,
  `APPLE_ID`, `APPLE_APP_SPECIFIC_PASSWORD`, `APPLE_TEAM_ID`. Signing prints
  the certificate's name into the build log, which is public:
  `APPLE_SIGNER_NAME` holds that name as the certificate spells it (what
  stands between `Developer ID Application: ` and the team id), and the job
  masks it before it builds, and stops if the secret is missing. Windows and
  Linux installers carry no code signature.

## Notes

- The macOS app needs macOS 27 or later
  (`bundle.macOS.minimumSystemVersion` in `src-tauri/tauri.conf.json`), and is
  built for Apple silicon only. The runner image of `build-mac` must have an
  Xcode that knows that system version.
- Versions up to 0.9.12 were built on Electron and look for `latest*.yml`,
  which is no longer published: an installed copy of one of them does not
  update itself to a later version. Its update banner still links to the
  release page; the data folder is the same, so nothing is lost by installing
  the new version over it.
- Bump Tauri majors deliberately (Dependabot only proposes minors/patches
  for it) and smoke-test the packaged app on at least one platform.
- Third-party actions in the workflows are pinned to commit SHAs. When
  bumping one, verify the SHA against the upstream tag.
