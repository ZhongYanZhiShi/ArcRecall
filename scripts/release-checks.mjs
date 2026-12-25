import path from "node:path"

// Commands run in the checked-out source. Keep caches and test evidence in
// the original workspace so removing a temporary worktree preserves them.
export function checkRelease(run, root, scripts, env) {
  const target = path.join(root, "target", "local-release")
  const cargo = { env: { CARGO_TARGET_DIR: target } }
  run("pnpm", ["install", "--frozen-lockfile"])
  for (const check of ["format:check", "lint", "typecheck", "test"])
    run("pnpm", [check])
  run("cargo", ["fmt", "--all", "--", "--check"])
  const workspace = [
    "--workspace",
    "--all-targets",
    "--all-features",
    "--locked",
  ]
  run("cargo", ["clippy", ...workspace, "--", "-D", "warnings"], cargo)
  run("cargo", ["test", ...workspace], {
    env: { ...cargo.env, RUST_TEST_THREADS: env.RUST_TEST_THREADS || "2" },
  })
  if (!scripts) return target

  run("powershell.exe", [
    "-NoProfile",
    "-ExecutionPolicy",
    "Bypass",
    "-File",
    "./scripts/prepare-native-test-runtime.ps1",
  ])
  run("pnpm", ["build"])
  run("pnpm", ["exec", "playwright", "install", "chromium", "--only-shell"])
  run("pnpm", [
    "test:ui",
    "--output",
    path.join(root, "test-results", "release-ui"),
  ])

  checkDesktop(run, root, scripts)
  return target
}

export function checkDesktop(run, root, scripts) {
  const native = path.join(root, "src-tauri", "target", "native-e2e")
  const testEnv = {
    CARGO_TARGET_DIR: native,
    CARGO_PROFILE_DEV_DEBUG: "0",
    CARGO_PROFILE_DEV_DEBUG_ASSERTIONS: "true",
  }
  run(
    "cargo",
    [
      "build",
      "--locked",
      "-p",
      "arc-recall-desktop",
      "--features",
      "tauri/custom-protocol",
    ],
    {
      env: {
        ...testEnv,
        TAURI_CONFIG: JSON.stringify({
          identifier: "io.arcrecall.release-tests",
          plugins: { updater: { pubkey: "" } },
        }),
      },
    }
  )
  for (const name of Object.keys(scripts)) {
    if (!/^test:desktop(?:$|:)/.test(name) || name === "test:desktop:update")
      continue
    run("pnpm", [name], {
      env: {
        ARC_RECALL_TEST_BINARY: path.join(
          native,
          "debug",
          "arc-recall-desktop.exe"
        ),
        ARC_RECALL_TEST_EVIDENCE: path.join(
          root,
          "test-results",
          name.replaceAll(":", "-")
        ),
      },
    })
  }
  // The signed upgrade test builds two temporary versions in this directory.
  run("pnpm", ["test:desktop:update"], {
    env: {
      ...testEnv,
      ARC_RECALL_TEST_EVIDENCE: path.join(
        root,
        "test-results",
        "test-desktop-update"
      ),
    },
  })
}
