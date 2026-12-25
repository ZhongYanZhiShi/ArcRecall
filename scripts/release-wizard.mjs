import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs"
import path from "node:path"
import { createInterface } from "node:readline/promises"
import { fileURLToPath, pathToFileURL } from "node:url"

import {
  assertDraft,
  assertPlatform,
  execute,
  getRelease,
  OWNER,
  parseArguments,
  releaseLocal,
  REPOSITORY,
  versionFromTag,
} from "./release-local.mjs"

const ROOT = fileURLToPath(new URL("../", import.meta.url))
const VERSION_FILES = [
  "package.json",
  "src-tauri/tauri.conf.json",
  "src-tauri/Cargo.toml",
  "Cargo.lock",
]

export function appendInstallationGuide(notes) {
  const guide = readFileSync(
    path.join(ROOT, ".github/release-notes/installation.md"),
    "utf8"
  )
    .replaceAll("\r\n", "\n")
    .trim()
  const body = notes.replaceAll("\r\n", "\n").trimEnd()
  return body.endsWith(guide) ? `${body}\n` : `${body}\n\n${guide}\n`
}

export function suggestedVersion(current) {
  versionFromTag(`v${current}`)
  const [stable, prerelease] = current.split("-")
  const [major, minor, patch] = stable.split(".")
  return prerelease ? stable : `${major}.${minor}.${BigInt(patch) + 1n}`
}

export function compareVersions(left, right) {
  versionFromTag(`v${left}`)
  versionFromTag(`v${right}`)
  const parts = (value) => {
    const [stable, ...prerelease] = value.split("-")
    return [stable.split("."), prerelease.join("-").split(".").filter(Boolean)]
  }
  const [a, ap] = parts(left)
  const [b, bp] = parts(right)
  for (let i = 0; i < 3; i++) {
    if (BigInt(a[i]) !== BigInt(b[i]))
      return BigInt(a[i]) > BigInt(b[i]) ? 1 : -1
  }
  if (!ap.length || !bp.length) return Number(!ap.length) - Number(!bp.length)
  for (let i = 0; i < Math.max(ap.length, bp.length); i++) {
    if (ap[i] === bp[i]) continue
    if (ap[i] === undefined) return -1
    if (bp[i] === undefined) return 1
    const an = /^\d+$/.test(ap[i])
    const bn = /^\d+$/.test(bp[i])
    if (an && bn) return BigInt(ap[i]) > BigInt(bp[i]) ? 1 : -1
    if (an !== bn) return an ? -1 : 1
    return ap[i] > bp[i] ? 1 : -1
  }
  return 0
}

// Replace only the application version; leave dependency versions and formatting intact.
export function versionEdits(root, version) {
  versionFromTag(`v${version}`)
  const current = JSON.parse(
    readFileSync(path.join(root, VERSION_FILES[0]), "utf8")
  ).version
  const patterns = [
    /("version"\s*:\s*")[^"]+("\s*[,}])/,
    /("version"\s*:\s*")[^"]+("\s*[,}])/,
    /(^version\s*=\s*")[^"]+(")/m,
    /(\[\[package\]\]\r?\nname = "arc-recall-desktop"\r?\nversion = ")[^"]+(")/,
  ]
  return VERSION_FILES.map((file, i) => {
    const content = readFileSync(path.join(root, file), "utf8")
    const match = patterns[i].exec(content)
    if (!match || match[0] !== `${match[1]}${current}${match[2]}`) {
      throw new Error(`${file} 的版本与 package.json 不一致，请先修正并提交。`)
    }
    return [
      file,
      content.replace(
        patterns[i],
        (_, before, after) => `${before}${version}${after}`
      ),
    ]
  })
}

export async function releaseWizard(options, dependencies = {}) {
  const root = dependencies.root ?? ROOT
  const env = dependencies.env ?? process.env
  const command = dependencies.execute ?? execute
  const ask = dependencies.ask
  const log = dependencies.log ?? console.log
  const run = (program, args, extra = {}) =>
    command(program, args, { cwd: root, ...extra })
  const read = (program, args) => run(program, args, { capture: true })
  const untrackedSource = () =>
    read("git", [
      "ls-files",
      "--others",
      "--exclude-standard",
      "--",
      ".",
      ":(exclude)assets/**",
    ])
  const clean = () => {
    const status = read("git", [
      "status",
      "--porcelain",
      "--untracked-files=normal",
    ])
    // Let Git handle quoted and non-ASCII paths. Tracked assets still count.
    if (
      status &&
      (read("git", ["status", "--porcelain", "--untracked-files=no"]) ||
        untrackedSource())
    ) {
      throw new Error(
        "工作区有未提交改动。请先检查并提交，再运行 pnpm release。"
      )
    }
    return Boolean(status)
  }
  assertPlatform(
    dependencies.platform ?? process.platform,
    dependencies.arch ?? process.arch
  )
  if (env.GITHUB_ACTIONS === "true")
    throw new Error("一键发布只允许在本机运行。")
  const isolated = clean()
  if (isolated)
    log("未跟踪的 assets 素材将留在原目录。发布时将从提交创建独立工作树。")
  if (read("git", ["branch", "--show-current"]) !== "main") {
    throw new Error("请先切换到 main 分支，一键发布仅从 main 执行。")
  }
  const head = read("git", ["rev-parse", "HEAD"])
  if (
    read("gh", ["api", "user", "--jq", ".login"]).toLowerCase() !==
    OWNER.toLowerCase()
  ) {
    throw new Error(`请先使用 gh auth login / gh auth switch 登录 ${OWNER}。`)
  }
  const checkOrigin = () => {
    const expected =
      /^(git@github\.com:|https:\/\/github\.com\/)ZhongYanZhiShi\/ArcRecall(?:\.git)?$/i
    for (const flags of [[], ["--push", "--all"]]) {
      if (
        !expected.test(read("git", ["remote", "get-url", ...flags, "origin"]))
      )
        throw new Error(
          `origin 的读取和推送地址必须指向 github.com/${REPOSITORY}。`
        )
    }
  }
  checkOrigin()
  read("pnpm", ["--version"])
  read("cargo", ["--version"])
  for (const key of ["TAURI_UPDATER_PUBLIC_KEY", "TAURI_SIGNING_PRIVATE_KEY"]) {
    if (!env[key]?.trim())
      throw new Error(`缺少 ${key}，请使用 pnpm release 启动。`)
  }
  // Validate the public key before creating a commit or a remote tag.
  run("powershell.exe", [
    "-NoProfile",
    "-ExecutionPolicy",
    "Bypass",
    "-File",
    "./scripts/prepare-updater-config.ps1",
  ])
  const current = JSON.parse(
    readFileSync(path.join(root, "package.json"), "utf8")
  ).version
  const suggested = suggestedVersion(current)
  const input =
    options.tag || (await ask(`新版本号 [${suggested}]：`)).trim() || suggested
  const tag = input.startsWith("v") ? input : `v${input}`
  const version = versionFromTag(tag)
  const comparison = compareVersions(version, current)
  if (comparison < 0) throw new Error(`新版本必须高于当前版本 ${current}。`)
  const resume = comparison === 0
  const edits = versionEdits(root, version)
  const localTag = read("git", ["tag", "--list", tag])
  const remoteTag = read("git", [
    "ls-remote",
    "origin",
    `refs/tags/${tag}`,
    `refs/tags/${tag}^{}`,
  ])
  if (!resume && (localTag || remoteTag))
    throw new Error(`${tag} 已存在，请使用新版本号。`)
  if (
    localTag &&
    read("git", ["rev-parse", `refs/tags/${tag}^{commit}`]) !== head
  ) {
    throw new Error(`${tag} 与 HEAD 不一致，拒绝移动已有标签。`)
  }
  if (remoteTag) {
    const refs = remoteTag.split(/\r?\n/).map((line) => line.split(/\s+/))
    const remoteCommit =
      refs.find(([, ref]) => ref.endsWith("^{}"))?.[0] ?? refs[0][0]
    if (remoteCommit !== head)
      throw new Error(`${tag} 的远端标签与 HEAD 不一致。`)
  }
  assertDraft(getRelease(read, tag), tag, {
    allowExisting: resume && Boolean(remoteTag),
  })
  const notesFile = `.github/release-notes/${tag}.md`
  const notesPath = path.join(root, notesFile)
  let notes
  if (existsSync(notesPath)) {
    notes = readFileSync(notesPath, "utf8")
  } else {
    if (resume) throw new Error(`缺少 ${notesFile}，请补充并提交后重试。`)
    log("输入面向用户的更新说明，每行一项；单独输入 . 结束：")
    const lines = []
    for (;;) {
      const line = (await ask("> ")).trim()
      if (line === ".") break
      if (line) lines.push(line.startsWith("- ") ? line : `- ${line}`)
    }
    if (!lines.length) throw new Error("更新说明不能为空。")
    notes = `${lines.join("\n")}\n`
  }
  if (!notes.trim()) throw new Error("更新说明不能为空。")
  if (!resume) notes = appendInstallationGuide(notes)
  // Fetch only main; refuse to publish a branch that is behind or has diverged.
  run("git", ["fetch", "--no-tags", "origin", "main"])
  try {
    read("git", ["merge-base", "--is-ancestor", "FETCH_HEAD", "HEAD"])
  } catch {
    throw new Error(
      "本地 main 未包含远端最新提交，请先同步分支并解决冲突，再运行发布。"
    )
  }
  log(
    `\n${resume ? "继续发布" : "准备发布"} ${tag} → ${REPOSITORY}（${options.publish ? "上传校验后自动发布" : "草稿"}）\n${notes}`
  )
  log(
    resume
      ? "将核对提交和已验证产物。若无可用产物，将重新测试和打包，通过后再推送并续传。"
      : "将先在本地提交版本与说明。全部测试、双版本打包及签名验证通过后，再原子推送 main 和标签并上传。"
  )
  if (!/^(y|yes)$/i.test((await ask("开始执行？[y/N]：")).trim())) {
    log("已取消，未修改版本文件、提交、推送或上传。")
    return
  }
  clean()
  if (
    read("git", ["rev-parse", "HEAD"]) !== head ||
    read("git", ["branch", "--show-current"]) !== "main"
  ) {
    throw new Error("准备期间分支或 HEAD 已变化，请重新运行。")
  }
  let pushed = Boolean(remoteTag)
  try {
    if (!resume) {
      for (const [file, content] of edits)
        writeFileSync(path.join(root, file), content)
      mkdirSync(path.dirname(notesPath), { recursive: true })
      writeFileSync(notesPath, notes)
      const files = [...VERSION_FILES, notesFile]
      run("pnpm", [
        "exec",
        "oxfmt",
        "package.json",
        "src-tauri/tauri.conf.json",
        notesFile,
      ])
      read("cargo", ["metadata", "--locked", "--format-version", "1"])
      const assertScope = () => {
        const changed = [
          read("git", ["diff", "--name-only"]),
          read("git", ["diff", "--cached", "--name-only"]),
          untrackedSource(),
        ]
          .join("\n")
          .split(/\r?\n/)
          .filter(Boolean)
        if (changed.some((file) => !files.includes(file))) {
          throw new Error(
            "出现发布文件以外的改动，请检查工作区；未自动提交这些改动。"
          )
        }
      }
      assertScope()
      run("git", ["add", "--", ...files])
      assertScope()
      run("git", [
        "commit",
        "-m",
        `chore(release): prepare ${tag} metadata and release notes`,
        "--",
        ...files,
      ])
    }
    const isolateBuild = clean()
    const prepared = read("git", ["rev-parse", "HEAD"])
    const ref = `refs/tags/${tag}`
    if (remoteTag && !localTag)
      run("git", ["fetch", "--no-tags", "origin", `${ref}:${ref}`])
    const pushSource = (tested) => {
      clean()
      checkOrigin()
      if (
        tested !== prepared ||
        read("git", ["rev-parse", "HEAD"]) !== prepared ||
        read("git", ["branch", "--show-current"]) !== "main"
      )
        throw new Error("测试期间分支或提交已变化，拒绝推送。")
      const existing = read("git", ["tag", "--list", tag])
      if (
        existing &&
        read("git", ["rev-parse", `${ref}^{commit}`]) !== prepared
      )
        throw new Error("版本标签与已测试提交不一致，拒绝推送。")
      // Push the immutable tested object. A refused push leaves no new local tag.
      const object = existing ? read("git", ["rev-parse", ref]) : prepared
      log(`检查和验签全部通过，正在推送 ${prepared.slice(0, 12)} 和 ${tag}。`)
      run("git", [
        "push",
        "--atomic",
        "--no-follow-tags",
        "origin",
        `${prepared}:refs/heads/main`,
        `${object}:${ref}`,
      ])
      pushed = true
      if (!existing)
        run("git", ["fetch", "--no-tags", "origin", `${ref}:${ref}`])
    }
    const publish = dependencies.release ?? releaseLocal
    publish(
      { tag, publish: Boolean(options.publish) },
      {
        root,
        pushSource,
        isolateBuild,
        remoteTag: Boolean(remoteTag),
        execute: command,
        env,
        log,
        platform: dependencies.platform,
        arch: dependencies.arch,
      }
    )
  } catch (error) {
    log(
      pushed
        ? `${tag} 已推送。请保持该提交及标签不变，保留 artifacts 目录，重试时将核对并跳过已验证的附件。`
        : "已保留本地进度。如需修复源码，请先提交修复，再用原版本号重试。"
    )
    log(
      `继续命令：pnpm release --tag ${tag}${options.publish ? " --publish" : ""}`
    )
    throw error
  }
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href
) {
  let terminal
  try {
    const args = process.argv.slice(2).filter((arg) => arg !== "--")
    if (args.includes("--help")) {
      console.log(
        "用法：pnpm release [--tag vX.Y.Z] [--publish]\n确认后先在本地提交版本文件和说明，运行全套测试、构建并验证两版签名，成功后才推送 main 和标签并上传草稿。\n自动更新使用基础版；两版均覆盖安装并保留已有资源。\n--publish：五个附件上传并校验通过后，自动正式发布；预发布版本不会标记为 Latest。\n仅本地打包请使用 pnpm package。\n要求：Windows x64、main 分支、维护者 GitHub 登录和已有签名密钥。\n默认读取 ~/.tauri/arc-recall.key 及 .pub；密码隐藏输入；可沿用 TAURI_* 环境变量。\n失败后使用同一个 --tag 重试；不会移动标签，已验证的附件可续传。"
      )
    } else {
      const options = parseArguments(args, { requireTag: false })
      if (options.packageOnly)
        throw new Error("仅本地打包请使用 pnpm package。")
      if (options.dryRun)
        throw new Error(
          "预检查请使用 pnpm release:local --tag vX.Y.Z --dry-run。"
        )
      if (!process.stdin.isTTY)
        throw new Error("请在交互式终端运行 pnpm release。")
      terminal = createInterface({
        input: process.stdin,
        output: process.stdout,
      })
      await releaseWizard(options, {
        ask: (question) => terminal.question(question),
      })
    }
  } catch (error) {
    console.error(error.message)
    process.exitCode = 1
  } finally {
    terminal?.close()
  }
}
