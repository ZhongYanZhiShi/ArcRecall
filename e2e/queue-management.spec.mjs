import { test, expect } from "@playwright/test"

async function setup(page, names = ["第一.zip", "第二.zip", "第三.zip"]) {
  await page.addInitScript((names) => {
    window.queueCalls = []
    window.queueSaves = []
    window.queueFinishTasks = false
    const items = names.map((name, index) => ({
      id: index + 1,
      path: `C:/资料/${name}`,
      state: "waiting",
    }))
    const preset = {
      name: "资料整理",
      outputDirectory: "D:/整理",
      recursive: false,
      computeMode: "cpuOnly",
      dictionaryGroup: null,
      openWhenDone: false,
    }
    const task = (request, running) => ({
      taskId: request.archivePath,
      phase: running ? "extracting" : "completed",
      running,
      completed: !running,
      success: !running,
      cancelled: false,
      failureKind: null,
      failurePhase: null,
      gpuStarted: false,
      archivePath: request.archivePath,
      archiveFormat: "zip",
      archiveFormatLabel: "ZIP",
      engine: "7z",
      message: running ? "正在处理" : "处理完成",
      candidateCount: 0,
      attemptedCount: 0,
      startedAtMs: Date.now(),
      elapsedMs: 10,
      recoveredPassword: null,
      outputDirectory: request.outputDirectory,
      computeMode: "cpuOnly",
      recursiveEnabled: false,
      recursiveDepth: 0,
      currentArchivePath: null,
      nestedArchiveCount: 0,
      extractedNestedArchiveCount: 0,
      skippedNestedArchiveCount: 0,
      scannedFileCount: 0,
      rootExtractionCompleted: !running,
      depthLimitReached: false,
      countLimitReached: false,
      events: [],
      ...(window.nestedResult && !running
        ? {
            elapsedMs: 2400,
            recoveredPassword: "test-only",
            recursiveEnabled: true,
            scannedFileCount: 4,
            extractedNestedArchiveCount: 1,
            nestedArchiveCount: 1,
            contentDirectories: [`${request.outputDirectory}/内容`],
            completedArchivePaths: [
              request.archivePath,
              `${request.outputDirectory}/内层.7z`,
            ],
            archiveTree: [
              {
                path: request.archivePath,
                parent: null,
                output: request.outputDirectory,
                state: "success",
              },
              {
                path: `${request.outputDirectory}/内层.7z`,
                parent: request.archivePath,
                output: `${request.outputDirectory}/内容`,
                state: "success",
              },
            ],
          }
        : {}),
    })
    let currentRequest
    window.__TAURI_INTERNALS__ = {
      metadata: {
        currentWindow: { label: "main" },
        currentWebview: { label: "main" },
      },
      transformCallback: () => 1,
      unregisterCallback: () => {},
      async invoke(command, args) {
        window.queueCalls.push({ command, args })
        if (command === "desktop_launch_list") return []
        if (command === "app_update_status" || command === "app_update_check")
          return {
            currentVersion: "0.2.0",
            configured: false,
            autoUpdate: false,
            phase: "idle",
            version: null,
            notes: null,
            downloadedBytes: 0,
            totalBytes: null,
            lastChecked: null,
            error: null,
          }
        if (command === "recovery_queue_load")
          return { version: 1, enabled: true, items }
        if (command === "recovery_queue_save") {
          window.queueSaves.push(args)
          return null
        }
        if (command === "processing_presets_list") return [preset]
        if (command === "processing_preset_apply") {
          if (window.queueRejectPreset) throw new Error("预设输出目录不存在")
          return preset
        }
        if (command === "archive_analyze")
          return {
            archivePath: args.path,
            fileName: args.path.split("/").at(-1),
            format: "zip",
            formatLabel: "ZIP",
            fileSize: 100,
            volumeCount: 1,
            suggestedOutputDirectory: args.path.replace(/\.zip$/, ""),
          }
        if (command === "recovery_start") {
          currentRequest = args.request
          return task(currentRequest, !window.queueFinishTasks)
        }
        if (command === "recovery_status")
          return currentRequest
            ? task(currentRequest, !window.queueFinishTasks)
            : null
        if (command === "recovery_capabilities")
          return { gpuAvailable: false, cpuAvailable: true, methods: [] }
        if (command === "settings_get")
          return {
            recovery: { computeMode: "cpuOnly" },
            engine: {},
            logging: { level: "info", maxDiskMib: 25 },
          }
        if (command === "dictionary_groups") return []
        if (command === "dictionary_count") return 0
        return null
      },
    }
  }, names)
  await page.goto("/")
  const panel = page.getByRole("region", { name: "批次队列", exact: true })
  await expect(panel.getByText(`批次队列 · ${names.length} 项`)).toBeVisible()
  return panel
}

test("最小窗口放大至 150% 后，四项队列、输出和选项无需滚动即可操作", async ({
  page,
}) => {
  await page.setViewportSize({ width: 640, height: 426 })
  const names = [
    "设计资料 01.zip",
    "项目文档 02.zip",
    "参考素材 03.zip",
    "[测试分组] 中文目录 归档资料 04.zip",
  ]
  const panel = await setup(page, names)
  await page.evaluate(() => {
    window.queueFinishTasks = true
    window.nestedResult = true
  })
  await panel.getByRole("button", { name: "按顺序处理 4 项" }).click()
  await expect(panel).toHaveAttribute("data-settled", "true")
  const content = page.locator(
    '[data-workbench="extract"] [data-slot="workbench-page-content"]'
  )
  const expectFits = async () => {
    for (const region of [content, panel.locator("ol")]) {
      expect(
        await region.evaluate((el) =>
          Math.max(
            el.scrollHeight - el.clientHeight,
            el.scrollWidth - el.clientWidth
          )
        )
      ).toBeLessThanOrEqual(1)
    }
    for (const name of [
      "打开解压文件夹",
      "打开内层内容目录",
      "显示恢复密码",
      "打开解压选项",
    ]) {
      await expect(
        page.getByRole("button", { name, exact: true })
      ).toBeInViewport({ ratio: 1 })
    }
    await expect(panel.getByRole("listitem").last()).toBeInViewport({
      ratio: 1,
    })
  }
  await expectFits()
  await panel.getByRole("button", { name: `查看详情 ${names[0]}` }).click()
  await expect(panel.locator('[aria-current="true"]')).toContainText(names[0])
  await panel.getByRole("checkbox").last().click()
  await expect(
    panel.getByRole("button", { name: "移除所选 1 项" })
  ).toBeInViewport({ ratio: 1 })
  await expectFits()
  await page.screenshot({ path: test.info().outputPath("compact-result.png") })
})

test("最小窗口的五项队列只在展开批量操作后滚动，勾选的末项保持可见", async ({
  page,
}) => {
  // Browser previews omit the desktop window's 32px title bar.
  await page.setViewportSize({ width: 640, height: 426 - 32 })
  const names = Array.from({ length: 5 }, (_, i) => `归档 ${i + 1}.zip`)
  const panel = await setup(page, names)
  await page.evaluate(() => {
    window.queueFinishTasks = true
    window.nestedResult = true
  })
  await panel.getByRole("button", { name: "按顺序处理 5 项" }).click()
  await expect(panel).toHaveAttribute("data-settled", "true")
  const list = panel.getByRole("list", { name: "批次任务" })
  const rows = list.getByRole("listitem")
  await expect(rows.first()).toBeInViewport({ ratio: 1 })
  await expect(rows.last()).toBeInViewport({ ratio: 1 })
  await rows
    .first()
    .getByRole("button", { name: /查看详情/ })
    .click()
  await rows.last().getByRole("checkbox").click()
  await expect
    .poll(() => list.evaluate((el) => el.scrollTop))
    .toBeGreaterThan(0)
  await expect(rows.last()).toBeInViewport({ ratio: 0.99 })
  await expect(
    page.getByRole("button", { name: "打开解压选项" })
  ).toBeInViewport({ ratio: 1 })
  await panel.getByRole("button", { name: "清除选择" }).click()
  await expect(rows.first()).toBeInViewport({ ratio: 1 })
  await expect(rows.last()).toBeInViewport({ ratio: 1 })
})

for (const viewport of [
  { width: 640, height: 426 },
  { width: 854, height: 640 },
  { width: 1280, height: 800 },
]) {
  test(`长队列滚动和批量选择时结果与底栏保持原位（${viewport.width}）`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport)
    const names = Array.from({ length: 12 }, (_, i) => `资料 ${i + 1}.zip`)
    const panel = await setup(page, names)
    await page.evaluate(() => {
      window.queueFinishTasks = true
      window.nestedResult = true
    })
    await panel.getByRole("button", { name: "按顺序处理 12 项" }).click()
    await expect(panel).toHaveAttribute("data-settled", "true")
    const list = panel.getByRole("list", { name: "批次任务" })
    const rows = list.getByRole("listitem")
    const positions = () =>
      page.evaluate(() => {
        const content = document.querySelector(
          '[data-workbench="extract"] [data-slot="workbench-page-content"]'
        )
        return {
          top: content.scrollTop,
          overflow: content.scrollHeight - content.clientHeight,
          controls: [
            ".byte-result-actions",
            '[aria-label="批次队列"]',
            '[aria-label="打开解压选项"]',
          ].map(
            (selector) =>
              content.querySelector(selector).getBoundingClientRect().top
          ),
        }
      })
    // The scroll offset rounds to device pixels at the end of the list.
    await expect(rows.last()).toBeInViewport({ ratio: 0.99 })
    const initial = await positions()
    expect(initial.top).toBe(0)
    expect(initial.overflow).toBeLessThanOrEqual(1)
    await list.getByRole("checkbox").last().click()
    const clear = panel.getByRole("button", { name: "清除选择" })
    await expect(clear).toBeInViewport({ ratio: 1 })
    await expect(rows.last()).toBeInViewport({ ratio: 0.99 })
    await list.hover()
    await page.mouse.wheel(0, -2000)
    await expect(rows.first()).toBeInViewport({ ratio: 1 })
    await expect(rows.last()).not.toBeInViewport()
    await rows
      .first()
      .getByRole("button", { name: /查看详情/ })
      .click()
    await expect(rows.first()).toHaveAttribute("aria-current", "true")
    await list.hover()
    await page.mouse.wheel(0, 2000)
    await expect(rows.last()).toBeInViewport({ ratio: 0.99 })
    await expect(clear).toBeInViewport({ ratio: 1 })
    expect(await positions()).toEqual(initial)
    await clear.click()
    expect(await positions()).toEqual(initial)
    if (viewport.width === 1280) {
      await rows
        .last()
        .getByRole("button", { name: /查看详情/ })
        .click()
      await page.setViewportSize({ width: 960, height: 640 })
      await page.setViewportSize({ width: 640, height: 426 })
      await expect(rows.last()).toBeInViewport({ ratio: 0.99 })
    }
  })
}

test("批次完成后优先展示输出，可切换结果、展开归档和管理所选项", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 })
  const panel = await setup(page)
  await page.evaluate(() => {
    window.queueFinishTasks = true
    window.nestedResult = true
  })
  await panel.getByRole("button", { name: "按顺序处理 3 项" }).click()
  await expect(panel).toHaveAttribute("data-settled", "true")
  await expect(
    page.getByRole("heading", { name: "解压完成", exact: true })
  ).toBeVisible()
  await expect(panel.getByLabel("本批次优先密码（可选）")).toBeHidden()
  await expect(panel.getByText("移除所选 0 项")).toBeHidden()
  const open = page.getByRole("button", { name: "打开解压文件夹", exact: true })
  await expect(open).toBeInViewport({ ratio: 1 })
  const tree = page.getByText("嵌套归档结果树（2）")
  await expect(tree).toBeVisible()
  const nested = page.getByText("内层.7z", { exact: true })
  await expect(nested).toBeVisible()
  const options = page.getByRole("button", { name: "打开解压选项" })
  await expect(options).toBeInViewport({ ratio: 1 })
  const footer = await options.boundingBox()
  expect(800 - footer.y - footer.height).toBeLessThanOrEqual(24)
  await tree.click()
  await expect(nested).toBeHidden()
  await panel.getByRole("button", { name: "查看详情 第二.zip" }).click()
  await expect(panel.locator('[aria-current="true"]')).toContainText("第二.zip")
  await expect(open).toHaveAttribute("title", "C:/资料/第二")
  await expect(nested).toBeVisible()
  await page.mouse.move(0, 0)
  await expect(page.getByText(/TypeError/)).toHaveCount(0)
  await page.screenshot({ path: test.info().outputPath("batch-result.png") })
  for (const width of [960, 1024]) {
    await page.setViewportSize({ width, height: 640 })
    await expect(nested).toBeHidden()
    await expect(panel).toBeInViewport({ ratio: 1 })
    await expect(open).toBeInViewport({ ratio: 1 })
  }
  await page.setViewportSize({ width: 1280, height: 760 })
  await expect(nested).toBeVisible()
  await page.screenshot({ path: test.info().outputPath("batch-tree.png") })
  await page.getByText("更多工具", { exact: true }).click()
  await expect(page.getByRole("button", { name: "扫描文件夹" })).toBeVisible()
  await panel.getByRole("button", { name: "查看详情 第一.zip" }).click()
  await expect(nested).toBeVisible()
  await page.getByRole("button", { name: /详细过程/ }).click()
  await expect(page.getByLabel("已识别归档层级")).toBeVisible()
  await page.keyboard.press("Escape")
  await expect(page.getByRole("dialog")).toBeHidden()
  await page.getByRole("button", { name: "切换到浅色", exact: true }).click()
  await page.setViewportSize({ width: 390, height: 844 })
  await expect(nested).toBeHidden()
  const content = page.locator(
    '[data-workbench="extract"] [data-slot="workbench-page-content"]'
  )
  await expect(open).toBeInViewport({ ratio: 1 })
  expect(await content.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(
    true
  )
  await page.screenshot({ path: test.info().outputPath("narrow-result.png") })
  await panel.getByRole("checkbox", { name: "选择队列项 第一.zip" }).click()
  await expect(
    panel.getByRole("button", { name: "批量检查完整性" })
  ).toBeEnabled()
  await panel.getByRole("button", { name: "移除所选 1 项" }).click()
  await expect(panel.getByRole("listitem")).toHaveCount(2)
})

test("队列等待项可调序、应用预设和批量移除，修改按新顺序写入任务记忆", async ({
  page,
}) => {
  const panel = await setup(page)
  await expect(
    panel.getByRole("button", { name: "批量检查完整性", exact: true })
  ).toBeDisabled()
  await panel
    .getByRole("button", { name: "上移 第三.zip", exact: true })
    .click()
  await expect(panel.locator("ol > li p[title]")).toHaveText([
    "第一.zip",
    "第三.zip",
    "第二.zip",
  ])
  await panel
    .getByRole("checkbox", { name: "选择队列项 第三.zip", exact: true })
    .click()
  await panel
    .getByRole("button", { name: "为所选等待项应用预设", exact: true })
    .click()
  const dialog = page.getByRole("dialog", {
    name: "为等待项应用预设",
    exact: true,
  })
  await dialog.getByRole("combobox", { name: "队列处理预设" }).click()
  await page.getByRole("option", { name: "资料整理", exact: true }).click()
  await dialog
    .getByRole("button", { name: "确认应用到所选等待项", exact: true })
    .click()
  await expect(dialog).not.toBeVisible()
  const saved = await page.evaluate(() => window.queueSaves.at(-1))
  expect(saved.items.map((item) => item.path)).toEqual([
    "C:/资料/第一.zip",
    "C:/资料/第三.zip",
    "C:/资料/第二.zip",
  ])
  expect(saved.items[1].options).toEqual({
    outputDirectory: "D:/整理",
    recursive: false,
    computeMode: "cpuOnly",
    dictionaryGroup: null,
    openWhenDone: false,
  })
  expect(saved.items[0].options).toBeUndefined()
  expect(saved.items[2].options).toBeUndefined()
  await panel
    .getByRole("checkbox", { name: "选择队列项 第二.zip", exact: true })
    .click()
  await panel
    .getByRole("button", { name: "移除所选 2 项", exact: true })
    .click()
  await expect(panel.locator("ol > li p[title]")).toHaveText(["第一.zip"])
  await expect
    .poll(() => page.evaluate(() => window.queueSaves.at(-1)?.items.length))
    .toBe(1)
  await page.screenshot({
    path: test.info().outputPath("queue-management.png"),
  })
})

test("安排暂停会等待当前项成功并保留后续等待项，继续处理不重跑已完成项", async ({
  page,
}) => {
  const panel = await setup(page)
  await panel
    .getByRole("button", { name: "按顺序处理 3 项", exact: true })
    .click()
  await panel
    .getByRole("button", { name: "当前项完成后暂停", exact: true })
    .click()
  await expect(
    panel.getByText("已安排暂停：当前归档仍会完成处理，随后保留等待项。")
  ).toBeVisible()
  await expect(
    panel.getByRole("checkbox", { name: "选择队列项 第二.zip", exact: true })
  ).toBeDisabled()
  expect(
    await page.evaluate(() =>
      window.queueCalls.some((call) => call.command === "recovery_cancel")
    )
  ).toBe(false)
  await page.evaluate(() => {
    window.queueFinishTasks = true
  })
  await expect(
    panel.getByRole("button", { name: "继续处理 2 项", exact: true })
  ).toBeVisible()
  await expect(panel.locator("ol > li").nth(0)).toContainText("已完成")
  await expect(panel.locator("ol > li").nth(1)).toContainText("等待")
  expect(
    await page.evaluate(
      () =>
        window.queueCalls.filter((call) => call.command === "recovery_start")
          .length
    )
  ).toBe(1)
  await page.screenshot({ path: test.info().outputPath("queue-paused.png") })
  await panel
    .getByRole("button", { name: "继续处理 2 项", exact: true })
    .click()
  await expect(panel).toHaveAttribute("data-settled", "true")
  await expect(
    panel.getByRole("button", { name: /按顺序处理|继续处理/ })
  ).toHaveCount(0)
  expect(
    await page.evaluate(() =>
      window.queueCalls
        .filter((call) => call.command === "recovery_start")
        .map((call) => call.args.request.archivePath)
    )
  ).toEqual(["C:/资料/第一.zip", "C:/资料/第二.zip", "C:/资料/第三.zip"])
})

test("预设校验失败会保留等待项原选项并显示错误", async ({ page }) => {
  const panel = await setup(page)
  await page.evaluate(() => {
    window.queueRejectPreset = true
  })
  await panel
    .getByRole("checkbox", { name: "选择队列项 第一.zip", exact: true })
    .click()
  await panel
    .getByRole("button", { name: "为所选等待项应用预设", exact: true })
    .click()
  const dialog = page.getByRole("dialog", {
    name: "为等待项应用预设",
    exact: true,
  })
  await dialog.getByRole("combobox", { name: "队列处理预设" }).click()
  await page.getByRole("option", { name: "资料整理", exact: true }).click()
  await dialog
    .getByRole("button", { name: "确认应用到所选等待项", exact: true })
    .click()
  await expect(dialog.getByRole("alert")).toContainText("预设输出目录不存在")
  expect(await page.evaluate(() => window.queueSaves.length)).toBe(0)
})

test("隐藏解压页期间队列继续更新，返回后订阅显示完成状态且不重复启动", async ({
  page,
}) => {
  const panel = await setup(page)
  await panel
    .getByRole("button", { name: "按顺序处理 3 项", exact: true })
    .click()
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          window.queueCalls.filter((call) => call.command === "recovery_start")
            .length
      )
    )
    .toBe(1)
  const nav = page.getByRole("navigation")
  await nav.getByRole("button", { name: "压缩", exact: true }).click()
  await expect(panel).not.toBeVisible()
  await page.evaluate(() => {
    window.queueFinishTasks = true
  })
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          window.queueCalls.filter((call) => call.command === "recovery_start")
            .length
      )
    )
    .toBe(3)
  await nav.getByRole("button", { name: "解压", exact: true }).click()
  await expect(panel).toHaveAttribute("data-settled", "true")
  await expect(
    panel.getByRole("button", { name: /按顺序处理|继续处理/ })
  ).toHaveCount(0)
  for (let index = 0; index < 3; index++)
    await expect(panel.locator("ol > li").nth(index)).toContainText("已完成")
  expect(
    await page.evaluate(
      () =>
        window.queueCalls.filter((call) => call.command === "recovery_start")
          .length
    )
  ).toBe(3)
})
