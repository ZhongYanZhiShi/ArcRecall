import { spawnSync } from "node:child_process"
import { uploadOptions } from "./release-network.mjs"
import { checkRelease } from "./release-checks.mjs"
import {
  describeAssets,
  verifyInstallers,
  withReleaseTree,
} from "./release-artifacts.mjs"
import { uploadRelease } from "./release-github.mjs"
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs"
import path from "node:path"
import { fileURLToPath, pathToFileURL } from "node:url"

export const REPOSITORY = "ZhongYanZhiShi/ArcRecall"
export const OWNER = "ZhongYanZhiShi"
const TARGET = "x86_64-pc-windows-msvc"
const PLATFORM = "windows-x86_64"
const EDITIONS = ["basic", "full"]
const ROOT = fileURLToPath(new URL("../", import.meta.url))

function installerNames(version) {
  return EDITIONS.map(
    (edition) => `ArcRecall_${version}_x64-${edition}-setup.exe`
  )
}

export function parseArguments(args, { requireTag = true } = {}) {
  const options = { tag: "", dryRun: false, help: false }
  for (let i = 0; i < args.length; i++) {
    if (args[i] === "--") continue
    if (args[i] === "--help") options.help = true
    else if (args[i] === "--dry-run") options.dryRun = true
    else if (args[i] === "--publish" && !options.publish) options.publish = true
    else if (args[i] === "--package-only" && !options.packageOnly)
      options.packageOnly = true
    else if (args[i] === "--tag" && !options.tag && args[i + 1]) {
      options.tag = args[++i]
    } else throw new Error(`未知或不完整的参数：${args[i]}`)
  }
  if (options.publish && options.packageOnly)
    throw new Error("--package-only 不能与 --publish 同时使用。")
  if (!options.help && (requireTag || options.tag)) versionFromTag(options.tag)
  return options
}

export function versionFromTag(tag) {
  const match =
    /^v((?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?)$/.exec(
      tag
    )
  if (!match || match[2]?.split(".").some((part) => /^0\d+$/.test(part))) {
    throw new Error("请用 --tag 指定版本，例如 v0.2.0 或 v0.2.0-beta.1。")
  }
  return match[1]
}

export function assertPlatform(platform, arch) {
  if (platform === "darwin" && arch === "arm64") {
    throw new Error(
      "已识别 M 系列 Mac（aarch64-apple-darwin）。macOS 引擎资源、历史密码保护和自动更新尚未适配，暂不允许正式发布。"
    )
  }
  if (platform !== "win32" || arch !== "x64") {
    throw new Error(
      "当前本地发布仅支持 Windows x64；macOS ARM64 待完成原生适配。"
    )
  }
}

export function execute(command, args, options = {}) {
  let executable = command
  let arguments_ = args
  if (command === "pnpm") {
    const entry = process.env.npm_execpath
    if (!entry || !existsSync(entry)) {
      throw new Error("请通过 pnpm release:local 启动，以使用同一版本的 pnpm。")
    }
    executable = entry.endsWith(".exe") ? entry : process.execPath
    arguments_ = entry.endsWith(".exe") ? args : [entry, ...args]
  }
  const upload =
    command === "gh" &&
    args[0] === "api" &&
    args[1].startsWith("https://uploads.github.com/")
      ? uploadOptions({ ...process.env, ...options.env })
      : {}
  const childEnv = {
    ...process.env,
    GH_HOST: "github.com",
    GH_PROMPT_DISABLED: "1",
    ...options.env,
    ...upload.env,
  }
  if (
    !(command === "pnpm" && args[1] === "tauri" && args[2] === "build") &&
    !args.includes("./scripts/prepare-updater-config.ps1")
  ) {
    for (const key of Object.keys(childEnv))
      if (/^TAURI_SIGNING_PRIVATE_KEY(_PASSWORD)?$/i.test(key))
        delete childEnv[key]
  }
  const result = spawnSync(executable, arguments_, {
    timeout:
      upload.timeout ??
      options.timeout ??
      (command === "gh" ? 60000 : undefined),
    cwd: options.cwd ?? ROOT,
    env: childEnv,
    input: options.input,
    encoding: "utf8",
    stdio: options.capture ? "pipe" : "inherit",
    windowsHide: true,
    maxBuffer: 16 * 1024 * 1024,
  })
  if (result.error || result.status !== 0) {
    // Do not echo the environment or subprocess output: it may contain credentials.
    const code = result.error?.code ?? result.status
    const error = new Error(
      upload.timeout
        ? `附件上传失败（${code}）。可用 ARC_RELEASE_UPLOAD_ROUTE=direct 或 proxy 切换网络路径，ARC_RELEASE_UPLOAD_TIMEOUT_SECONDS 调整超时。`
        : `${command} ${args[0] ?? ""} 执行失败（${code}），发布已停止。`
    )
    if (command === "gh" && /\(HTTP 502\)/.test(result.stderr ?? ""))
      error.httpStatus = 502
    throw error
  }
  return options.raw ? result.stdout : (result.stdout?.trim() ?? "")
}

function isRecord(value) {
  return value !== null && typeof value === "object" && !Array.isArray(value)
}

function isDownloadUrl(value) {
  if (
    typeof value !== "string" ||
    !/^https:\/\//i.test(value) ||
    /\s/.test(value)
  ) {
    return false
  }
  try {
    const url = new URL(value)
    return (
      url.protocol === "https:" &&
      Boolean(url.hostname) &&
      !url.username &&
      !url.password
    )
  } catch {
    return false
  }
}

export function mergeUpdaterManifest(
  previous,
  { version, notes, signature, assetName }
) {
  // An absent asset is undefined; a downloaded JSON null is a damaged manifest.
  if (
    previous !== undefined &&
    (!isRecord(previous) ||
      previous.version !== version ||
      !isRecord(previous.platforms))
  ) {
    throw new Error("草稿中的 latest.json 版本或格式不匹配，拒绝覆盖。")
  }
  for (const entry of Object.values(previous?.platforms ?? {})) {
    if (
      !isRecord(entry) ||
      typeof entry.signature !== "string" ||
      !entry.signature.trim()
    ) {
      throw new Error("草稿中的 latest.json 含不完整的平台信息，拒绝覆盖。")
    }
    if (!isDownloadUrl(entry.url)) {
      throw new Error(
        "草稿中的 latest.json 下载地址必须是有效且不含账号密码的 HTTPS URL，拒绝覆盖。"
      )
    }
  }
  if (typeof signature !== "string" || !signature.trim()) {
    throw new Error("安装包签名为空或格式错误，发布已停止。")
  }
  return {
    ...previous,
    version,
    notes,
    pub_date: previous?.pub_date ?? new Date().toISOString(),
    platforms: {
      ...previous?.platforms,
      [PLATFORM]: {
        signature: signature.trim(),
        url: `https://github.com/${REPOSITORY}/releases/download/v${version}/${assetName}`,
      },
    },
  }
}

export function getRelease(read, tag) {
  const pages = JSON.parse(
    read("gh", ["api", `repos/${REPOSITORY}/releases`, "--paginate", "--slurp"])
  )
  const matches = pages.flat().filter((release) => release.tag_name === tag)
  if (matches.length > 1)
    throw new Error(`${tag} 存在多个 Release，无法确定应操作的草稿。`)
  return matches[0] ?? null
}

export function assertDraft(release, tag, { allowExisting = false } = {}) {
  const version = versionFromTag(tag)
  // Also reject assets from the old single-edition release workflow.
  const names = [
    ...installerNames(version),
    `ArcRecall_${version}_x64-setup.exe`,
  ]
  if (release && !release.draft)
    throw new Error("该版本已正式发布，拒绝修改；请使用新版本号。")
  if (release && release.prerelease !== version.includes("-")) {
    throw new Error(
      `草稿的 Pre-release 标记与 ${tag} 不一致，请在 GitHub ${version.includes("-") ? "勾选" : "取消"} Pre-release 后重试。`
    )
  }
  if (
    !allowExisting &&
    release?.assets.some((asset) =>
      names.some((name) => [name, `${name}.sig`].includes(asset.name))
    )
  ) {
    throw new Error(
      "草稿中已有同名 Windows 安装包或签名，未找到匹配的本地发布进度。为防止覆盖，已停止。"
    )
  }
}

export function releaseLocal(options, dependencies = {}) {
  const root = dependencies.root ?? ROOT
  const env = dependencies.env ?? process.env
  const command = dependencies.execute ?? execute
  const log = dependencies.log ?? console.log
  const run = (program, args, extra = {}) =>
    command(program, args, { cwd: root, ...extra })
  const read = (program, args) => run(program, args, { capture: true })
  const json = (relative) =>
    JSON.parse(readFileSync(path.join(root, relative), "utf8"))
  const version = versionFromTag(options.tag)
  const prerelease = version.includes("-")
  if (options.publish && options.packageOnly)
    throw new Error("本地打包模式不能正式发布。")
  assertPlatform(
    dependencies.platform ?? process.platform,
    dependencies.arch ?? process.arch
  )
  if (env.GITHUB_ACTIONS === "true") {
    throw new Error("此命令只允许本机手动执行，不用于 GitHub Actions。")
  }
  if (dependencies.isolateBuild) {
    return withReleaseTree(root, run, log, (tree) =>
      releaseLocal(options, {
        ...dependencies,
        isolateBuild: false,
        root: tree,
        workspace: root,
      })
    )
  }

  log(`检查本地发布：${options.tag} / ${PLATFORM}`)
  read("pnpm", ["--version"])
  read("cargo", ["--version"])
  read("powershell.exe", [
    "-NoProfile",
    "-Command",
    "$PSVersionTable.PSVersion.ToString()",
  ])
  if (!options.packageOnly) {
    const login = read("gh", ["api", "user", "--jq", ".login"])
    if (login.toLowerCase() !== OWNER.toLowerCase()) {
      throw new Error(
        `当前 GitHub 登录账号不是发布者 ${OWNER}。请先使用 gh auth login / gh auth switch 切换。`
      )
    }
    const origin = read("git", ["remote", "get-url", "origin"])
    if (
      !/^((git@github\.com:)|(https:\/\/github\.com\/))ZhongYanZhiShi\/ArcRecall(?:\.git)?$/i.test(
        origin
      )
    ) {
      throw new Error(`origin 必须指向 github.com/${REPOSITORY}。`)
    }
  }
  const assertSource = (requireTag = !dependencies.pushSource) => {
    if (read("git", ["status", "--porcelain", "--untracked-files=normal"])) {
      throw new Error(
        "工作区有未提交改动。请提交发布代码和说明，并在干净工作区检出待发布标签后重试。"
      )
    }
    const commit = read("git", ["rev-parse", "HEAD"])
    if (options.packageOnly || !requireTag) return commit
    if (
      commit !== read("git", ["rev-parse", `refs/tags/${options.tag}^{commit}`])
    ) {
      throw new Error("HEAD 与版本标签不一致，请先检出该标签。")
    }
    const remote = read("git", [
      "ls-remote",
      "origin",
      `refs/tags/${options.tag}`,
      `refs/tags/${options.tag}^{}`,
    ])
      .split(/\r?\n/)
      .filter(Boolean)
      .map((line) => line.split(/\s+/))
    const remoteCommit =
      remote.find(([, ref]) => ref.endsWith("^{}"))?.[0] ?? remote[0]?.[0]
    if (commit !== remoteCommit) {
      throw new Error("远端标签不存在或与本地提交不一致。请先核对并推送标签。")
    }
    return commit
  }
  const commit = assertSource(
    !dependencies.pushSource || dependencies.remoteTag
  )
  const packageVersion = json("package.json").version
  const tauriVersion = json("src-tauri/tauri.conf.json").version
  const cargoVersion = /^version\s*=\s*"([^"]+)"/m.exec(
    readFileSync(path.join(root, "src-tauri/Cargo.toml"), "utf8")
  )?.[1]
  if (
    [packageVersion, tauriVersion, cargoVersion].some(
      (value) => value !== version
    )
  ) {
    throw new Error(
      "package.json、tauri.conf.json、src-tauri/Cargo.toml 的版本必须与标签一致。"
    )
  }
  const notesPath = path.join(root, `.github/release-notes/${options.tag}.md`)
  const notes = readFileSync(notesPath, "utf8")
  if (!notes.trim()) throw new Error("版本说明不能为空。")
  for (const name of [
    "TAURI_UPDATER_PUBLIC_KEY",
    "TAURI_SIGNING_PRIVATE_KEY",
  ]) {
    if (!env[name]?.trim())
      throw new Error(
        `缺少本机环境变量 ${name}，变量说明见 pnpm release:local --help。`
      )
  }

  const names = installerNames(version)
  const assetNames = names.flatMap((name) => [name, `${name}.sig`])
  const publicKey = env.TAURI_UPDATER_PUBLIC_KEY.trim()
  if (
    !options.packageOnly &&
    publicKey !==
      json("src-tauri/tauri.conf.json").plugins?.updater?.pubkey?.trim()
  )
    throw new Error("发布公钥与应用内置公钥不一致，已停止。")
  const workspace = dependencies.workspace ?? root
  const outputRoot = path.join(workspace, "artifacts")
  const stateFile = path.join(
    outputRoot,
    `resume-${options.tag}-${commit}.json`
  )
  const resume =
    !options.packageOnly &&
    (!dependencies.pushSource || dependencies.remoteTag) &&
    existsSync(stateFile)
      ? JSON.parse(readFileSync(stateFile, "utf8"))
      : null
  const initialRelease = options.packageOnly
    ? null
    : getRelease(read, options.tag)
  if (!options.packageOnly)
    assertDraft(initialRelease, options.tag, { allowExisting: !!resume })
  if (resume?.id && initialRelease && resume.id !== initialRelease.id)
    throw new Error("草稿 ID 与上次发布进度不一致。")
  log(
    `源码：${commit}；目标：${options.packageOnly ? "仅生成本地发布文件" : options.publish ? "上传完整附件后自动发布" : "上传草稿"}。`
  )
  if (options.dryRun) {
    log("预检查通过。未构建、未创建草稿、未上传文件。")
    return
  }

  const verify = dependencies.verifyInstallers ?? verifyInstallers
  const filesFor = (dir) => describeAssets(dir, [...assetNames, "latest.json"])
  function upload(output, draft, previousManifest, files) {
    const assertPublishedSource = () => {
      if (assertSource(true) !== commit)
        throw new Error("草稿或源码已变化，停止发布。")
    }
    const remember = (id) => {
      const temporary = stateFile + ".tmp"
      writeFileSync(
        temporary,
        JSON.stringify(
          {
            id,
            directory: path.basename(output),
            files,
            previousManifest,
          },
          null,
          2
        )
      )
      renameSync(temporary, stateFile)
    }
    remember(resume?.id ?? draft?.id)
    if (!resume) dependencies.pushSource?.(commit)
    assertPublishedSource()
    uploadRelease({
      run,
      repo: REPOSITORY,
      tag: options.tag,
      commit,
      notes,
      output,
      files,
      draft,
      resumeId: resume?.id,
      previousManifest,
      publish: options.publish,
      assertSource: assertPublishedSource,
      remember,
      find: () => getRelease(read, options.tag),
      log,
      sleep: dependencies.sleep,
    })
    if (options.publish) {
      log(
        `已${prerelease ? "发布预发布版本" : "正式发布"}：https://github.com/${REPOSITORY}/releases/tag/${options.tag}`
      )
      rmSync(stateFile, { force: true })
    } else log(`已上传并验证草稿，尚未正式发布。本地产物：${output}`)
    return output
  }
  if (resume) {
    if (
      typeof resume.directory !== "string" ||
      path.basename(resume.directory) !== resume.directory ||
      !resume.directory.startsWith(`release-${options.tag}-`)
    )
      throw new Error("发布进度目录无效。")
    const dir = path.join(outputRoot, resume.directory)
    const files = filesFor(dir)
    if (JSON.stringify(files) !== JSON.stringify(resume.files))
      throw new Error("本地发布文件已改变，拒绝续传。")
    verify(dir, names, version, publicKey)
    const manifest = JSON.parse(
      readFileSync(path.join(dir, "latest.json"), "utf8")
    )
    const expected = mergeUpdaterManifest(manifest, {
      version,
      notes,
      assetName: names[0],
      signature: readFileSync(path.join(dir, names[0] + ".sig"), "utf8"),
    })
    if (JSON.stringify(manifest) !== JSON.stringify(expected))
      throw new Error("待续传的更新清单与安装包或版本说明不匹配。")
    log(`已核对远端标签、提交和签名，复用上次通过测试的产物：${dir}`)
    return upload(dir, initialRelease, resume.previousManifest, files)
  }
  const targetDirectory = checkRelease(
    run,
    workspace,
    options.packageOnly ? null : (json("package.json").scripts ?? {}),
    env
  )
  run("pnpm", ["engine-bundle:prepare"])
  run("powershell.exe", [
    "-NoProfile",
    "-ExecutionPolicy",
    "Bypass",
    "-File",
    "./scripts/prepare-updater-config.ps1",
  ])

  mkdirSync(outputRoot, { recursive: true })
  const output = mkdtempSync(
    path.join(
      outputRoot,
      `${options.packageOnly ? "package" : "release"}-${options.tag}-`
    )
  )

  // Both builds emit the same filename. Copy each edition before the next build,
  // and remove its previous installer/signature so stale output cannot be reused.
  const installer = path.join(
    targetDirectory,
    TARGET,
    "release",
    "bundle",
    "nsis",
    `ArcRecall_${version}_x64-setup.exe`
  )
  for (const [index, edition] of EDITIONS.entries()) {
    for (const file of [installer, `${installer}.sig`])
      rmSync(file, { force: true })
    run(
      "pnpm",
      [
        "exec",
        "tauri",
        "build",
        "--target",
        TARGET,
        "--bundles",
        "nsis",
        "--config",
        `src-tauri/tauri.windows.${edition}.conf.json`,
        "--config",
        "src-tauri/tauri.updater.release.conf.json",
      ],
      { env: { CARGO_TARGET_DIR: targetDirectory } }
    )
    if (!readFileSync(`${installer}.sig`, "utf8").trim())
      throw new Error(`${edition} 安装包签名为空，发布已停止。`)
    copyFileSync(installer, path.join(output, names[index]))
    copyFileSync(`${installer}.sig`, path.join(output, `${names[index]}.sig`))
  }
  if (assertSource() !== commit)
    throw new Error("构建期间源码发生变化，拒绝上传。")
  verify(output, names, version, publicKey)

  // Application updates reuse deployed tools and retained offline resources.
  const signature = readFileSync(path.join(output, `${names[0]}.sig`), "utf8")
  const manifestPath = path.join(output, "latest.json")
  const writeManifest = (previous) =>
    writeFileSync(
      manifestPath,
      JSON.stringify(
        mergeUpdaterManifest(previous, {
          version,
          notes,
          signature,
          assetName: names[0],
        }),
        null,
        2
      ) + "\n"
    )
  writeManifest(undefined)
  log(`已生成基础版、完整版安装包及各自签名，自动更新使用基础版：${output}`)
  if (options.packageOnly) return output

  // Preserve complete local artifacts even if the subsequent upload fails.
  const currentRelease = getRelease(read, options.tag)
  assertDraft(currentRelease, options.tag)
  if (JSON.stringify(currentRelease) !== JSON.stringify(initialRelease)) {
    throw new Error(
      "构建期间 Release 已变化，请检查草稿后重试；不要同时发布同一版本。"
    )
  }
  const existing = currentRelease?.assets.find(
    (asset) => asset.name === "latest.json"
  )
  let previousManifest
  if (existing) {
    if (
      !Number.isSafeInteger(existing.id) ||
      existing.id <= 0 ||
      existing.state !== "uploaded"
    )
      throw new Error("草稿中的 latest.json 尚未上传完毕。")
    const previousManifestPath = path.join(output, "previous-latest.json")
    const contents = run(
      "gh",
      [
        "api",
        `repos/${REPOSITORY}/releases/assets/${existing.id}`,
        "-H",
        "Accept: application/octet-stream",
      ],
      { capture: true, raw: true, timeout: 30000 }
    )
    writeFileSync(previousManifestPath, contents)
    const [downloaded] = describeAssets(output, ["previous-latest.json"])
    if (
      downloaded.digest !== existing.digest ||
      downloaded.size !== existing.size
    )
      throw new Error("草稿中的 latest.json 校验失败，拒绝覆盖。")
    previousManifest = { id: existing.id, digest: existing.digest }
    writeManifest(JSON.parse(contents))
    rmSync(previousManifestPath)
  }
  const files = filesFor(output)
  if (assertSource() !== commit) throw new Error("推送前源码发生变化。")
  return upload(output, currentRelease, previousManifest, files)
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href
) {
  try {
    const options = parseArguments(process.argv.slice(2))
    if (options.help) {
      console.log(
        "用法：pnpm release:local --tag vX.Y.Z [--dry-run] [--publish | --package-only]\n默认上传草稿；--publish 在附件校验通过后自动发布；--package-only 仅生成本地产物。\n每次同时生成基础版、完整版 EXE、各自签名和 latest.json；自动更新使用基础版并覆盖安装，保留已有资源。\n本地打包推荐使用 pnpm package，自动读取当前版本并隐藏输入密码。\n当前支持 Windows x64；M1/macOS ARM64 暂待原生适配。\n签名环境变量：\n  TAURI_UPDATER_PUBLIC_KEY：.pub 文件完整内容\n  TAURI_SIGNING_PRIVATE_KEY：私钥文件绝对路径或完整内容\n  TAURI_SIGNING_PRIVATE_KEY_PASSWORD：私钥密码，无密码时留空"
      )
    } else releaseLocal(options)
  } catch (error) {
    console.error(error.message)
    process.exitCode = 1
  }
}
