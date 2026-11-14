// Real Windows Tauri + WebView2 + Rust IPC + 7-Zip. No mocked native commands.
// CDP setup follows https://playwright.dev/docs/webview2 .
import assert from "node:assert/strict"
import { spawn, spawnSync } from "node:child_process"
import { once } from "node:events"
import {
  mkdtemp,
  mkdir,
  copyFile,
  writeFile,
  readFile,
  readdir,
  access,
  unlink,
  realpath,
} from "node:fs/promises"
import { tmpdir } from "node:os"
import { join, resolve } from "node:path"
import { createServer } from "node:net"
import { createServer as createHttpServer } from "node:http"
import { chromium, expect } from "@playwright/test"

if (process.platform !== "win32")
  throw new Error("This suite requires Windows and WebView2.")
const binary = resolve(
  process.env.ARC_RECALL_TEST_BINARY ??
    "target/native-e2e/debug/arc-recall-desktop.exe"
)
const sevenZip =
  process.env.ARC_RECALL_TEST_7ZIP ?? "C:/Program Files/7-Zip/7z.exe"
await access(binary)
await access(sevenZip)
const root = await realpath(
  await mkdtemp(join(tmpdir(), "arc-recall-desktop-e2e-"))
)
const evidence = resolve(
  process.env.ARC_RECALL_TEST_EVIDENCE ?? "test-results/native"
)
await mkdir(evidence, { recursive: true })
const data = process.argv.includes("--long-content")
  ? join(
      root,
      "[测试分组] 中文与空格数据目录",
      "长期归档管理与多条记录布局验证",
      "应用数据"
    )
  : join(root, "data")
const tools = join(data, "tools", "7zip", "26.02")
await mkdir(tools, { recursive: true })
await copyFile(sevenZip, join(tools, "7z.exe"))
await copyFile(join(sevenZip, "..", "7z.dll"), join(tools, "7z.dll"))
await writeFile(
  join(data, "settings.json"),
  JSON.stringify({
    autoUpdate: false,
    recovery: { computeMode: "cpuOnly", scanMaxFilesPerDirectory: 0 },
  })
)
if (process.argv.includes("--archive-extensions-only"))
  await writeFile(
    join(data, "desktop-integration.json"),
    JSON.stringify({ setupCompleted: false })
  )
const payload = join(root, "payload.txt")
const archive = join(root, "literal-password.7z")
const pending = join(root, "pending.7z")
const changed = join(root, "changed.7z")
const password = "$HEX[616263]"
await writeFile(payload, "ArcRecall isolated native test\n")
const created = spawnSync(
  sevenZip,
  ["a", "-t7z", "-mhe=on", `-p${password}`, archive, payload],
  { windowsHide: true, encoding: "utf8" }
)
assert.equal(created.status, 0, created.stderr)
await copyFile(archive, pending)
await copyFile(archive, changed)

let child, browser, page
let motionWindowHandle = null
const errors = []
const delay = (ms) => new Promise((done) => setTimeout(done, ms))
const invoke = (command, args = {}) =>
  page.evaluate(
    ({ command, args }) => window.__TAURI_INTERNALS__.invoke(command, args),
    { command, args }
  )
async function launch() {
  motionWindowHandle = null
  let startupOutput = ""
  const server = createServer().listen(0, "127.0.0.1")
  await once(server, "listening")
  const port = server.address().port
  await new Promise((done) => server.close(done))
  child = spawn(binary, [], {
    windowsHide: true,
    env: {
      ...process.env,
      ARC_RECALL_TEST_DATA_ROOT: data,
      WEBVIEW2_USER_DATA_FOLDER: join(root, `webview-${port}`),
      WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}`,
    },
    stdio: ["ignore", "pipe", "pipe"],
  })
  const captureStartup = (chunk) => {
    startupOutput = (startupOutput + chunk.toString()).slice(-16 * 1024)
  }
  child.stdout.on("data", captureStartup)
  child.stderr.on("data", captureStartup)
  child.on("error", (error) => errors.push(error.message))
  let ready = false
  // Cold hosted Windows images can take longer to initialize WebView2.
  for (let i = 0; i < 450; i++) {
    if (child.exitCode !== null)
      throw new Error(`Desktop exited: ${child.exitCode}\n${startupOutput}`)
    try {
      ready = (await fetch(`http://127.0.0.1:${port}/json/version`)).ok
    } catch {
      /* WebView startup */
    }
    if (ready) break
    await delay(200)
  }
  if (!ready) {
    await writeFile(join(evidence, "startup-failure.txt"), startupOutput)
    const diagnostics = spawnSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-Command",
        `Get-Process -Id ${child.pid} | Select-Object ProcessName,Responding,MainWindowTitle,MainWindowHandle | ConvertTo-Json; Get-CimInstance Win32_Process -Filter 'ParentProcessId = ${child.pid}' | Select-Object Name,ProcessId,CommandLine | ConvertTo-Json`,
      ],
      { windowsHide: true, encoding: "utf8", timeout: 10_000 }
    )
    await writeFile(
      join(evidence, "startup-processes.txt"),
      `${diagnostics.stdout ?? ""}\n${diagnostics.stderr ?? ""}`
    )
  }
  assert.ok(
    ready,
    `WebView2 CDP did not start within 90 seconds\n${startupOutput}`
  )
  browser = await chromium.connectOverCDP(`http://127.0.0.1:${port}`)
  const context = browser.contexts()[0]
  page =
    context
      .pages()
      .find((candidate) => /tauri|localhost/.test(candidate.url())) ??
    context.pages()[0] ??
    (await context.waitForEvent("page"))
  assert.ok(
    !/^https?:\/\/(localhost|127\.0\.0\.1):3000(?:\/|$)/.test(page.url()),
    "Desktop acceptance requires an embedded frontend: rebuild with --features tauri/custom-protocol after cargo test, or point ARC_RECALL_TEST_BINARY to an isolated acceptance binary."
  )
  page.on("pageerror", (error) => errors.push(error.message))
  await page.waitForFunction(() => Boolean(window.__TAURI_INTERNALS__?.invoke))
  if (process.argv.includes("--archive-extensions-only")) {
    const welcome = page.getByRole("dialog", {
      name: "欢迎使用 ArcRecall · 推荐设置",
    })
    if (!(await invoke("desktop_integration_status")).setupCompleted) {
      await expect(welcome).toBeVisible()
      await page.screenshot({ path: join(evidence, "archive-onboarding.png") })
      await welcome.getByRole("button", { name: "保存并开始使用" }).click()
      await expect(welcome).not.toBeVisible()
      assert.equal(
        (await invoke("desktop_integration_status")).contextMenu,
        true
      )
    }
  }
  await page.getByRole("button", { name: "打开解压选项" }).waitFor()
  if (process.argv.includes("--secondary-monitor")) {
    const monitors = await invoke("plugin:window|available_monitors")
    const primary = await invoke("plugin:window|primary_monitor")
    const secondary = monitors.find(
      (monitor) =>
        monitor.position.x !== primary?.position.x ||
        monitor.position.y !== primary?.position.y
    )
    assert.ok(secondary, "Secondary monitor required for this test run")
    await invoke("plugin:window|set_position", {
      label: "main",
      value: {
        Physical: {
          x: secondary.position.x + 24,
          y: secondary.position.y + 24,
        },
      },
    })
    console.log("Test monitor: " + JSON.stringify(secondary))
    await writeFile(
      join(evidence, "monitor.json"),
      JSON.stringify(secondary, null, 2)
    )
  }
  await page.getByRole("button", { name: "打开解压选项" }).click()
  await expect(page.getByLabel("记住任务队列")).toBeEnabled({ timeout: 30_000 })
  await page.keyboard.press("Escape")
  const info = await invoke("database_info")
  assert.equal(
    resolve(info.rootPath),
    resolve(data),
    "Refusing to test against a non-isolated data root"
  )
}
async function close(requireGraceful = true) {
  if (!child) return
  const exit = once(child, "exit")
  // Use the same graceful exit handler as the tray menu; closing now hides.
  await invoke("background_exit").catch(() => {})
  await Promise.race([exit, delay(8000)])
  const forced = child.exitCode === null
  if (forced) {
    spawnSync("taskkill", ["/PID", String(child.pid), "/T", "/F"], {
      windowsHide: true,
      stdio: "ignore",
    })
    await exit
  }
  await browser?.close().catch(() => {})
  child = null
  browser = null
  page = null
  if (requireGraceful)
    assert.equal(forced, false, "Desktop did not finish graceful shutdown")
}
async function pastePaths(paths) {
  await page.evaluate((paths) => {
    const clipboardData = new DataTransfer()
    clipboardData.setData("text/plain", paths.join("\n"))
    window.dispatchEvent(
      new ClipboardEvent("paste", {
        clipboardData,
        bubbles: true,
        cancelable: true,
      })
    )
  }, paths)
}

async function verifyAiFileReference() {
  // Recreate locators against the current WebView after each native restart.
  const aiOptions = () =>
    page.getByRole("dialog", { name: "AI 命名选项", exact: true })
  const openAiOptions = async () => {
    await page.getByRole("button", { name: /^AI 命名 · / }).click()
    await expect(aiOptions()).toBeVisible()
  }
  const closeAiOptions = async () => {
    await aiOptions().getByRole("button", { name: "关闭", exact: true }).click()
    await expect(aiOptions()).not.toBeVisible()
  }
  const requests = []
  const server = createHttpServer(async (request, response) => {
    const chunks = []
    for await (const chunk of request) chunks.push(chunk)
    requests.push(JSON.parse(Buffer.concat(chunks).toString("utf8")))
    response.setHeader("Content-Type", "application/json")
    response.end(
      JSON.stringify({
        choices: [{ message: { content: "项目交付资料" } }],
      })
    )
  }).listen(0, "127.0.0.1")
  await once(server, "listening")
  let profileId
  try {
    const settings = await invoke("ai_profile_upsert", {
      request: {
        name: "命名参考测试",
        provider: "custom",
        baseUrl: `http://127.0.0.1:${server.address().port}/v1`,
        model: "fixture",
        makeActive: true,
      },
    })
    profileId = settings.activeProfileId
    const sources = join(root, "naming-sources")
    await mkdir(join(sources, "nested"), { recursive: true })
    await writeFile(join(sources, "README.MD"), "# 中文项目交付说明")
    await writeFile(join(sources, "nested", "info.custom"), "定制扩展名内容")
    await writeFile(join(sources, "ignored.txt"), "不应发送的内容")
    await writeFile(join(sources, "binary.custom"), Buffer.from([0, 1, 2]))
    const args = { baseName: "原始名称", profileId, prompt: "使用简体中文命名" }
    const reference = { sources: [sources], extensions: "*.md, custom" }
    const previewFiles = await invoke("ai_preview_archive_reference", {
      request: reference,
    })
    assert.deepEqual(previewFiles.map((file) => file.fileName).sort(), [
      "README.MD",
      "info.custom",
    ])
    for (const file of previewFiles) {
      await access(file.sourcePath)
      assert.equal(file.truncated, false)
    }
    assert.equal(requests.length, 0, "Preview must not contact the AI service")
    const generatedName = await invoke("ai_generate_archive_name", {
      ...args,
      reference,
    })
    assert.equal(generatedName, "项目交付资料")
    const input = JSON.parse(requests[0].messages[1].content)
    assert.deepEqual(
      input.referenceFiles,
      previewFiles.map(({ fileName, content }) => ({ fileName, content }))
    )
    assert.equal(input.baseName, "原始名称")
    assert.deepEqual(input.referenceFiles.map((file) => file.fileName).sort(), [
      "README.MD",
      "info.custom",
    ])
    assert.match(JSON.stringify(input), /中文项目交付说明/)
    assert.match(JSON.stringify(input), /定制扩展名内容/)
    assert.ok(!JSON.stringify(input).includes("不应发送的内容"))
    assert.ok(!JSON.stringify(input).includes("naming-sources"))
    for (const ref of [
      null,
      { ...reference, extensions: "unmatched" },
      { ...reference, selectedPaths: [] },
    ]) {
      await invoke("ai_generate_archive_name", { ...args, reference: ref })
      assert.equal(requests.at(-1).messages[1].content, "原始名称")
    }
    await assert.rejects(
      invoke("ai_generate_archive_name", {
        ...args,
        reference: { ...reference, extensions: " " },
      }),
      /请至少填写一种参考文件扩展名/
    )
    assert.equal(requests.length, 4)
    await page.getByRole("button", { name: "压缩", exact: true }).click()
    await page
      .getByRole("switch", { name: "完成后打开", exact: true })
      .uncheck()
    await openAiOptions()
    await page
      .getByRole("switch", { name: "使用 AI 优化名称", exact: true })
      .check()
    await expect(
      page.getByRole("switch", { name: "参考文件内容", exact: true })
    ).not.toBeChecked()
    await page
      .getByRole("switch", { name: "参考文件内容", exact: true })
      .check()
    await expect
      .poll(async () => {
        await invoke("plugin:event|emit_to", {
          target: { kind: "Webview", label: "main" },
          event: "tauri://drag-drop",
          payload: { paths: [sources], position: { x: 0, y: 0 } },
        })
        return page
          .getByTestId("compress-source-scroll")
          .getByText("naming-sources", { exact: true })
          .count()
      })
      .toBe(1)
    const referencePreview = page.getByRole("region", {
      name: "AI 参考文件内容预览",
      exact: true,
    })
    await expect(
      referencePreview.getByText("# 中文项目交付说明", { exact: true })
    ).toBeVisible()
    await writeFile(join(sources, "README.MD"), "# 刷新后的项目说明")
    await referencePreview
      .getByRole("button", { name: "刷新参考文件预览", exact: true })
      .click()
    await expect(
      referencePreview.getByText("# 刷新后的项目说明", { exact: true })
    ).toBeVisible()
    const suffixes = page.getByRole("group", {
      name: "选择参考文件后缀",
      exact: true,
    })
    await expect(
      suffixes.getByRole("button", { name: ".txt", exact: true })
    ).toHaveAttribute("aria-pressed", "true")
    await expect(
      suffixes.getByRole("button", { name: ".md", exact: true })
    ).toHaveAttribute("aria-pressed", "true")
    await page.getByLabel("自定义后缀", { exact: true }).fill("custom")
    await page
      .getByRole("button", { name: "添加后缀标签", exact: true })
      .click()
    await expect(
      suffixes.getByRole("button", { name: ".custom", exact: true })
    ).toHaveAttribute("aria-pressed", "true")
    await page.getByLabel("自定义后缀", { exact: true }).fill("remove, spare")
    await page
      .getByRole("button", { name: "添加后缀标签", exact: true })
      .click()
    await suffixes.getByRole("button", { name: ".spare", exact: true }).click()
    await page
      .getByRole("button", { name: "删除 .remove 标签", exact: true })
      .click()
    await expect(
      suffixes.getByRole("button", { name: ".remove", exact: true })
    ).toHaveCount(0)
    await suffixes.getByRole("button", { name: ".json", exact: true }).click()
    await suffixes.getByRole("button", { name: ".txt", exact: true }).click()
    await expect(
      referencePreview.getByRole("button", {
        name: "查看 info.custom 内容",
        exact: true,
      })
    ).toBeVisible()
    await expect(
      referencePreview.getByRole("button", {
        name: "查看 ignored.txt 内容",
        exact: true,
      })
    ).toHaveCount(0)
    await referencePreview
      .getByRole("button", { name: "查看 info.custom 内容", exact: true })
      .click()
    await expect(
      referencePreview.getByText("定制扩展名内容", { exact: true })
    ).toBeVisible()
    const readmeCheckbox = referencePreview.getByRole("checkbox", {
      name: "将 README.MD 用于 AI 命名",
      exact: true,
    })
    const customCheckbox = referencePreview.getByRole("checkbox", {
      name: "将 info.custom 用于 AI 命名",
      exact: true,
    })
    await expect(readmeCheckbox).toBeChecked()
    await expect(customCheckbox).toBeChecked()
    await readmeCheckbox.uncheck()
    await referencePreview
      .getByRole("button", {
        name: "刷新参考文件预览",
        exact: true,
      })
      .click()
    await expect(readmeCheckbox).not.toBeChecked()
    await expect(customCheckbox).toBeChecked()
    await expect(
      referencePreview.getByText("已选 1 / 2 个", { exact: true })
    ).toBeVisible()
    assert.equal(requests.length, 4, "Preview and selection must stay local")
    await referencePreview.screenshot({
      path: join(evidence, "native-ai-reference-preview.png"),
    })
    const preferences = {
      useAiRename: true,
      useAiFileReference: true,
      selectedExtensions: ["md", "custom", "json"],
      customExtensions: ["custom", "spare"],
    }
    await expect
      .poll(async () => (await invoke("settings_get")).compressionNaming)
      .toEqual(preferences)
    const savedSettings = JSON.parse(
      await readFile(join(data, "settings.json"), "utf8")
    )
    assert.deepEqual(savedSettings.compressionNaming, preferences)
    await close()
    await launch()
    assert.deepEqual(
      (await invoke("settings_get")).compressionNaming,
      preferences
    )
    await page.getByRole("button", { name: "压缩", exact: true }).click()
    await page
      .getByRole("switch", { name: "完成后打开", exact: true })
      .uncheck()
    await openAiOptions()
    await expect(
      page.getByRole("switch", { name: "使用 AI 优化名称", exact: true })
    ).toBeChecked()
    await expect(
      page.getByRole("switch", { name: "参考文件内容", exact: true })
    ).toBeChecked()
    const restoredSuffixes = page.getByRole("group", {
      name: "选择参考文件后缀",
      exact: true,
    })
    for (const [suffix, selected] of [
      [".md", true],
      [".json", true],
      [".custom", true],
      [".txt", false],
      [".spare", false],
    ]) {
      await expect(
        restoredSuffixes.getByRole("button", { name: suffix, exact: true })
      ).toHaveAttribute("aria-pressed", String(selected))
    }
    await expect(
      restoredSuffixes.getByRole("button", { name: ".remove", exact: true })
    ).toHaveCount(0)
    await page.screenshot({ path: join(evidence, "native-ai-reference.png") })
    await page
      .getByRole("switch", { name: "参考文件内容", exact: true })
      .uncheck()
    await page
      .getByRole("switch", { name: "使用 AI 优化名称", exact: true })
      .uncheck()
    const disabledPreferences = {
      ...preferences,
      useAiRename: false,
      useAiFileReference: false,
    }
    await expect
      .poll(async () => (await invoke("settings_get")).compressionNaming)
      .toEqual(disabledPreferences)
    await close()
    await launch()
    await page.getByRole("button", { name: "压缩", exact: true }).click()
    await page
      .getByRole("switch", { name: "完成后打开", exact: true })
      .uncheck()
    await openAiOptions()
    await expect(
      page.getByRole("switch", { name: "使用 AI 优化名称", exact: true })
    ).not.toBeChecked()
    await page
      .getByRole("switch", { name: "使用 AI 优化名称", exact: true })
      .check()
    await expect(
      page.getByRole("switch", { name: "参考文件内容", exact: true })
    ).not.toBeChecked()
    await page
      .getByRole("switch", { name: "使用 AI 优化名称", exact: true })
      .uncheck()
    await expect
      .poll(async () => (await invoke("settings_get")).compressionNaming)
      .toEqual(disabledPreferences)
    await page
      .getByRole("switch", { name: "使用 AI 优化名称", exact: true })
      .check()
    await page
      .getByRole("switch", { name: "参考文件内容", exact: true })
      .check()
    await expect
      .poll(async () => {
        await invoke("plugin:event|emit_to", {
          target: { kind: "Webview", label: "main" },
          event: "tauri://drag-drop",
          payload: { paths: [sources], position: { x: 0, y: 0 } },
        })
        return page
          .getByTestId("compress-source-scroll")
          .getByText("naming-sources", { exact: true })
          .count()
      })
      .toBe(1)
    const currentPreview = page.getByRole("region", {
      name: "AI 参考文件内容预览",
      exact: true,
    })
    const currentReadme = currentPreview.getByRole("checkbox", {
      name: "将 README.MD 用于 AI 命名",
      exact: true,
    })
    const currentCustom = currentPreview.getByRole("checkbox", {
      name: "将 info.custom 用于 AI 命名",
      exact: true,
    })
    await expect(currentReadme).toBeChecked()
    await expect(currentCustom).toBeChecked()
    await currentReadme.uncheck()
    await closeAiOptions()
    await page.getByRole("button", { name: "解压", exact: true }).click()
    await page.getByRole("button", { name: "压缩", exact: true }).click()
    await openAiOptions()
    await expect(currentReadme).not.toBeChecked()
    await expect(currentCustom).toBeChecked()
    await closeAiOptions()
    await page.locator("#archive-name").fill("原始名称")
    const requestCount = requests.length
    await page.getByRole("button", { name: "开始压缩", exact: true }).click()
    await expect
      .poll(
        async () =>
          (await invoke("compression_status", { taskId: null }))?.completed
      )
      .toBe(true)
    const result = await invoke("compression_status", {
      taskId: null,
    })
    assert.equal(result.success, true, result.message)
    assert.equal(requests.length, requestCount + 1)
    const selectedInput = JSON.parse(requests.at(-1).messages[1].content)
    assert.deepEqual(selectedInput.referenceFiles, [
      { fileName: "info.custom", content: "定制扩展名内容" },
    ])
    assert.equal(selectedInput.baseName, "原始名称")
    await access(result.outputPath)
    assert.match(result.outputPath, /项目交付资料\.7z$/)

    await page.getByRole("button", { name: "解压", exact: true }).click()
  } finally {
    if (profileId) await invoke("ai_profile_delete", { profileId })
    await new Promise((done) => server.close(done))
  }
}

if (process.argv.includes("--background-only")) {
  try {
    await launch()
    const { verifyBackground } = await import("./desktop-background.mjs")
    await verifyBackground({
      invoke,
      getPage: () => page,
      root,
      data,
      evidence,
      sevenZip,
      close,
      launch,
    })
    assert.deepEqual(errors, [])
  } finally {
    await close(false)
  }
  console.log(`Background evidence: ${evidence}`)
  process.exit(0)
}

if (process.argv.includes("--archive-extensions-only")) {
  try {
    await launch()
    const { verifyArchiveExtensions } =
      await import("./desktop-archive-extensions.mjs")
    await verifyArchiveExtensions({
      invoke,
      getPage: () => page,
      data,
      evidence,
      binary,
      archive,
      password,
      close,
      launch,
      pastePaths,
    })
    assert.deepEqual(errors, [])
  } finally {
    await close(false)
  }
  console.log(`Archive extension evidence: ${evidence}`)
  process.exit(0)
}

if (process.argv.includes("--improvements-only")) {
  try {
    await launch()
    const { verifyImprovements } = await import("./desktop-improvements.mjs")
    await verifyImprovements({
      page,
      invoke,
      pastePaths,
      archive,
      data,
      evidence,
    })
    await close()
    await launch()
    assert.equal(
      (await invoke("settings_get")).recovery.scanMaxFilesPerDirectory,
      0
    )
    await invoke("data_backup")
    assert.deepEqual(errors, [])
    console.log(
      "PASS: real close and restart completes with an unfinished browser import session"
    )
  } finally {
    await close(false)
  }
  console.log(`Improvement evidence: ${evidence}`)
  process.exit(0)
}

if (process.argv.includes("--batch-compression-only")) {
  try {
    await launch()
    const { verifyBatchCompression } =
      await import("./desktop-batch-compression.mjs")
    await verifyBatchCompression({ invoke, page, data, evidence })
    assert.deepEqual(errors, [])
  } finally {
    await close(false)
  }
  console.log(`Batch compression evidence: ${evidence}`)
  process.exit(0)
}

if (process.argv.includes("--compression-presets-only")) {
  try {
    await launch()
    const { verifyCompressionPresets } =
      await import("./desktop-compression-presets.mjs")
    const preset = await verifyCompressionPresets({
      invoke,
      page,
      data,
      evidence,
      password,
    })
    await close()
    await launch()
    assert.deepEqual(await invoke("compression_presets_list"), [preset])
    assert.deepEqual(errors, [])
  } finally {
    await close(false)
  }
  console.log(`Compression preset evidence: ${evidence}`)
  process.exit(0)
}

if (process.argv.includes("--data-management-only")) {
  try {
    await launch()
    const { verifyDataManagement, verifyAutomaticBackupRestart } =
      await import("./desktop-data-management.mjs")
    const policy = await verifyDataManagement({
      invoke,
      page,
      archive,
      password,
      data,
      evidence,
    })
    await close()
    await launch()
    await verifyAutomaticBackupRestart({ invoke, policy })
    assert.deepEqual(errors, [])
  } finally {
    await close(false)
  }
  console.log(`Data management evidence: ${evidence}`)
  process.exit(0)
}

if (process.argv.includes("--checkpoints-only")) {
  try {
    await launch()
    const { prepareCheckpoints, verifyCheckpointRestart } =
      await import("./desktop-checkpoints.mjs")
    const fixture = await prepareCheckpoints({
      invoke,
      archive,
      password,
      data,
    })
    await close()
    await launch()
    await verifyCheckpointRestart({ invoke, page, evidence, fixture })
    assert.deepEqual(errors, [])
  } finally {
    await close(false)
  }
  console.log(`Checkpoint evidence: ${evidence}`)
  process.exit(0)
}

if (process.argv.includes("--additional-formats-only")) {
  try {
    await launch()
    const { verifyAdditionalFormats } =
      await import("./desktop-additional-formats.mjs")
    await verifyAdditionalFormats({
      invoke,
      page,
      archive,
      password,
      data,
      evidence,
      sevenZip,
    })
    assert.deepEqual(errors, [])
  } finally {
    await close(false)
  }
  console.log(`Additional formats evidence: ${evidence}`)
  process.exit(0)
}

if (process.argv.includes("--background-settings-only")) {
  try {
    await launch()
    const { verifyBackgroundSettings, verifyBackgroundRestart } =
      await import("./desktop-background-settings.mjs")
    await verifyBackgroundSettings({ invoke, page, data, evidence })
    await close()
    await launch()
    await verifyBackgroundRestart({ invoke, page })
    assert.deepEqual(errors, [])
  } finally {
    await close(false)
  }
  console.log(`Background settings evidence: ${evidence}`)
  process.exit(0)
}

if (process.argv.includes("--duplicates-only")) {
  try {
    await launch()
    const { verifyDuplicates } = await import("./desktop-duplicates.mjs")
    await verifyDuplicates({ invoke, page, archive, password, data, evidence })
    assert.deepEqual(errors, [])
  } finally {
    await close(false)
  }
  console.log(`Duplicate check evidence: ${evidence}`)
  process.exit(0)
}

if (process.argv.includes("--preview-index-only")) {
  try {
    await launch()
    const { verifyIndexedPreview } = await import("./desktop-preview-index.mjs")
    await verifyIndexedPreview({ invoke, page, data, evidence, sevenZip })
    assert.deepEqual(errors, [])
  } finally {
    await close(false)
  }
  console.log(`Full index evidence: ${evidence}`)
  process.exit(0)
}

if (process.argv.includes("--workflows-only")) {
  try {
    await launch()
    const { verifyWorkflows } = await import("./desktop-workflows.mjs")
    await verifyWorkflows({ invoke, page, archive, password, data, evidence })
    const { verifyPlanning } = await import("./desktop-planning.mjs")
    await verifyPlanning({ invoke, page, archive, data, evidence })
    const { verifyBatchWorkflows } =
      await import("./desktop-batch-workflows.mjs")
    await verifyBatchWorkflows({
      invoke,
      page,
      archive,
      password,
      data,
      evidence,
    })
    const { verifyUnifiedData, stageInterruptedRestore } =
      await import("./desktop-unified-data.mjs")
    await verifyUnifiedData({ invoke, page, data, evidence, password })
    const presets = await invoke("processing_presets_list")
    const before = await invoke("task_records_list", {
      skip: 0,
      failedOnly: false,
    })
    const queueBeforeRestart = await invoke("recovery_queue_load")
    assert.equal(queueBeforeRestart.enabled, true)
    assert.equal(queueBeforeRestart.items.length, 2)
    assert.ok(
      queueBeforeRestart.items.every(
        (item) =>
          item.state === "success" && item.options?.openWhenDone === false
      )
    )
    const expectedSettings = await stageInterruptedRestore({ invoke, data })
    await close()
    await launch()
    assert.deepEqual(await invoke("settings_get"), expectedSettings)
    console.log(
      "PASS: native startup rolls back interrupted unified restore before exposing data"
    )
    assert.deepEqual(await invoke("processing_presets_list"), presets)
    assert.deepEqual(
      await invoke("task_records_list", { skip: 0, failedOnly: false }),
      before
    )
    assert.deepEqual(await invoke("recovery_queue_load"), queueBeforeRestart)
    const restoredQueue = page.getByRole("region", {
      name: "批次队列",
      exact: true,
    })
    await expect(restoredQueue.getByRole("listitem")).toHaveCount(2)
    await expect(restoredQueue.getByRole("listitem").first()).toContainText(
      "加密归档.dll"
    )
    await expect(restoredQueue.getByRole("listitem").last()).toContainText(
      "普通归档.7z"
    )
    await expect(
      restoredQueue.getByRole("button", { name: "暂无待处理任务", exact: true })
    ).toBeDisabled()
    await page.screenshot({
      path: join(evidence, "native-queue-restored.png"),
      animations: "disabled",
    })
    console.log(
      "PASS: native restart preserves queue order, completed states and preset openWhenDone options"
    )
    assert.deepEqual(errors, [])
  } finally {
    await close(false)
    console.log(`Isolated test data: ${root}`)
  }
  process.exit(0)
}

// A focused acceptance path uses the same isolated WebView and real IPC setup.
if (process.argv.includes("--titlebar-only")) {
  try {
    await launch()
    const { verifyTitlebar } = await import("./desktop-titlebar.mjs")
    await verifyTitlebar({ page, invoke, evidence, child })
    assert.deepEqual(errors, [])
  } finally {
    await close(false)
    console.log(`Isolated test data: ${root}`)
  }
  process.exit(0)
}

if (process.argv.includes("--focus-only")) {
  try {
    await launch()
    const { verifyKeyboardFocus } = await import("./desktop-focus.mjs")
    await verifyKeyboardFocus({ page, invoke, evidence })
  } finally {
    await close(false)
    console.log(`Isolated test data: ${root}`)
  }
  process.exit(0)
}

if (process.argv.includes("--scrollbars-only")) {
  try {
    await launch()
    const { verifyScrollbars } = await import("./desktop-scrollbars.mjs")
    await verifyScrollbars({ page, invoke, root, evidence })
  } finally {
    await close(false)
    console.log(`Isolated test data: ${root}`)
  }
  process.exit(0)
}

if (process.argv.includes("--completion-layout-only")) {
  try {
    await launch()
    const { verifyCompletionLayout } =
      await import("./desktop-completion-layout.mjs")
    let stress
    if (process.argv.includes("--long-content")) {
      const { seedLongContent } = await import("./desktop-long-content.mjs")
      stress = await seedLongContent({
        page,
        invoke,
        root,
        evidence,
        sevenZip,
        historyCount: process.argv.includes("--full-text") ? 1 : 16,
      })
    }
    await verifyCompletionLayout({
      page,
      invoke,
      root,
      evidence,
      sevenZip,
      stress,
    })
    if (process.argv.includes("--full-text")) {
      const { verifyFullText } = await import("./desktop-full-text.mjs")
      await verifyFullText({ page, invoke, root, evidence, stress })
    }
    if (process.argv.includes("--all-pages")) {
      const { verifyAllPageLayouts } = await import("./desktop-all-layouts.mjs")
      await verifyAllPageLayouts({ page, invoke, evidence, stress })
    }
  } finally {
    await close(false)
    console.log(`Isolated test data: ${root}`)
  }
  process.exit(0)
}

if (process.argv.includes("--performance-only")) {
  try {
    await launch()
    const { verifyNativePerformance } =
      await import("./desktop-performance.mjs")
    await verifyNativePerformance({
      page,
      invoke,
      root,
      evidence,
      sevenZip,
      errors,
    })
  } finally {
    await close()
    console.log(`Isolated performance test data: ${root}`)
  }
  process.exit(0)
}

if (process.argv.includes("--lifecycle-only")) {
  try {
    await launch()
    const { verifyNativeLifecycle } = await import("./desktop-lifecycle.mjs")
    await verifyNativeLifecycle({
      page,
      invoke,
      pastePaths,
      root,
      data,
      evidence,
      sevenZip,
      close,
      errors,
    })
  } catch (error) {
    if (page) {
      console.error(
        await page
          .locator("body")
          .innerText()
          .catch(() => "Page unavailable")
      )
      await page
        .screenshot({ path: join(evidence, "lifecycle-failure.png") })
        .catch(() => {})
    }
    throw error
  } finally {
    await close(false)
    console.log(`Isolated test data: ${root}`)
  }
  process.exit(0)
}

if (process.argv.includes("--history-only")) {
  const sources = join(root, "[测试分组] 中文目录")
  const inner = join(sources, "嵌套归档.zip")
  const outer = join(sources, "顶层归档.7z")
  const openedDirectories = []
  const explorerPaths = () => {
    const result = spawnSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-Command",
        "[Console]::OutputEncoding = [System.Text.UTF8Encoding]::new($false); $shell = New-Object -ComObject Shell.Application; @($shell.Windows() | ForEach-Object { try { $_.Document.Folder.Self.Path } catch {} }) | ConvertTo-Json -Compress",
      ],
      { windowsHide: true, encoding: "utf8" }
    )
    assert.equal(result.status, 0, result.stderr)
    const paths = JSON.parse(result.stdout.trim() || "[]")
    return (Array.isArray(paths) ? paths : [paths]).filter(
      (value) => typeof value === "string"
    )
  }
  try {
    await mkdir(sources, { recursive: true })
    for (const [format, target, source] of [
      ["zip", inner, payload],
      ["7z", outer, inner],
    ]) {
      const created = spawnSync(
        sevenZip,
        ["a", `-t${format}`, `-p${password}`, target, source],
        { windowsHide: true, encoding: "utf8" }
      )
      assert.equal(created.status, 0, created.stderr)
    }
    await launch()
    const started = await invoke("recovery_start", {
      request: {
        archivePath: outer,
        outputDirectory: join(root, "解压结果"),
        knownPassword: password,
        recursive: true,
        computeMode: "cpuOnly",
      },
    })
    await expect
      .poll(
        async () =>
          (await invoke("recovery_status", { taskId: started.taskId }))
            ?.completed,
        { timeout: 60_000 }
      )
      .toBe(true)
    const status = await invoke("recovery_status", { taskId: started.taskId })
    assert.equal(status.success, true, status.message)
    assert.equal(status.extractedNestedArchiveCount, 1, status.message)
    const history = await invoke("history_list", {
      query: { searchText: "嵌套归档", skip: 0, take: 1 },
    })
    assert.equal(history.totalCount, 1)
    assert.equal(history.matchedCount, 1)
    assert.equal(history.entries[0].archiveName, "顶层归档.7z")
    assert.equal(history.entries[0].children.length, 1)
    assert.equal(history.entries[0].children[0].archiveName, "嵌套归档.zip")
    await close()
    await launch()
    await page.getByRole("button", { name: "历史", exact: true }).click()
    const rootEntry = page.getByRole("article", {
      name: "顶层归档.7z",
      exact: true,
    })
    const nestedEntry = page.getByRole("article", {
      name: "嵌套归档.zip",
      exact: true,
    })
    const toggle = page.getByRole("button", {
      name: "嵌套压缩包 · 1",
      exact: true,
    })
    await expect(toggle).toHaveAttribute("aria-expanded", "false")
    await expect(nestedEntry).not.toBeVisible()
    await toggle.click()
    await expect(nestedEntry).toBeVisible()
    assert.ok(
      (await nestedEntry.boundingBox()).y > (await rootEntry.boundingBox()).y
    )
    await nestedEntry
      .getByRole("button", { name: "查看密码", exact: true })
      .click()
    await expect(nestedEntry.locator("code")).toHaveText(password)
    await toggle.click()
    await expect(nestedEntry).not.toBeVisible()
    await toggle.click()
    await expect(nestedEntry.locator("code")).toHaveText("••••••••")
    await unlink(outer)
    // The archive may have been removed; its containing directory still opens.
    await rootEntry
      .getByRole("button", { name: "记录详情", exact: true })
      .click()
    const historyDetails = page.getByRole("dialog", {
      name: "记录详情",
      exact: true,
    })
    await historyDetails
      .getByRole("button", { name: "打开压缩包所在文件夹", exact: true })
      .click()
    await expect(
      historyDetails.getByRole("button", {
        name: "打开压缩包所在文件夹",
        exact: true,
      })
    ).toBeEnabled()
    openedDirectories.push(sources)
    await expect
      .poll(
        () =>
          explorerPaths().some(
            (path) =>
              resolve(path).toLowerCase() === resolve(sources).toLowerCase()
          ),
        { timeout: 15_000 }
      )
      .toBe(true)
    await historyDetails
      .getByRole("button", { name: "关闭", exact: true })
      .click()
    const output = history.entries[0].children[0].outputDirectory
    await nestedEntry
      .getByRole("button", { name: "打开解压目录", exact: true })
      .click()
    openedDirectories.push(output)
    await expect
      .poll(
        () =>
          explorerPaths().some(
            (path) =>
              resolve(path).toLowerCase() === resolve(output).toLowerCase()
          ),
        { timeout: 15_000 }
      )
      .toBe(true)
    const search = page.getByRole("searchbox", { name: "搜索压缩包名称或路径" })
    await search.fill("嵌套归档")
    await search.press("Enter")
    await expect(rootEntry).toBeVisible()
    if ((await toggle.getAttribute("aria-expanded")) !== "true") {
      await toggle.click()
    }
    await expect(nestedEntry).toBeVisible()
    await page.screenshot({ path: join(evidence, "native-nested-history.png") })
    assert.deepEqual(errors, [])
    console.log(
      "PASS: real nested extraction / grouped search and pagination / restart / DPAPI password / Explorer folder shortcuts."
    )
  } catch (error) {
    await page
      ?.screenshot({ path: join(evidence, "native-history-failure.png") })
      .catch(() => {})
    throw error
  } finally {
    await close(false)
    spawnSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-Command",
        "$targets = ConvertFrom-Json $env:ARC_HISTORY_TEST_FOLDERS; $shell = New-Object -ComObject Shell.Application; foreach ($window in @($shell.Windows())) { try { if ($targets -contains $window.Document.Folder.Self.Path) { $window.Quit() } } catch {} }",
      ],
      {
        windowsHide: true,
        stdio: "ignore",
        env: {
          ...process.env,
          ARC_HISTORY_TEST_FOLDERS: JSON.stringify(openedDirectories),
        },
      }
    )
    console.log(`Isolated history test data: ${root}`)
  }
  process.exit(0)
}

try {
  await launch()
  await verifyAiFileReference()
  assert.equal((await invoke("recovery_queue_load")).enabled, false)
  await page.getByRole("button", { name: "打开解压选项" }).click()
  await page.getByLabel("记住任务队列").click()
  await expect(page.getByLabel("记住任务队列")).toBeChecked()
  await page.keyboard.press("Escape")
  await pastePaths([archive, pending, changed])
  await expect(
    page.getByRole("button", { name: "按顺序处理 3 项" })
  ).toBeEnabled()
  await expect
    .poll(
      async () =>
        JSON.parse(await readFile(join(data, "recovery-queue.json"), "utf8"))
          .items.length
    )
    .toBe(3)
  await close()
  await writeFile(
    changed,
    Buffer.concat([await readFile(changed), Buffer.from("changed")])
  )
  await launch()
  await page.getByRole("button", { name: "打开解压选项" }).click()
  await expect(page.getByText(/已找回 3 项/)).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(
    page.getByText("源文件或分卷的大小、修改时间已改变，请移除后重新添加。")
  ).toBeVisible()
  await page
    .getByRole("button", { name: "移除 changed.7z", exact: true })
    .click()
  assert.equal(
    await invoke("recovery_status", { taskId: null }),
    null,
    "Restored queue must not start itself"
  )
  await page.getByRole("button", { name: "打开解压选项" }).click()
  await page.getByRole("switch", { name: "完成后打开输出文件夹" }).uncheck()
  await page
    .getByRole("dialog")
    .getByRole("button", { name: "关闭", exact: true })
    .click()
  await page.getByLabel("本批次优先密码（可选）").fill(password)
  await page.getByRole("button", { name: "按顺序处理 2 项" }).click()
  await expect
    .poll(
      async () => {
        const journal = JSON.parse(
          await readFile(join(data, "recovery-queue.json"), "utf8")
        )
        return journal.items.map((item) => item.state)
      },
      { timeout: 60_000 }
    )
    .toEqual(["success", "success"])
  const status = await invoke("recovery_status", { taskId: null })
  assert.equal(status.success, true)
  assert.equal(status.recoveredPassword, password)
  assert.equal(
    await readFile(join(status.outputDirectory, "payload.txt"), "utf8"),
    "ArcRecall isolated native test\n"
  )
  assert.ok(
    !(await readFile(join(data, "recovery-queue.json"), "utf8")).includes(
      password
    )
  )
  await page.getByRole("button", { name: "复制恢复密码", exact: true }).click()
  await expect(
    page
      .locator("[data-sonner-toaster]")
      .getByText("密码已复制", { exact: true })
  ).toBeVisible()
  await page.getByRole("button", { name: "导出任务报告", exact: true }).click()
  await expect(
    page.getByRole("button", { name: "导出 JSON", exact: true })
  ).toBeVisible()
  await page.getByRole("button", { name: "导出 JSON", exact: true }).click()
  await expect(page.getByText(/报告文件：/)).toBeVisible()
  await page.getByRole("button", { name: "导出 CSV", exact: true }).click()
  await expect(page.getByText(/报告文件：.*\.csv/)).toBeVisible()
  for (const name of await readdir(join(data, "exports"))) {
    const content = await readFile(join(data, "exports", name), "utf8")
    assert.ok(!content.includes(password), "Report contains password")
    assert.ok(
      !content.includes("literal-password"),
      "Default report contains source path"
    )
    if (name.endsWith(".json"))
      assert.equal(JSON.parse(content).summary.status, "success")
  }
  await page.screenshot({ path: join(evidence, "native-result.png") })
  const history = await invoke("history_list", {
    query: { searchText: "literal-password", skip: 0, take: 100 },
  })
  assert.equal(
    history.totalCount,
    1,
    "Identical archive contents share a history record"
  )
  assert.equal(history.matchedCount, 1)
  const savedArchive = history.entries[0]
  assert.equal(
    savedArchive.archiveName,
    "literal-password.7z",
    "Keep the first recorded name after a renamed copy succeeds"
  )
  assert.equal(resolve(savedArchive.archivePath), resolve(pending))
  assert.equal(
    resolve(savedArchive.outputDirectory),
    resolve(status.outputDirectory)
  )
  await close()
  await launch()
  await page.getByRole("button", { name: "历史", exact: true }).click()
  const historyEntries = page.getByRole("article")
  await expect(
    historyEntries.getByText("literal-password.7z", { exact: true })
  ).toBeVisible()
  const historyDetails = page.getByRole("dialog", {
    name: "记录详情",
    exact: true,
  })
  await historyEntries
    .getByRole("button", { name: "记录详情", exact: true })
    .click()
  await expect(
    historyDetails.getByText(savedArchive.archivePath, { exact: true })
  ).toBeVisible()
  await expect(
    historyDetails.getByText(savedArchive.outputDirectory, { exact: true })
  ).toBeVisible()
  await historyDetails
    .getByRole("button", { name: "关闭", exact: true })
    .click()
  await page.getByRole("button", { name: "查看密码", exact: true }).click()
  await expect(
    historyEntries.locator("code").filter({ hasText: password })
  ).toBeVisible()
  const historySearch = page.getByRole("searchbox", {
    name: "搜索压缩包名称或路径",
  })
  await historySearch.fill("pending.7z")
  await historySearch.press("Enter")
  await expect(
    historyEntries.getByText("literal-password.7z", { exact: true })
  ).toBeVisible()
  await expect(
    page.getByRole("button", { name: "查看密码", exact: true })
  ).toBeVisible()
  await historyEntries
    .getByRole("button", { name: "记录详情", exact: true })
    .click()
  await historyDetails
    .getByRole("button", { name: "复制压缩包路径", exact: true })
    .click()
  await expect(
    page
      .locator("[data-sonner-toaster]")
      .getByText("路径已复制", { exact: true })
  ).toBeVisible()
  await page.screenshot({ path: join(evidence, "native-history.png") })
  await historyDetails
    .getByRole("button", { name: "关闭", exact: true })
    .click()
  await page.getByRole("button", { name: "解压", exact: true }).click()
  await expect(
    page.getByRole("button", { name: "暂无待处理任务", exact: true })
  ).toBeDisabled()
  await page.getByRole("button", { name: "打开解压选项" }).click()
  await page.getByLabel("记住任务队列").click()
  await expect(page.getByLabel("记住任务队列")).not.toBeChecked()
  await page.keyboard.press("Escape")
  await expect
    .poll(async () => {
      try {
        await access(join(data, "recovery-queue.json"))
        return true
      } catch {
        return false
      }
    })
    .toBe(false)
  // Exercise the real setting, IPC and filesystem cleanup for nested outputs.
  const cleanupSource = join(root, "cleanup-source")
  const cleanupInput = join(root, "cleanup-input")
  await mkdir(join(cleanupSource, "empty", "a", "b"), { recursive: true })
  await mkdir(join(cleanupSource, "keep"), { recursive: true })
  await writeFile(join(cleanupSource, "keep", ".hidden"), "keep hidden file")
  await writeFile(join(cleanupSource, "zero.txt"), "")
  await mkdir(join(cleanupInput, "empty", "a", "b"), { recursive: true })
  const cleanupArchive = join(root, "cleanup.7z")
  for (const [archivePath, source] of [
    [join(cleanupInput, "inner.7z"), cleanupSource],
    [cleanupArchive, cleanupInput],
  ]) {
    const packed = spawnSync(sevenZip, ["a", "-t7z", archivePath, source], {
      windowsHide: true,
      encoding: "utf8",
    })
    assert.equal(packed.status, 0, packed.stderr)
  }
  await page.getByRole("button", { name: "设置", exact: true }).click()
  await page.getByRole("button", { name: "解压行为", exact: true }).click()
  const extractionOptions = page.getByRole("dialog", {
    name: "解压行为",
    exact: true,
  })
  const cleanupSwitch = extractionOptions.getByRole("switch", {
    name: "智能清理空文件夹",
  })
  await expect(cleanupSwitch).toBeEnabled()
  await expect(cleanupSwitch).toBeChecked()
  const flattenSwitch = extractionOptions.getByRole("switch", {
    name: "去除多层无效嵌套",
  })
  await expect(flattenSwitch).toBeChecked()
  // Exercise explicit opt-out while verifying empty-folder cleanup separately.
  await flattenSwitch.click()
  await expect
    .poll(
      async () =>
        (await invoke("settings_get")).recovery.flattenOutputDirectories
    )
    .toBe(false)
  await expect(flattenSwitch).toBeEnabled()
  for (const enabled of [false, true]) {
    // Verify keyboard activation as well as the pointer interaction.
    if (enabled) await cleanupSwitch.click()
    else {
      await cleanupSwitch.focus()
      await cleanupSwitch.press("Space")
    }
    await expect
      .poll(
        async () =>
          (await invoke("settings_get")).recovery.removeEmptyDirectories
      )
      .toBe(enabled)
    await expect(cleanupSwitch).toBeEnabled()
    const outputDirectory = join(root, `cleanup-output-${enabled}`)
    await mkdir(join(outputDirectory, "cleanup-input", "existing", "empty"), {
      recursive: true,
    })
    const started = await invoke("recovery_start", {
      request: {
        archivePath: cleanupArchive,
        outputDirectory,
        recursive: true,
        computeMode: "cpuOnly",
        avoidOutputCollision: false,
      },
    })
    await expect
      .poll(
        async () =>
          (await invoke("recovery_status", { taskId: started.taskId }))
            .completed,
        { timeout: 30_000 }
      )
      .toBe(true)
    const cleaned = await invoke("recovery_status", { taskId: started.taskId })
    assert.equal(cleaned.success, true, cleaned.message)
    assert.equal(cleaned.extractedNestedArchiveCount, 1)
    const nested = join(
      outputDirectory,
      "cleanup-input",
      "inner",
      "cleanup-source"
    )
    for (const empty of [
      join(outputDirectory, "cleanup-input", "empty"),
      join(nested, "empty"),
    ]) {
      if (enabled) await assert.rejects(access(empty), { code: "ENOENT" })
      else await access(join(empty, "a", "b"))
    }
    await access(join(outputDirectory, "cleanup-input", "existing", "empty"))
    assert.equal(
      await readFile(join(nested, "keep", ".hidden"), "utf8"),
      "keep hidden file"
    )
    assert.equal((await readFile(join(nested, "zero.txt"))).length, 0)
    if (enabled) assert.match(cleaned.message, /已清理 6 个空文件夹/)
  }
  await expect(flattenSwitch).not.toBeChecked()
  await flattenSwitch.click()
  await expect
    .poll(
      async () =>
        (await invoke("settings_get")).recovery.flattenOutputDirectories
    )
    .toBe(true)
  await expect(flattenSwitch).toBeEnabled()
  const flatOutput = join(root, "flatten-output")
  const flatTask = await invoke("recovery_start", {
    request: {
      archivePath: cleanupArchive,
      outputDirectory: flatOutput,
      recursive: true,
      computeMode: "cpuOnly",
      avoidOutputCollision: true,
    },
  })
  await expect
    .poll(
      async () =>
        (await invoke("recovery_status", { taskId: flatTask.taskId }))
          .completed,
      { timeout: 30_000 }
    )
    .toBe(true)
  const flatResult = await invoke("recovery_status", {
    taskId: flatTask.taskId,
  })
  assert.equal(flatResult.success, true, flatResult.message)
  assert.equal(flatResult.extractedNestedArchiveCount, 1)
  assert.equal(
    await readFile(
      join(
        flatOutput,
        "cleanup-input",
        "inner",
        "cleanup-source",
        "keep",
        ".hidden"
      ),
      "utf8"
    ),
    "keep hidden file"
  )
  assert.equal(
    (
      await readFile(
        join(flatOutput, "cleanup-input", "inner", "cleanup-source", "zero.txt")
      )
    ).length,
    0
  )
  await access(join(flatOutput, "cleanup-input", "inner.7z"))
  assert.match(flatResult.message, /已去除 0 层多余嵌套/)
  for (const path of flatResult.contentDirectories) await access(path)
  // Exact repeated archive names may fold, but one original name and all
  // meaningful child paths must remain. Verify both settings against real IPC.
  const repeatedSource = join(root, "repeated")
  const innerSource = join(root, "inner")
  const innerContent = join(innerSource, "inner", "src", "main", "java")
  const photos = join(repeatedSource, "repeated", "照片", "2026", "旅行")
  const contents = Buffer.from([0, 255, 1, 128, 0, 42])
  await mkdir(innerContent, { recursive: true })
  await writeFile(join(innerContent, "data.bin"), contents)
  await writeFile(join(innerContent, "zero.txt"), "")
  await mkdir(join(innerSource, "inner", "empty", "leaf"), { recursive: true })
  await mkdir(photos, { recursive: true })
  await writeFile(join(photos, "photo.bin"), contents)
  await mkdir(join(repeatedSource, "repeated", "empty", "leaf"), {
    recursive: true,
  })
  const innerArchive = join(repeatedSource, "repeated", "inner.7z")
  const repeatedArchive = join(root, "repeated.7z")
  for (const [archivePath, source] of [
    [innerArchive, innerSource],
    [repeatedArchive, repeatedSource],
  ]) {
    const packed = spawnSync(sevenZip, ["a", "-t7z", archivePath, source], {
      windowsHide: true,
      encoding: "utf8",
    })
    assert.equal(packed.status, 0, packed.stderr)
  }
  const archiveBytes = await readFile(repeatedArchive)
  const innerBytes = await readFile(innerArchive)
  for (const enabled of [false, true]) {
    await flattenSwitch.click()
    await expect
      .poll(
        async () =>
          (await invoke("settings_get")).recovery.flattenOutputDirectories
      )
      .toBe(enabled)
    await expect(flattenSwitch).toBeEnabled()
    const outputDirectory = join(root, `repeated-output-${enabled}`)
    const started = await invoke("recovery_start", {
      request: {
        archivePath: repeatedArchive,
        outputDirectory,
        recursive: true,
        computeMode: "cpuOnly",
        avoidOutputCollision: true,
      },
    })
    await expect
      .poll(
        async () =>
          (await invoke("recovery_status", { taskId: started.taskId }))
            .completed,
        { timeout: 30_000 }
      )
      .toBe(true)
    const result = await invoke("recovery_status", { taskId: started.taskId })
    assert.equal(result.success, true, result.message)
    assert.equal(result.extractedNestedArchiveCount, 1)
    const outer = enabled
      ? join(outputDirectory, "repeated")
      : join(outputDirectory, "repeated", "repeated")
    const inner = enabled
      ? join(outer, "inner", "inner")
      : join(outer, "inner", "inner", "inner")
    assert.deepEqual(
      await readFile(join(outer, "照片", "2026", "旅行", "photo.bin")),
      contents
    )
    assert.deepEqual(
      await readFile(join(inner, "src", "main", "java", "data.bin")),
      contents
    )
    assert.equal(
      (await readFile(join(inner, "src", "main", "java", "zero.txt"))).length,
      0
    )
    assert.deepEqual(await readFile(join(outer, "inner.7z")), innerBytes)
    assert.deepEqual(await readFile(repeatedArchive), archiveBytes)
    assert.match(result.message, /已清理 4 个空文件夹/)
    assert.match(result.message, enabled ? /已去除 2 层多余嵌套/ : /已清理/)
    for (const path of result.contentDirectories) await access(path)
  }
  await page.screenshot({
    path: join(evidence, "native-empty-folder-settings.png"),
  })
  await close()
  await launch()
  assert.equal(
    (await invoke("settings_get")).recovery.removeEmptyDirectories,
    true
  )
  assert.equal(
    (await invoke("settings_get")).recovery.flattenOutputDirectories,
    true
  )
  // A distinct archive avoids successful-history reuse and stays busy on wrong candidates.
  const cancellable = join(root, "cancellable.7z")
  assert.equal(
    spawnSync(
      sevenZip,
      [
        "a",
        "-t7z",
        "-mhe=on",
        "-punknown-fixture-password",
        cancellable,
        payload,
      ],
      { windowsHide: true }
    ).status,
    0
  )
  await invoke("dictionary_add", {
    candidates: Array.from({ length: 500 }, (_, index) => `wrong-${index}`),
  })
  const request = {
    archivePath: cancellable,
    outputDirectory: join(root, "cancel-output"),
    recursive: false,
    computeMode: "cpuOnly",
    avoidOutputCollision: true,
  }
  const cancelTask = await invoke("recovery_start", { request })
  let liveDictionaryStatus
  await expect
    .poll(
      async () => {
        liveDictionaryStatus = await invoke("recovery_status", {
          taskId: cancelTask.taskId,
        })
        return liveDictionaryStatus?.dictionaryProgress?.currentIndex ?? 0
      },
      { timeout: 15_000 }
    )
    .toBeGreaterThan(0)
  assert.equal(
    liveDictionaryStatus.attemptedCount,
    liveDictionaryStatus.dictionaryProgress.currentIndex - 1
  )
  assert.ok(liveDictionaryStatus.dictionaryProgress.candidate)
  assert.equal(liveDictionaryStatus.currentArchiveFormatLabel, "7z")
  assert.ok(
    !JSON.stringify(liveDictionaryStatus.events).includes(
      liveDictionaryStatus.dictionaryProgress.candidate
    )
  )
  // Reload to attach to the real running worker through recovery_latest_task.
  await page.reload()
  const progressPanel = page.getByRole("region", { name: "字典恢复进度" })
  await expect(progressPanel).toBeVisible({ timeout: 15_000 })
  await expect(page.getByText(/^识别类型：/)).toHaveText("识别类型：7z")
  await expect(progressPanel).toContainText("正在测试第")
  await progressPanel.getByRole("button", { name: "显示当前候选" }).click()
  await expect(progressPanel.locator("code")).not.toHaveText("••••••••")
  await page.screenshot({
    path: join(evidence, "native-dictionary-progress.png"),
  })
  await expect(page.locator(".byte-stream")).toHaveAttribute(
    "data-activity",
    "running"
  )
  const setWindowVisibility = (show) => {
    const result = spawnSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-Command",
        `
      Add-Type -TypeDefinition 'using System; using System.Runtime.InteropServices; public class MotionWindow { [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int n); [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h); [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr h); }'
      $taskWindow = ${motionWindowHandle ? `[IntPtr]${motionWindowHandle}` : `[Diagnostics.Process]::GetProcessById(${child.pid}).MainWindowHandle`}
      [MotionWindow]::ShowWindow($taskWindow, ${show ? 9 : 6}) | Out-Null
      ${show ? "[MotionWindow]::SetForegroundWindow($taskWindow) | Out-Null" : ""}
      [MotionWindow]::IsIconic($taskWindow)
      $taskWindow.ToInt64()
    `,
      ],
      { windowsHide: true, encoding: "utf8" }
    )
    assert.equal(result.status, 0, result.stderr)
    const [minimized, handle] = result.stdout.trim().split(/\r?\n/)
    assert.equal(minimized, show ? "False" : "True")
    assert.match(handle, /^[1-9][0-9]*$/)
    motionWindowHandle = handle
  }
  setWindowVisibility(false)
  await expect(page.locator(".byte-stream")).toHaveAttribute(
    "data-paused",
    "true"
  )
  const animationTime = await page
    .locator(".byte-stream")
    .evaluate((e) => e.getAnimations({ subtree: true })[0]?.currentTime)
  assert.equal(typeof animationTime, "number")
  await delay(200)
  assert.equal(
    await page
      .locator(".byte-stream")
      .evaluate((e) => e.getAnimations({ subtree: true })[0]?.currentTime),
    animationTime
  )
  setWindowVisibility(true)
  await page.bringToFront()
  await expect(page.locator(".byte-stream")).toHaveAttribute(
    "data-paused",
    "false"
  )
  assert.equal(
    await invoke("recovery_cancel", { taskId: cancelTask.taskId }),
    true
  )
  await expect
    .poll(
      async () =>
        (await invoke("recovery_status", { taskId: cancelTask.taskId }))
          ?.cancelled,
      { timeout: 15_000 }
    )
    .toBe(true)
  assert.equal(
    (await invoke("recovery_status", { taskId: cancelTask.taskId }))
      .dictionaryProgress,
    null
  )
  await expect(progressPanel).not.toBeVisible()
  await expect(page.locator(".byte-stream")).toHaveAttribute(
    "data-activity",
    "idle"
  )
  // Window close must cancel and join the active native worker before deleting its workspace.
  await invoke("recovery_start", { request })
  await close()
  const sessionRoot = join(data, "temp", "recovery-sessions")
  for (const name of await readdir(sessionRoot)) {
    if (name.startsWith("session-"))
      assert.deepEqual(await readdir(join(sessionRoot, name)), ["owner.lock"])
    else assert.equal(name, "cleanup.lock")
  }
  assert.deepEqual(errors, [])
  console.log(
    `PASS: native UI / Rust IPC / AI file references / restart / changed source / real 7-Zip / report files / empty-folder cleanup / wrapper flattening / cancellation / close cleanup. Screenshots: ${evidence}`
  )
} catch (error) {
  console.error(error)
  if (page)
    console.error(
      await page
        .locator("body")
        .innerText()
        .catch(() => "Page unavailable")
    )
  if (page)
    await page
      .screenshot({ path: join(evidence, "failure.png") })
      .catch(() => {})
  throw error
} finally {
  await close(false)
  // Keep isolated evidence for inspection. Never delete arbitrary user-provided paths.
  console.log(`Isolated test data: ${root}`)
}
