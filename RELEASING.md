# Releasing OpenChat

Releases are produced by `.github/workflows/build.yml` on a `v*` tag. The
release is created as a **draft** and must be published by hand at the end;
the in-app updater (`electron-updater`) reads the *latest published* release,
so publishing before every platform has attached its `latest*.yml` makes
"Download & Install" 404 for users. macOS (signed + notarized) always finishes
last.

## 1. Prepare the version

1. Add a `WHATS_NEW` entry at the top of `src/shared/whatsnew.js` for the new
   version. `en` is required; `es`, `ja`, `zh-CN` are optional and fall back
   to English. Keep items user-facing.
2. Bump `version` in `package.json` (and `package-lock.json`, e.g.
   `npm version X.Y.Z --no-git-tag-version`).
3. `npm run lint && npm test` — the whatsnew test fails if
   `WHATS_NEW[0].version` and `package.json` disagree.
4. Commit on `main`: `Release X.Y.Z: add What's New notes and bump version`.

## 2. Tag and push

```sh
git tag vX.Y.Z
git push origin main vX.Y.Z
```

The tag push starts `Build`: `build` (windows-latest `--win`, ubuntu-latest
`--linux`) and `build-mac` (macos-15, `release-signing` environment, Developer
ID secrets, notarization). Each job first checks that the tag equals
`v` + the `package.json` version (a mismatch fails the job before anything is
built), runs `npm test`, packages with
`electron-builder --publish never`, and then attaches its installers,
`latest*.yml`, and `*.blockmap` to the GitHub Release for the tag with
`draft: 'true'`. The first job to finish creates the draft; later jobs add
to it.

## 3. Wait, then publish

1. Watch the run until **all three** jobs are green
   (`gh run watch` or the Actions tab).
2. Check the draft has everything: `.dmg` + mac `.zip` + `latest-mac.yml`,
   `.exe` + win `.zip` + `latest.yml`, `.AppImage` + `.deb` +
   `latest-linux.yml`, plus blockmaps.
   `gh release view vX.Y.Z --json assets --jq '.assets[].name'`
   The Windows installer must be listed as `OpenChat-Setup-X.Y.Z.exe`, the
   exact name `latest.yml` points at (`nsis.artifactName` in `package.json`
   keeps spaces out of it: GitHub renames an uploaded `OpenChat Setup X.Y.Z.exe`
   to `OpenChat.Setup.X.Y.Z.exe`, and the in-app updater then 404s on Windows).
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

## Notes

- Electron fuses (`build.electronFuses` in `package.json`) and ASAR integrity
  are applied by electron-builder at packaging time; they do not affect
  `npm start`.
- Bump Electron majors deliberately (Dependabot only proposes minors/patches
  for it) and smoke-test the packaged app on at least one platform.
- Third-party actions in the workflows are pinned to commit SHAs. When
  bumping one, verify the SHA against the upstream tag.
