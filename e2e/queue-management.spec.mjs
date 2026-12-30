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
      ...(window.queueTaskOverrides?.[request.archivePath] ?? {}),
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

async function pastePaths(page, paths) {
  await page.evaluate((paths) => {
    const clipboardData = new DataTransfer()
    clipboardData.setData("text/plain", paths.join("\r\n"))
    window.dispatchEvent(
      new ClipboardEvent("paste", { clipboardData, cancelable: true })
    )
  }, paths)
}

test("归档工具紧邻左对齐，小窗口可用键盘展开并收起更多工具", async ({
  page,
}) => {
  await setup(page)
  await pastePaths(page, ["C:/资料/普通归档.zip"])
  const tools = page.getByRole("group", { name: "归档工具" })
  const more = tools.getByRole("button", { name: "更多工具" })
  const repair = tools.getByRole("button", { name: "生成正确后缀副本" })
  await expect(more).toHaveAttribute("aria-expanded", "false")
  await expect(repair).toBeHidden()
  for (const [width, height] of [
    [1280, 820],
    [640, 426],
  ]) {
    await page.setViewportSize({ width, height })
    const buttons = tools.getByRole("button")
    await expect(buttons).toHaveCount(5)
    const rects = await buttons.evaluateAll((nodes) =>
      nodes.map((node) => node.getBoundingClientRect().toJSON())
    )
    const bounds = await tools.boundingBox()
    // The small window shares its width with a pinned queue.
    const rows = width === 640 ? [rects.slice(0, 2), rects.slice(2)] : [rects]
    if (rows.length > 1)
      expect(rows[1][0].y).toBeGreaterThanOrEqual(rows[0][0].bottom)
    for (const row of rows) {
      expect(Math.abs(row[0].x - bounds.x)).toBeLessThan(4)
      for (const [i, rect] of row.entries()) {
        expect(Math.abs(rect.y - row[0].y)).toBeLessThan(2)
        expect(rect.right).toBeLessThanOrEqual(bounds.x + bounds.width + 1)
        if (i > 0) {
          const gap = rect.left - row[i - 1].right
          expect(gap).toBeGreaterThanOrEqual(0)
          expect(gap).toBeLessThan(32)
        }
      }
    }
  }
  await more.press("Enter")
  await expect(more).toHaveAttribute("aria-expanded", "true")
  await expect(repair).toBeVisible()
  await expect(
    tools.getByRole("button", { name: "分卷诊断／补卷重试" })
  ).toBeVisible()
  await repair.press("Escape")
  await expect(repair).toBeHidden()
  await expect(more).toBeFocused()
})

test("重复粘贴同一组分卷只有一个任务，启动一次并使用首卷", async ({ page }) => {
  const panel = await setup(page, ["独立归档.zip"])
  const parts = ["001", "002", "003"].map((n) => "C:/资料/分卷归档.7z." + n)
  await page.evaluate((parts) => {
    const invoke = window.__TAURI_INTERNALS__.invoke
    window.queueFinishTasks = true
    window.__TAURI_INTERNALS__.invoke = (command, args) => {
      if (command === "archive_group_paths")
        return Promise.resolve([{ path: parts[0], volumePaths: parts }])
      return invoke(command, args)
    }
  }, parts)
  await pastePaths(page, [parts[1], parts[2], parts[0]])
  await expect(panel.getByText("批次队列 · 2 项")).toBeVisible()
  await expect(panel.getByText("共 3 卷")).toBeVisible()
  await expect(panel.getByText("分卷归档.7z.001", { exact: true })).toHaveCount(
    1
  )
  await pastePaths(page, parts.slice(1))
  await expect(
    page.getByText("所选归档已在队列中", { exact: true })
  ).toBeVisible()
  await panel.getByRole("button", { name: "按顺序处理 2 项" }).click()
  await expect
    .poll(() =>
      page.evaluate(() =>
        window.queueCalls
          .filter(({ command }) => command === "recovery_start")
          .map(({ args }) => args.request.archivePath)
      )
    )
    .toEqual(["C:/资料/独立归档.zip", parts[0]])
  await expect(panel.getByText("已完成", { exact: true })).toHaveCount(2)
})

test("缺卷提示与状态对应，补齐后重新导入更新原项", async ({ page }) => {
  const panel = await setup(page, ["已有归档.zip"])
  const parts = ["001", "002", "003"].map((n) => "C:/资料/补卷归档.7z." + n)
  await page.evaluate((parts) => {
    const invoke = window.__TAURI_INTERNALS__.invoke
    window.__TAURI_INTERNALS__.invoke = (command, args) => {
      if (command !== "archive_group_paths") return invoke(command, args)
      const complete = args.paths.includes(parts[1])
      return Promise.resolve([
        {
          path: parts[0],
          volumePaths: complete ? parts : [parts[0], parts[2]],
          warning: complete ? null : "7z 分卷不完整，缺少 补卷归档.7z.002。",
        },
      ])
    }
  }, parts)
  await pastePaths(page, [parts[2], parts[0]])
  const row = panel.getByRole("listitem").filter({ hasText: "补卷归档.7z.001" })
  await expect(row.getByText("缺卷", { exact: true })).toBeVisible()
  await expect(row).toContainText("缺少 补卷归档.7z.002")
  await expect(page.getByText(/1 个归档缺卷/)).toBeVisible()
  await pastePaths(page, parts)
  await expect(row.getByText("共 3 卷")).toBeVisible()
  await expect(row.getByText("等待")).toBeVisible()
  await expect(row).not.toContainText("缺少")
  await expect(panel.getByRole("listitem")).toHaveCount(2)
  await expect(page.getByText("1 个归档已补齐分卷")).toBeVisible()
})

test("预览等待中的归档只保留队列启动入口，移除后恢复单独解压", async ({
  page,
}) => {
  const panel = await setup(page, ["普通归档.zip"])
  await pastePaths(page, ["C:/资料/普通归档.zip"])
  const single = page.getByRole("button", {
    name: "开始恢复并解压",
    exact: true,
  })
  await expect(page.getByText("已在队列中", { exact: true })).toBeVisible()
  await expect(panel.getByRole("listitem")).toHaveAttribute(
    "aria-current",
    "true"
  )
  await expect(single).toBeHidden()
  await expect(
    panel.getByRole("button", { name: "按顺序处理 1 项" })
  ).toBeEnabled()
  await panel.getByRole("button", { name: "移除 普通归档.zip" }).click()
  await expect(single).toBeEnabled()
  await expect(page.getByText("已在队列中", { exact: true })).toBeHidden()
})

test("不同目录的同名归档在队列中显示各自的来源目录", async ({ page }) => {
  await page.setViewportSize({ width: 640, height: 426 })
  const panel = await setup(page, [
    "文档/同名归档.7z.001",
    "备份/同名归档.7z.001",
  ])
  const rows = panel.getByRole("listitem")
  await expect(rows).toHaveCount(2)
  await expect(rows.nth(0)).toContainText("C:/资料/文档/")
  await expect(rows.nth(1)).toContainText("C:/资料/备份/")
  await expect(
    panel.getByRole("button", { name: "移除 C:/资料/备份/同名归档.7z.001" })
  ).toBeVisible()
  expect(
    await panel.evaluate((element) => element.scrollWidth - element.clientWidth)
  ).toBeLessThanOrEqual(1)
})

test("已有队列时选择后续卷，在选择区显示首卷或缺卷提示", async ({ page }) => {
  await page.setViewportSize({ width: 640, height: 426 })
  await setup(page)
  await page.evaluate(() => {
    const invoke = window.__TAURI_INTERNALS__.invoke
    window.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (command !== "archive_analyze") return invoke(command, args)
      if (args.path.endsWith(".003")) {
        throw new Error(
          "7z 分卷不完整，缺少 资料包.7z.002。请将分卷放在同一目录后重试。"
        )
      }
      return {
        archivePath: "C:/资料/资料包.7z.001",
        fileName: "资料包.7z.001",
        format: "sevenZip",
        formatLabel: "7z",
        fileSize: 4096,
        volumeCount: 3,
        suggestedOutputDirectory: "C:/资料/资料包.7z",
      }
    }
  })
  const select = (path) => pastePaths(page, [path])
  await select("C:/资料/资料包.7z.002")
  await expect(
    page.getByText(/共 3 卷 · 已从 \.002 定位到首卷 \.001/)
  ).toBeInViewport()
  await select("C:/资料/资料包.7z.003")
  const alert = page
    .getByRole("alert")
    .filter({ hasText: "缺少 资料包.7z.002" })
  await expect(alert).toBeInViewport({ ratio: 1 })
  await expect(
    alert.getByRole("button", { name: "分卷诊断／补卷重试" })
  ).toBeInViewport({ ratio: 1 })
})

test("失败项没有事件记录时，重复打开详情仍显示对应文件和错误", async ({
  page,
}) => {
  const panel = await setup(page, ["设计资料.zip", "项目文档.zip"])
  await page.evaluate(() => {
    window.queueFinishTasks = true
    const failed = {
      success: false,
      rootExtractionCompleted: false,
      phase: "failed",
    }
    window.queueTaskOverrides = {
      "C:/资料/设计资料.zip": { ...failed, message: "输出目录不可写" },
      "C:/资料/项目文档.zip": { ...failed, message: "无法读取源文件" },
    }
  })
  await panel.getByRole("button", { name: "按顺序处理 2 项" }).click()
  const rows = panel.getByRole("listitem")
  await expect(rows.last()).toContainText("无法读取源文件")
  await expect(panel.getByRole("button", { name: "选择等待项" })).toBeHidden()
  await expect(panel.getByRole("group", { name: "所选任务操作" })).toBeHidden()
  const dialog = page.getByRole("dialog", { name: "解压与扫描详细过程" })
  for (const [index, name, message] of [
    [1, "项目文档.zip", "无法读取源文件"],
    [1, "项目文档.zip", "无法读取源文件"],
    [0, "设计资料.zip", "输出目录不可写"],
  ]) {
    const details = rows.nth(index).getByRole("button", { name: "详情" })
    await details.click()
    await expect(dialog).toBeVisible()
    await expect(dialog).toContainText(name)
    await expect(dialog).toContainText(message)
    await expect(dialog).toContainText("失败")
    await expect(dialog).toContainText("暂无过程记录")
    await page.keyboard.press("Escape")
    await expect(dialog).toBeHidden()
    await expect(details).toBeFocused()
  }
  const presets = page.getByRole("button", { name: "处理预设", exact: true })
  await expect(presets).toBeHidden()
  await page.getByText("更多工具", { exact: true }).click()
  await expect(presets).toBeEnabled()
})

test("单项处理中只显示一个取消入口，详情随进度更新且能看到最终结果", async ({
  page,
}) => {
  const panel = await setup(page, ["归档文档.zip"])
  await panel.getByRole("button", { name: "按顺序处理 1 项" }).click()
  const details = panel.getByRole("button", { name: "详情", exact: true })
  await expect(details).toBeVisible()
  await expect(page.getByRole("button", { name: "取消任务" })).toHaveCount(1)
  await expect(
    page.getByRole("button", {
      name: /停止批次|当前项完成后暂停|取消当前项|处理预设|扫描文件夹|分卷诊断/,
    })
  ).toHaveCount(0)
  await expect(panel.getByLabel("本批次优先密码（可选）")).toBeHidden()
  await details.press("Enter")
  const dialog = page.getByRole("dialog", { name: "解压与扫描详细过程" })
  await expect(dialog).toContainText("实时更新")
  await page.evaluate(() => {
    window.queueTaskOverrides = {
      "C:/资料/归档文档.zip": {
        events: [
          {
            sequence: 1,
            phase: "extracting",
            engine: "7-Zip",
            elapsedMs: 2000,
            message: "正在写入文档",
            recursiveDepth: 0,
          },
        ],
      },
    }
  })
  await expect(dialog).toContainText("正在写入文档")
  await page.evaluate(() => {
    window.queueFinishTasks = true
  })
  await expect(dialog).toContainText("处理完成")
  await page.keyboard.press("Escape")
  await expect(dialog).toBeHidden()
  await expect(panel).toHaveAttribute("data-settled", "true")
})

for (const source of ["队列详情", "详细过程"]) {
  test(`${source}保持显示打开时的文件，关闭后跟随批次进度`, async ({
    page,
  }) => {
    const first = "[测试分组] 项目文档与验收附件归档资料.zip"
    const panel = await setup(page, [first, "参考资料.zip"])
    await page.setViewportSize({ width: 640, height: 394 })
    await page.evaluate((name) => {
      const path = `C:/资料/${name}`
      window.queueTaskOverrides = {
        [path]: {
          events: [
            {
              sequence: 1,
              phase: "extracting",
              engine: "7-Zip",
              message: "正在写入文档",
              elapsedMs: 1500,
              archivePath: path,
              recursiveDepth: 0,
            },
          ],
        },
      }
    }, first)
    await panel.getByRole("button", { name: "按顺序处理 2 项" }).click()
    const trigger =
      source === "队列详情"
        ? panel.getByRole("button", { name: "详情", exact: true })
        : page.getByRole("button", { name: /详细过程/ })
    await expect(trigger).toBeInViewport({ ratio: 1 })
    await expect(
      page.getByRole("button", { name: "打开解压选项" })
    ).toBeInViewport({ ratio: 1 })
    await trigger.click()
    const dialog = page.getByRole("dialog")
    await expect(dialog).toContainText(first)
    await page.evaluate((name) => {
      Object.assign(window.queueTaskOverrides[`C:/资料/${name}`], {
        running: false,
        completed: true,
        success: true,
        phase: "completed",
        rootExtractionCompleted: true,
        message: "处理完成",
      })
    }, first)
    await expect(
      page.locator('[aria-label="批次任务"] > li').last()
    ).toContainText("处理中")
    await expect(dialog).toContainText("处理完成")
    await expect(dialog).toContainText(first)
    await page.keyboard.press("Escape")
    await expect(dialog).toBeHidden()
    await expect(page.locator(".byte-archive-origin")).toContainText(
      "参考资料.zip"
    )
  })
}

test("嵌套解压仅在当前层显示进度，长文件名单行显示且事件层号一致", async ({
  page,
}) => {
  const panel = await setup(page, [
    "项目资料.zip",
    "参考文档.zip",
    "素材库.zip",
    "附件.zip",
    "照片.zip",
  ])
  const layers = page.getByLabel("已识别归档层级")
  const active = layers.locator('[data-state="running"]')
  await panel.getByRole("button", { name: "按顺序处理 5 项" }).click()
  await expect(active).toContainText("L1")
  await page.evaluate(() => {
    const archivePath =
      "C:/资料/项目资料/[测试分组] 场景素材与动画渲染资源合集 2026-11 完整归档及附件.7z"
    window.queueTaskOverrides = {
      "C:/资料/项目资料.zip": {
        recursiveEnabled: true,
        recursiveDepth: 1,
        rootExtractionCompleted: true,
        currentArchivePath: archivePath,
        currentArchiveFormatLabel: "7z",
        scannedFileCount: 3,
        extractedNestedArchiveCount: 1,
        elapsedMs: 52000,
        engine: "7-Zip",
        message: "正在解压嵌套归档到目标目录",
        events: [
          {
            sequence: 1,
            phase: "extracting",
            archivePath,
            recursiveDepth: 1,
            engine: "7-Zip",
            elapsedMs: 51000,
            message: "正在解压嵌套归档",
          },
        ],
      },
    }
  })
  await expect(active).toContainText("L2")
  await expect(active).toContainText("解压中")
  await expect(layers.locator('[data-slot="spinner"]')).toHaveCount(1)
  await expect(page.locator(".byte-archive-origin")).toContainText(
    "项目资料.zip"
  )
  await expect(page.locator(".byte-archive-heading h1")).toHaveCount(0)
  const result = page.locator('[data-slot="recovery-result"]')
  await expect(result).toContainText("已检查 3 个文件")
  await expect(result).not.toContainText(
    /递归处理|当前第|正在解压嵌套归档|场景素材/
  )
  const pause = panel.getByRole("button", { name: "当前项完成后暂停" })
  const stop = panel.getByRole("button", { name: "停止批次" })
  const box = await pause.boundingBox()
  await expect(stop).toBeVisible()
  expect(await stop.boundingBox()).toMatchObject({
    height: box.height,
    y: box.y,
  })
  await page.mouse.move(0, 0)
  await page.screenshot({ path: test.info().outputPath("nested-layers.png") })
  await result.getByRole("button", { name: /详细过程/ }).click()
  const dialog = page.getByRole("dialog")
  await expect(dialog).toContainText("第 2 层")
  await expect(dialog).toContainText("正在解压嵌套归档到目标目录")
  await page.keyboard.press("Escape")
  await expect(dialog).toBeHidden()
  await page.setViewportSize({ width: 640, height: 426 })
  expect((await panel.locator(".byte-queue-header").boundingBox()).height).toBe(
    box.height
  )
  const file = active.locator("[data-full-text]")
  expect(
    await file.evaluate(
      (el) =>
        el.scrollWidth > el.clientWidth && el.scrollHeight === el.clientHeight
    )
  ).toBe(true)
  await expect(active.locator(".byte-layer-status")).toBeInViewport({
    ratio: 1,
  })
  await file.hover()
  const tooltip = page.locator('[data-slot="tooltip-content"]')
  await expect(tooltip).toBeVisible()
  await expect(tooltip).toContainText("完整归档及附件.7z")
})

test("批次运行时取消当前项会继续下一项，停止批次保留等待项", async ({
  page,
}) => {
  const panel = await setup(page)
  await panel.getByRole("button", { name: "按顺序处理 3 项" }).click()
  const rows = panel.getByRole("listitem")
  const cancel = rows.first().getByRole("button", { name: "取消当前项" })
  await expect(cancel).toBeEnabled()
  await expect(panel.getByRole("button", { name: "停止批次" })).toBeEnabled()
  await page.evaluate(() => {
    const invoke = window.__TAURI_INTERNALS__.invoke
    window.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (command !== "recovery_cancel") return invoke(command, args)
      window.queueTaskOverrides ??= {}
      window.queueTaskOverrides[args.taskId] = {
        phase: "cancelled",
        cancelled: true,
        completed: true,
        success: false,
        running: false,
        message: "任务已取消",
      }
      return true
    }
  })
  await cancel.click()
  await expect(rows.first()).toContainText("已取消")
  await expect(rows.nth(1)).toContainText("处理中")
  await panel.getByRole("button", { name: "停止批次" }).click()
  await expect(rows.nth(1)).toContainText("已取消")
  await expect(rows.last()).toContainText("等待")
  await expect(
    panel.getByRole("button", { name: "按顺序处理 1 项" })
  ).toBeEnabled()
})

test("高缩放下批量操作只对勾选项显示，运行后仍可查看详情和停止", async ({
  page,
}) => {
  await page.setViewportSize({ width: 640, height: 394 })
  const panel = await setup(page, [
    "设计资料.zip",
    "参考素材.zip",
    "项目文档.zip",
    "归档资料.zip",
  ])
  const selected = panel.getByRole("group", { name: "所选任务操作" })
  await expect(selected).toBeHidden()
  await panel.getByRole("checkbox").first().check()
  await expect(selected).toContainText("已选 1 项")
  await expect(
    selected.getByRole("button", { name: "移除所选 1 项" })
  ).toBeInViewport({ ratio: 1 })
  await expect(panel.getByRole("button", { name: "清空队列" })).toBeHidden()
  await expect(panel.getByText(/勾选仅用于管理/)).toBeVisible()
  const start = panel.getByRole("button", { name: "按顺序处理 4 项" })
  await expect(start).toBeInViewport({ ratio: 1 })
  await start.click()
  await expect(selected).toBeHidden()
  for (const name of ["停止批次", "取消当前项", "详情", "当前项完成后暂停"]) {
    await expect(
      panel.getByRole("button", { name, exact: true })
    ).toBeInViewport({ ratio: 1 })
  }
  const view = page.locator(
    '[data-workbench="extract"] [data-slot="workbench-page-content"]'
  )
  for (const width of [640, 960, 1280, 390]) {
    await page.setViewportSize({ width, height: width === 640 ? 394 : 800 })
    for (const region of [view, panel, panel.getByRole("list")]) {
      expect(
        await region.evaluate((el) => el.scrollWidth - el.clientWidth)
      ).toBeLessThanOrEqual(1)
    }
    if (width >= 640)
      expect(
        await view.evaluate((el) => el.scrollHeight - el.clientHeight)
      ).toBeLessThanOrEqual(1)
  }
  await panel.getByRole("button", { name: "详情", exact: true }).click()
  await expect(page.getByRole("dialog")).toContainText("设计资料.zip")
  await page.getByRole("button", { name: "关闭", exact: true }).click()
  await expect(page.getByRole("dialog")).toBeHidden()
})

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
  ).toBeHidden()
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
  ).toBeHidden()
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
