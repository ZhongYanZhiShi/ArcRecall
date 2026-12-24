# Contributing to ArcRecall

English | [中文](./CONTRIBUTING.md)

Thanks for helping improve ArcRecall. Issues and pull requests may be written in English or Chinese.

[Before you start](#before-you-start) · [Reporting a bug](#reporting-a-bug) · [Suggesting a feature](#suggesting-a-feature) · [Local development](#local-development) · [Validation](#validation) · [Pull requests](#pull-requests) · [Windows builds](#windows-builds) · [License](#license)

## Before you start

- Search existing issues and pull requests before opening a new one.
- Use an issue to discuss larger features or changes that affect the project structure.
- Do not include passwords, private file names, archive contents, or other sensitive data in examples and logs.

## Reporting a bug

Use the bug report template and include:

- Clear reproduction steps
- The expected and actual behavior
- The affected application and environment
- A minimal sample or sanitized logs when they are safe to share

## Suggesting a feature

Describe the use case before the proposed implementation. Explain what is difficult today, what result you want, and any alternatives you considered.

## Local development

Requires stable Rust, Node.js 22.12+ (22.x) or 24+, pnpm 10+, mise, and the [Tauri platform prerequisites](https://v2.tauri.app/start/prerequisites/). See [mise.toml](./mise.toml) for pinned tool versions.

```powershell
git clone https://github.com/ZhongYanZhiShi/ArcRecall.git
cd ArcRecall
mise install
pnpm install
pnpm dev
```

`pnpm dev` starts the desktop app. Use `pnpm dev:web` for browser preview, which is for UI development; file processing requires the desktop app.

### Project structure

- `src/`: Next.js UI.
- `src-tauri/`: Tauri desktop adapters.
- `crates/arc-recall-core/`: Rust core logic.

## Validation

Run the checks relevant to the part of the project you changed. Record the commands and results in the pull request.

```powershell
pnpm lint
pnpm typecheck
pnpm test
cargo test --workspace --all-targets --all-features
```

### UI tests

Run `pnpm exec playwright install chromium` before the first `pnpm test:ui` run. Browser tests check rendering and interactions with mocked IPC. Verify native integration separately.

### Desktop tests

Native tests require Windows, WebView2, and 7-Zip. From the repository root, build the isolated debug app used by [Windows CI](./.github/workflows/ci.yml), then run the relevant tests.

```powershell
$env:CARGO_TARGET_DIR = Join-Path (Get-Location) "target/native-e2e"
pnpm exec tauri build --debug --no-bundle
pnpm test:desktop
```

Use a separate PowerShell session so `CARGO_TARGET_DIR` does not affect later builds. Tests look for `target/native-e2e/debug/arc-recall-desktop.exe` and `C:/Program Files/7-Zip/7z.exe` by default. Override these paths with `ARC_RECALL_TEST_BINARY` and `ARC_RECALL_TEST_7ZIP`, respectively.

| Coverage                                                                           | Command                                            |
| ---------------------------------------------------------------------------------- | -------------------------------------------------- |
| Compression presets, retries, password confirmation, output conflicts, and restore | `pnpm test:desktop:compression`                    |
| Batch compression, ordering, retries, and verification                             | `pnpm test:desktop:batch-compression`              |
| Onboarding, context menus, volumes, disk space, result trees, and queue recovery   | `pnpm test:desktop:archive-extensions`             |
| Resuming after restart                                                             | `pnpm test:desktop:checkpoints`                    |
| Additional formats                                                                 | `pnpm test:desktop:additional-formats`             |
| Background preferences                                                             | `pnpm test:desktop:background-settings`            |
| Duplicate archives                                                                 | `pnpm test:desktop:duplicates`                     |
| Full preview index                                                                 | `pnpm test:desktop:preview-index`                  |
| System tray and historical result trees                                            | `node scripts/desktop-smoke.mjs --background-only` |

### Test design

Tests should protect observable behavior and concrete regression risks:

- Keep coverage for persistence, credential protection, concurrency and cancellation, failure recovery, and release integrity.
- When a more complete test exercises the same execution path, merge unique assertions and remove the duplicate case.
- Simple assignments, fixed display copy, and path joins do not each need a test; compatibility, input boundaries, and security constraints still need coverage.
- Use reproducible fixtures and temporary directories. Diagnostics that depend on private local archives or history databases do not belong in the regression suite.
- Name tests after scenarios or expected behavior. Use generic fixture names and preserve relevant details such as Chinese characters, spaces, brackets, or disguised extensions.

## Pull requests

- Keep each pull request focused on one concern.
- Link the related issue when one exists.
- Explain both the reason for the change and the resulting behavior.
- Add screenshots for visible desktop interface changes.
- Update documentation when setup, commands, or behavior changes.
- Avoid unrelated formatting changes, generated output, and dependency updates.

### Pre-commit checks

Running `pnpm install` enables the pre-commit hook. Before each commit, it checks Oxfmt and `cargo fmt`; if the check fails, run:

```powershell
pnpm format
cargo fmt --all
```

The repository does not currently enforce a commit message format.

## Windows builds

- `pnpm desktop:build` builds Full with offline resources.
- `pnpm desktop:build:basic` builds Basic.

For local signing, packaging, releases and troubleshooting, see the [maintainer release guide](./docs/releasing.en.md).

## License

By contributing, you agree that your contributions will be licensed under the [Apache License 2.0](./LICENSE).
