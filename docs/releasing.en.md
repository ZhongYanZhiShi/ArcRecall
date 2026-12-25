[Contributing](../CONTRIBUTING.en.md) · [简体中文](./releasing.md)

# Releasing ArcRecall

On Windows x64, follow the [local development instructions](../CONTRIBUTING.en.md#local-development), then open PowerShell at the repository root.

> Use `pnpm package` for local signed installers. Even in draft mode, `pnpm release` pushes commits and a tag once all tests and both installer checks pass.

## Prepare signing keys

The scripts look for `~/.tauri/arc-recall.key` and its `.pub` file and prompt for existing keys if missing. Alternatively, set `TAURI_SIGNING_PRIVATE_KEY` to the private key path and `TAURI_UPDATER_PUBLIC_KEY` to the full public key file contents. Enter the password when prompted. Keep private keys and passwords out of the repository.

Standard Windows x64 builds verify release updates using `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`. Sign releases with the matching private key. Plan a migration before rotating keys so installed clients can verify the new packages.

## Build signed installers locally

`pnpm package` requires a clean Git working tree and an existing updater signing key pair. It reads the current version from `package.json` and produces local files only.

The script signs and packages both installers in `artifacts/package-vVERSION-*`, alongside their `.sig` files and a `latest.json` pointing to Basic.

## Write release notes

Write all release notes in Simplified Chinese for end users. To preserve the Markdown title and sections below, prepare `.github/release-notes/vX.Y.Z.md` in advance, matching the filename to the Git tag. Commit it before launching the wizard so the working tree is clean. If the file is missing, the wizard turns each nonempty input line into a bullet. Enter `.` on its own line to finish.

### Structure

Follow this order. See the [body of the v0.4.0 notes](../.github/release-notes/v0.4.0.md) for an example.

1. Use `# ArcRecall vX.Y.Z` as the title.
2. Include the release date, stable or prerelease status, and supported platforms.
3. Summarize the main benefit to users in one or two sentences.
4. Group changes since the previous version under 新增 (additions), 优化 (improvements) and 修复 (fixes). Omit empty sections. A first release may use 核心功能 (core features).
5. Highlight breaking changes, migrations and required manual steps under 安装与升级 (installation and upgrades) before the standard footer.

### Writing and verification

- Explain each change and its impact. Keep necessary terminology and omit raw commit messages and unrelated implementation details. Skip separate sections for 已知限制 (known limitations), 使用与反馈 (usage and feedback) and 相关链接 (related links).
- Remove placeholders before publishing. Verify dates, installer names, download links and test claims against the target version, built artifacts and actual results.
- Users only need the installer. The app uses `.sig` and `latest.json` for updates without manual downloads.

### Installer selection footer

For new versions, `pnpm release` appends the [shared installation template](../.github/release-notes/installation.md). Keep one recommendation sentence, a three-column Basic and Full comparison, and shared upgrade and deployment instructions. Omit version numbers, file sizes and download URLs.

The wizard skips the footer only when the notes already end with the current template. When copying older notes, remove the old 安装包选择 section to avoid duplication. Resuming a committed release preserves its original notes.

## Release on GitHub

On Windows x64, sign in to the maintainer account with the GitHub CLI. Have WebView2, PowerShell 7 (`pwsh`), 7-Zip and the existing signing keys ready. Switch to `main` and commit source and staged changes. If only untracked material under `assets/` remains, the wizard builds from a separate worktree and leaves those files out of the commit and installers.

Run `pnpm release` and review the version, [release notes](#write-release-notes) and release mode. After confirmation, the wizard performs the following steps.

1. Commit version files and release notes locally.
2. Install locked dependencies and run formatting, lint, type checks, frontend and Rust tests, browser tests and every `test:desktop` suite. The upgrade test uses a temporary key and installation directory. Rust tests default to two threads unless `RUST_TEST_THREADS` is set. Cargo respects `#[ignore]` for specialized tests that require extra engines or a GPU setup.
3. Build Basic and Full, verify both signatures against the embedded public key and generate `latest.json` for Basic. Recheck the source and commit, then push `main` and the release tag atomically. Other tags stay local even when `push.followTags` is enabled.
4. Use the draft ID returned by GitHub to upload both installers and signatures, then the manifest. Verify upload status, size and SHA-256 for each asset. The default leaves a draft. With `--publish`, the wizard publishes after all five assets pass verification and checks the published result. Prereleases are never marked as Latest.

## Troubleshooting

### Missing msvcrt.lib

If the selected Visual Studio toolchain lacks `msvcrt.lib`, select a complete toolchain for this PowerShell session.

```powershell
. ./scripts/prepare-release-environment.ps1
Initialize-ReleaseEnvironment
cargo check -p arc-recall-desktop
```

### CPU selection

`pnpm package` and `pnpm release` prepare a child PowerShell environment. On Intel 13th- and 14th-generation K-series hybrid CPUs, the scripts try to select available efficiency cores and default `CARGO_BUILD_JOBS` to 4 if unset. This mitigated compiler access violations on one machine. It only affects the process and its children. Other CPUs retain their settings. Detection failures produce a warning and fall back to the existing settings.

Set `ARC_RELEASE_CPU` to `default` to skip selection or `efficiency` to require efficiency cores. Prefer `pnpm release` for publishing. Direct calls to `pnpm release:local` skip environment preparation.

### GitHub uploads

`ARC_RELEASE_UPLOAD_ROUTE` defaults to `auto`. An unauthenticated direct probe of `uploads.github.com` runs for up to 12 seconds. On success, only the upload process adds the host to `NO_PROXY`, preserving existing exceptions and other API proxy settings. On failure, the existing network settings apply. Use `direct` to stop if the probe fails or `proxy` to skip probing and keep existing settings. A successful probe does not guarantee upload speed.

Each asset has a 600-second timeout. Set `ARC_RELEASE_UPLOAD_TIMEOUT_SECONDS` to 60–7200 seconds to override it. If a draft or asset is temporarily unavailable, the wizard retries reads after 1, 2, 4, 8 and 15 seconds. If the create response is lost or lacks an ID, it looks up the draft by tag.

After an interrupted upload the wizard checks the remote state, skips matching assets and makes up to three upload attempts per missing file. After HTTP 502 it can remove a zero-byte `starter` placeholder with no digest for that exact file in the same draft before retrying. If verification remains inconclusive, it keeps the draft and local artifacts.

This example requires efficiency cores and a direct connection and sets a 20-minute timeout per asset.

```powershell
$env:ARC_RELEASE_CPU = 'efficiency'
$env:ARC_RELEASE_UPLOAD_ROUTE = 'direct'
$env:ARC_RELEASE_UPLOAD_TIMEOUT_SECONDS = '1200'
pnpm release
```

### Resume an interrupted release

Replace `vX.Y.Z` with the original version. Omit `--publish` to keep a draft.

```powershell
pnpm release --tag vX.Y.Z --publish
```

- **Tests or packaging failed.** The version commit stays local and the wizard has not pushed a new tag. Commit the fix and rerun the same version to repeat all checks and builds without another version bump.
- **Upload interrupted after the push.** Keep `artifacts/release-vX.Y.Z-*` and `artifacts/resume-vX.Y.Z-<commit>.json`. The wizard checks the commit, tag, draft ID, file digests and signatures before reusing the tested files. The same command can publish a previously verified draft.
- **A conflict stopped the release.** Check the commit, draft and conflicting assets. Avoid moving a pushed tag or overwriting unidentified files. The wizard leaves published releases untouched.

After the temporary worktree is removed, browser and desktop test evidence remains in the original project's `test-results/release-ui/` and `test-results/test-desktop*/` directories. Retries reuse the build caches in `target/local-release/` and `src-tauri/target/native-e2e/`.
