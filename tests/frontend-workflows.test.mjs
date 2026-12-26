import { sourceHarness } from "./helpers/source-harness.mjs"
import assert from "node:assert/strict"
import test from "node:test"

const deferred = () => {
  let resolve
  const promise = new Promise((done) => {
    resolve = done
  })
  return { promise, resolve }
}
const updateContextMock = { useAppUpdate: () => ({ setInstallGuard() {} }) }
const settle = async () => {
  for (let i = 0; i < 8; i += 1) await Promise.resolve()
}

test("断点继续防止重复启动，失败保留列表且删除需明确确认", async () => {
  const pending = deferred()
  let starts = 0
  let deletes = 0
  const item = {
    id: "resume-test",
    archivePath: "C:/归档.dll",
    outputDirectory: "C:/输出",
    engine: "7-Zip CPU",
    candidateCount: 20,
    completedCandidates: 4,
    busy: false,
    error: null,
  }
  const harness = sourceHarness({
    "@/lib/recovery": {
      listRecoveryCheckpoints: async () => [item],
      deleteRecoveryCheckpoint: async () => {
        deletes += 1
      },
    },
  })
  const { RecoveryCheckpoints } = harness.load(
    "src/components/home/recovery-checkpoints.tsx"
  )
  const render = () =>
    harness.render(RecoveryCheckpoints, {
      disabled: false,
      onResume: async () => {
        starts += 1
        await pending.promise
        throw new Error("源文件内容已经改变")
      },
    })
  button(render(), "继续密码恢复").props.onClick()
  await settle()
  const start = button(render(), "继续恢复").props.onClick
  start()
  start()
  await settle()
  assert.equal(starts, 1)
  assert.equal(button(render(), "继续恢复").props.disabled, true)
  pending.resolve()
  await settle()
  assert.match(JSON.stringify(render()), /源文件内容已经改变/)
  assert.equal(find(render(), (node) => node.type === "Sheet").props.open, true)
  button(render(), "删除断点").props.onClick()
  assert.equal(deletes, 0)
  button(render(), "确认删除断点").props.onClick()
  await settle()
  assert.equal(deletes, 1)
  assert.match(JSON.stringify(render()), /没有可继续的密码恢复任务/)
  harness.hide()
})

test("清空断点跳过运行项，部分删除或刷新失败时保留剩余记录", async () => {
  const checkpoints = ["占用", "运行中", "损坏", "已暂停"].map((name) => ({
    id: name,
    archivePath: `C:/测试目录/${name}.zip`,
    candidateCount: 0,
    busy: name === "运行中",
    error: name === "损坏" ? "断点记录损坏" : null,
  }))
  const calls = []
  let reads = 0
  const harness = sourceHarness({
    "@/lib/recovery": {
      listRecoveryCheckpoints: async () => {
        if (reads++) throw new Error("读取失败")
        return checkpoints
      },
      deleteRecoveryCheckpoint: async (id) => {
        calls.push(id)
        if (id === "占用") throw new Error("断点正在使用")
      },
    },
  })
  const { RecoveryCheckpoints } = harness.load(
    "src/components/home/recovery-checkpoints.tsx"
  )
  const render = () => harness.render(RecoveryCheckpoints, { disabled: false })
  button(render(), "继续密码恢复").props.onClick()
  await settle()
  button(render(), "清空断点").props.onClick()
  assert.deepEqual(calls, [])
  const confirm = find(render(), (node) => node.type === "AlertDialogAction")
  confirm.props.onClick()
  confirm.props.onClick()
  assert.equal(button(render(), "清空断点").props.disabled, true)
  await settle()
  assert.deepEqual(calls, ["占用", "损坏", "已暂停"])
  const tree = JSON.stringify(render())
  assert.match(tree, /已清空 2 个断点。1 个断点未能删除/)
  assert.match(tree, /列表刷新失败/)
  assert.match(tree, /占用.zip/)
  assert.match(tree, /运行中.zip/)
  assert.doesNotMatch(tree, /损坏.zip|已暂停.zip/)
  harness.hide()
})

test("分卷摘要说明所选卷和实际首卷，单卷保持简洁", () => {
  const { archiveSummary } = sourceHarness({}).load(
    "src/components/home/recovery-view-utils.ts"
  )
  const group = {
    fileName: "资料包.7z.001",
    format: "sevenZip",
    formatLabel: "7z",
    fileSize: 4096,
    volumeCount: 3,
  }
  const summary = archiveSummary(group, "中文目录/资料包.7z.002")
  assert.match(summary, /共 3 卷 · 已从 \.002 定位到首卷 \.001/)
  assert.match(
    archiveSummary(group, "中文目录/资料包.7Z.003 (1)"),
    /已从 \.003 定位到首卷 \.001/
  )
  assert.match(archiveSummary(group, group.fileName), /共 3 卷$/)
  assert.doesNotMatch(archiveSummary({ ...group, volumeCount: 1 }, null), /卷/)
})

test("解压收尾显示保存进度，成功后直接展示记录写入警告", () => {
  const utilities = sourceHarness({}).load(
    "src/components/home/recovery-view-utils.ts"
  )
  const harness = sourceHarness({
    "@/components/home/recovery-view-utils": utilities,
  })
  const { RecoveryTaskResult } = harness.load(
    "src/components/home/recovery-task-result.tsx"
  )
  const task = {
    phase: "savingRecord",
    running: true,
    success: false,
    completed: false,
    archivePath: "外层归档.zip",
    recursiveDepth: 1,
    rootExtractionCompleted: true,
    outputDirectory: "输出目录",
    elapsedMs: 2000,
    events: [],
  }
  const saving = harness.render(RecoveryTaskResult, { task })
  assert.equal(
    find(saving, (node) => node.props?.["aria-label"] === "恢复进度").props
      .value,
    99
  )
  assert.ok(find(saving, (node) => node.props?.children === "保存记录"))
  const saveWarning = "任务记录保存失败，请保留当前结果。"
  const done = harness.render(RecoveryTaskResult, {
    task: {
      ...task,
      phase: "completed",
      running: false,
      success: true,
      completed: true,
      saveWarning,
    },
  })
  assert.ok(
    find(
      done,
      (node) =>
        node.props?.role === "alert" && node.props.children === saveWarning
    )
  )
})

test("后台设置等待实际保存，失败保留旧值且隐藏后停止轮询", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout"] })
  const pending = deferred()
  let calls = 0
  let polls = 0
  const harness = sourceHarness({
    "@/lib/settings": {
      getSettings: async () => ({
        background: { lowLoad: false, preventSleep: false },
      }),
      getBackgroundStatus: async () => {
        polls += 1
        return { supported: true, activeTasks: 0, sleepRequestActive: false }
      },
      updateSettings: async ({ value }) => {
        calls += 1
        await pending.promise
        if (calls === 1) throw new Error("设置保存失败")
        return { background: value }
      },
    },
  })
  t.after(() => harness.hide())
  const { BackgroundSettings } = harness.load(
    "src/components/home/background-settings.tsx"
  )
  const render = () => harness.render(BackgroundSettings, {})
  const mode = () => find(render(), (node) => node.type === "ToggleGroup")
  assert.equal(mode().props.disabled, true)
  await settle()
  assert.equal(mode().props.disabled, false)
  mode().props.onValueChange(["low"])
  mode().props.onValueChange(["low"])
  assert.equal(calls, 1)
  assert.deepEqual(mode().props.value, ["standard"])
  assert.equal(mode().props.disabled, true)
  pending.resolve()
  await settle()
  assert.deepEqual(mode().props.value, ["standard"])
  assert.ok(find(render(), (node) => node.props?.role === "alert"))
  mode().props.onValueChange(["low"])
  await settle()
  assert.deepEqual(mode().props.value, ["low"])
  harness.hide()
  const previous = polls
  t.mock.timers.tick(5000)
  await settle()
  assert.equal(polls, previous)
})

test("字典导入会话覆盖编码预检和所有批次，失败或取消均释放会话", async () => {
  const previousWindow = globalThis.window
  globalThis.window = { __TAURI_INTERNALS__: {} }
  try {
    for (const scenario of [
      "success",
      "cancel",
      "invalid",
      "failure",
      "paste",
    ]) {
      const calls = []
      let active = false
      const controller = new AbortController()
      const harness = sourceHarness({
        "@tauri-apps/api/core": {
          invoke: async (command, args) => {
            calls.push(command)
            if (command === "dictionary_import_begin") {
              assert.equal(active, false)
              active = true
              return "import-session"
            }
            assert.equal(active, true)
            if (command === "dictionary_import_finish") {
              assert.equal(args.id, "import-session")
              active = false
              return
            }
            assert.equal(command, "dictionary_add")
            assert.equal(args.importId, "import-session")
            if (scenario === "failure") throw new Error("写入失败")
            return {
              submittedCount: args.candidates.length,
              addedCount: args.candidates.length,
              duplicateCount: 0,
              invalidCount: 0,
            }
          },
        },
      })
      const dictionary = harness.load("src/lib/dictionary.ts")
      const rows = Array.from({ length: 5000 }, (_, i) => `candidate-${i}`)
      const run =
        scenario === "paste"
          ? dictionary.addDictionaryCandidates(rows)
          : dictionary.importDictionaryFile(
              new File(
                [
                  scenario === "invalid"
                    ? new Uint8Array([0xff, 0xfe, 0x61])
                    : rows.join("\n"),
                ],
                "测试字典.txt"
              ),
              {
                signal: controller.signal,
                onProgress(progress) {
                  assert.equal(
                    active,
                    true,
                    "preflight must already own a native session"
                  )
                  if (scenario === "cancel" && progress.phase === "validating")
                    controller.abort()
                },
              }
            )
      if (["success", "paste"].includes(scenario)) {
        assert.equal((await run).addedCount, 5000)
        assert.equal(
          calls.filter((call) => call === "dictionary_add").length,
          2
        )
      } else await assert.rejects(run)
      assert.equal(calls[0], "dictionary_import_begin")
      assert.equal(calls.at(-1), "dictionary_import_finish")
      assert.equal(
        calls.filter((call) => call === "dictionary_import_begin").length,
        1
      )
      assert.equal(dictionary.isDictionaryImportRunning(), false)
      assert.equal(active, false)
    }
  } finally {
    globalThis.window = previousWindow
  }
})

test("文件夹选择不重放不可用的历史路径，文件选择仍记住父目录", async () => {
  const previousWindow = globalThis.window
  const reads = []
  const writes = []
  const calls = []
  globalThis.window = {
    localStorage: {
      getItem(key) {
        reads.push(key)
        return "\\\\offline-server\\share"
      },
      setItem(key, value) {
        writes.push([key, value])
      },
    },
  }
  let selected = "C:\\archives"
  const harness = sourceHarness({
    "@tauri-apps/plugin-dialog": {
      open: async (options) => {
        calls.push(options)
        return selected
      },
    },
  })
  try {
    const { openRememberingDirectory } = harness.load("src/lib/file-dialog.ts")
    for (const location of [
      "compression-folder",
      "compression-output",
      "extract-output",
    ]) {
      const options = { directory: true, multiple: false, title: location }
      assert.equal(await openRememberingDirectory(location, options), selected)
      assert.deepEqual(calls.at(-1), options)
    }
    assert.deepEqual(reads, [])
    assert.deepEqual(writes, [])
    selected = null
    assert.equal(
      await openRememberingDirectory("compression-folder", { directory: true }),
      null
    )
    selected = "C:\\archives\\sample.zip"
    await openRememberingDirectory("extract-source", { directory: false })
    assert.equal(writes.at(-1)[1], "C:\\archives\\")
    await openRememberingDirectory("extract-source", { directory: false })
    assert.equal(calls.at(-1).defaultPath, "C:\\archives\\")
  } finally {
    globalThis.window = previousWindow
  }
})

function find(node, predicate) {
  if (!node || typeof node !== "object") return null
  if (predicate(node)) return node
  for (const value of Object.values(node.props ?? node)) {
    if (typeof value === "object") {
      const found = find(value, predicate)
      if (found) return found
    }
  }
  return null
}
const button = (tree, text) =>
  find(
    tree,
    (node) =>
      node.type === "Button" && [node.props.children].flat().includes(text)
  )

test("自动更新启动与定时检查不会自动安装，重复操作不会并发提交", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout", "setInterval"] })
  const calls = []
  const checking = deferred()
  let pending = false
  const harness = sourceHarness({
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@/lib/settings": {},
    "@tauri-apps/api/core": {
      invoke: async (command, args) => {
        calls.push([command, args])
        if (command === "app_update_status")
          return { phase: "idle", version: null }
        if (pending) await checking.promise
      },
    },
  })
  t.after(() => harness.hide())
  const Provider = harness.load(
    "src/components/update-provider.tsx"
  ).UpdateProvider
  harness.render(Provider)
  t.mock.timers.tick(0)
  await settle()
  assert.ok(
    calls.some(
      ([command, args]) =>
        command === "app_update_check" && args.reason === "startup"
    )
  )
  pending = true
  const context = harness.render(Provider).props.value
  const first = context.check()
  const second = context.download()
  await settle()
  assert.equal(
    calls.filter(([command]) => command === "app_update_download").length,
    0
  )
  checking.resolve()
  await Promise.all([first, second])
  pending = false
  t.mock.timers.tick(6 * 60 * 60 * 1000)
  await settle()
  assert.equal(
    calls.filter(
      ([command, args]) =>
        command === "app_update_check" && args.reason === "scheduled"
    ).length,
    1
  )
  assert.equal(
    calls.filter(([command]) => command === "app_update_install").length,
    0
  )
})

test("关闭自动更新后每次重启仍检查并提示新版本，不自动下载", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout", "setInterval"] })
  const checks = []
  for (let launch = 0; launch < 2; launch += 1) {
    const harness = sourceHarness({
      "@/lib/runtime": { isDesktopRuntime: () => true },
      "@/lib/settings": {},
      "@tauri-apps/api/core": {
        invoke: async (command, args) => {
          if (command === "app_update_status")
            return { phase: "available", version: "0.2.0", autoUpdate: false }
          checks.push([command, args])
        },
      },
    })
    const Provider = harness.load(
      "src/components/update-provider.tsx"
    ).UpdateProvider
    harness.render(Provider)
    t.mock.timers.tick(0)
    await settle()
    const tree = harness.render(Provider)
    assert.equal(harness.notifications.at(-1).type, "info")
    assert.match(harness.notifications.at(-1).message, /发现新版本 0.2.0/)
    assert.equal(
      find(tree, (node) => node.props?.role === "status"),
      null
    )
    const notificationCount = harness.notifications.length
    t.mock.timers.tick(5_000)
    await settle()
    harness.render(Provider)
    assert.equal(harness.notifications.length, notificationCount)
    harness.hide()
  }
  assert.deepEqual(checks, [
    ["app_update_started", undefined],
    ["app_update_check", { reason: "startup" }],
    ["app_update_started", undefined],
    ["app_update_check", { reason: "startup" }],
  ])
})

test("更新状态读取失败保留错误但不弹通知，轮询恢复后仍能提示新版本", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout", "setInterval"] })
  let failStatus = true
  const harness = sourceHarness({
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@/lib/settings": {},
    "@tauri-apps/api/core": {
      invoke: async (command) => {
        if (command !== "app_update_status") return
        if (failStatus) throw new Error("offline")
        return { phase: "available", version: "0.2.0", autoUpdate: false }
      },
    },
  })
  t.after(() => harness.hide())
  const Provider = harness.load(
    "src/components/update-provider.tsx"
  ).UpdateProvider
  harness.render(Provider)
  t.mock.timers.tick(0)
  await settle()
  harness.render(Provider)
  assert.match(harness.render(Provider).props.value.error, /offline/)
  assert.equal(harness.notifications.length, 0)
  t.mock.timers.tick(5_000)
  await settle()
  harness.render(Provider)
  assert.equal(harness.notifications.length, 0)
  failStatus = false
  t.mock.timers.tick(5_000)
  await settle()
  const tree = harness.render(Provider)
  assert.equal(tree.props.value.error, null)
  assert.equal(harness.notifications.length, 1)
  assert.match(harness.notifications[0].message, /发现新版本/)
})

test("自动更新偏好保存失败时不开始下载，安装失败保留已下载版本并允许重试", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout", "setInterval"] })
  const calls = []
  const previousDocument = globalThis.document
  globalThis.document = {
    documentElement: { classList: { contains: () => false } },
  }
  t.after(() => {
    globalThis.document = previousDocument
  })
  const ready = {
    phase: "ready",
    version: "0.2.0",
    autoUpdate: false,
    installBlocked: false,
  }
  const harness = sourceHarness({
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@/lib/settings": {
      updateSettings: async () => {
        throw new Error("disk full")
      },
    },
    "@tauri-apps/api/core": {
      invoke: async (command) => {
        calls.push(command)
        if (command === "app_update_status") return ready
        if (command === "app_update_install") throw new Error("task running")
      },
    },
  })
  t.after(() => harness.hide())
  const Provider = harness.load(
    "src/components/update-provider.tsx"
  ).UpdateProvider
  await harness.render(Provider).props.value.setAutomatic(true)
  assert.equal(calls.length, 0)
  const afterSave = harness.render(Provider).props.value
  assert.equal(afterSave.error, null)
  assert.equal(afterSave.savingAutomatic, false)
  assert.equal(afterSave.status.autoUpdate, false)
  assert.equal(harness.notifications.at(-1).type, "error")
  assert.match(
    harness.notifications.at(-1).message,
    /保存自动更新设置失败.*disk full/
  )
  t.mock.timers.tick(0)
  await settle()
  await harness.render(Provider).props.value.install()
  const context = harness.render(Provider).props.value
  assert.equal(context.status.phase, "ready")
  assert.equal(context.busy, false)
  assert.match(context.error, /task running/)
  await context.install()
  assert.equal(
    harness.notifications.filter(
      (notice) => notice.type === "error" && /task running/.test(notice.message)
    ).length,
    2
  )
  assert.equal(
    calls.filter((command) => command === "app_update_install").length,
    2
  )
})

test("恢复数据库后重建字典和历史视图，保留其他工作台状态", async (t) => {
  const previousWindow = globalThis.window
  globalThis.window = {
    matchMedia: () => ({ matches: true }),
    requestIdleCallback: () => 1,
    cancelIdleCallback: () => {},
  }
  const harness = sourceHarness({
    "@/components/update-provider": updateContextMock,
  })
  t.after(() => {
    harness.hide()
    globalThis.window = previousWindow
  })
  const Page = harness.load("src/app/page.tsx").default
  await harness.resolveImports()
  const view = (tree, name) => find(tree, (node) => node.type === name)
  let tree = harness.render(Page)
  for (const nav of ["dictionary", "history", "compress", "settings"]) {
    view(tree, "AppShell").props.onNavChange(nav)
    tree = harness.render(Page)
  }
  const dictionaryKey = view(tree, "DictionaryPage").key
  const historyKey = view(tree, "HistoryPage").key
  const draft = view(tree, "CompressPage").props.draft
  view(tree, "SettingsPage").props.onDatabaseRestored()
  tree = harness.render(Page)
  assert.notEqual(view(tree, "DictionaryPage").key, dictionaryKey)
  assert.notEqual(view(tree, "HistoryPage").key, historyKey)
  assert.equal(view(tree, "CompressPage").props.draft, draft)
})

test("批次接收全部拖入和粘贴路径，恢复启动期间拒绝并发操作", async (t) => {
  const previousWindow = globalThis.window
  const previousElement = globalThis.Element
  let paste
  globalThis.Element = class {}
  globalThis.window = {
    addEventListener: (name, callback) => {
      if (name === "paste") paste = callback
    },
    removeEventListener: () => {},
  }
  let drop
  let task = null
  let starts = 0
  const runningRef = { current: false }
  const setTask = (next) => {
    task = typeof next === "function" ? next(task) : next
    runningRef.current = Boolean(task?.running)
  }
  const starting = deferred()
  const archivePicker = deferred()
  const outputPicker = deferred()
  const analyzed = []
  const parts = ["001", "002", "003"].map((n) => "C:\\资料\\分卷.7z." + n)
  const imports = []
  let batchSelection
  const harness = sourceHarness({
    "@tauri-apps/api/core": {
      invoke: async (command, args) => {
        if (command === "recovery_queue_load")
          return { version: 1, enabled: false, items: [] }
        if (command === "archive_group_paths") {
          imports.push(args.paths)
          if (args.paths.every((path) => parts.includes(path))) {
            return [{ path: parts[0], volumePaths: parts }]
          }
          return args.paths.map((path) => ({ path, volumePaths: [path] }))
        }
        throw Error(command)
      },
    },
    "@tauri-apps/api/webview": {
      getCurrentWebview: () => ({
        onDragDropEvent: async (fn) => {
          drop = fn
          return () => {}
        },
      }),
    },
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@/lib/dictionary": {
      countDictionary: async () => 0,
    },
    "@/lib/recovery": {
      getRecoveryCapabilities: async () => ({ methods: [] }),
      pickArchivePath: () => archivePicker.promise,
      pickOutputDirectory: () => outputPicker.promise,
      pickArchivePaths: async () => {
        if (batchSelection) return batchSelection
        throw new Error("archive picker unavailable")
      },
      openOutputDirectory: async () => {
        throw new Error("directory unavailable")
      },
      analyzeArchive: async (path) => {
        analyzed.push(path)
        return { archivePath: path, suggestedOutputDirectory: path + ".out" }
      },
      startRecovery: () => {
        starts += 1
        return starts === 1
          ? starting.promise
          : Promise.reject(new Error("synthetic failure"))
      },
    },
    "@/lib/settings": { getSettings: async () => ({}) },
    "@/lib/sensitive-clipboard": {},
    "@/hooks/use-desktop-task": {
      useDesktopTask: () => ({
        task,
        running: runningRef.current,
        runningRef,
        setTask,
      }),
    },
  })
  t.after(() => {
    harness.hide()
    globalThis.window = previousWindow
    globalThis.Element = previousElement
  })
  const { ExtractPage } = harness.load("src/components/home/extract-page.tsx")
  const props = { onOpenEngineSettings: () => {} }
  harness.render(ExtractPage, props)
  await settle()
  const { recoveryQueue } = harness.load("src/lib/recovery-queue-session.ts")
  drop({
    payload: { type: "drop", paths: ["C:\\batch-a.zip", "C:\\batch-b.zip"] },
  })
  await settle()
  assert.equal(recoveryQueue.getSnapshot().items.length, 2)
  assert.equal(analyzed.length, 0)
  recoveryQueue.clear()
  paste({
    target: null,
    clipboardData: {
      getData: () => '"C:\\batch-a.zip"\r\nC:\\batch-b.zip\r\nC:/batch-a.zip',
    },
    preventDefault: () => {},
  })
  await settle()
  assert.equal(recoveryQueue.getSnapshot().items.length, 2)
  assert.deepEqual(imports[1], ["C:\\batch-a.zip", "C:\\batch-b.zip"])
  recoveryQueue.clear()
  drop({ payload: { type: "drop", paths: [...parts].reverse() } })
  await settle()
  const [group] = recoveryQueue.getSnapshot().items
  assert.equal(recoveryQueue.getSnapshot().items.length, 1)
  assert.equal(group.path, parts[0])
  assert.equal(group.volumeCount, 3)
  assert.match(
    harness.notifications.at(-1).message,
    /3 个分卷已合并为 1 个任务/
  )
  paste({
    target: null,
    clipboardData: { getData: () => parts.slice(1).join("\r\n") },
    preventDefault: () => {},
  })
  await settle()
  assert.deepEqual(recoveryQueue.getSnapshot().items, [group])
  assert.match(harness.notifications.at(-1).message, /已在队列/)
  batchSelection = [parts[1]]
  await harness.render(ExtractPage, props).props.handlePickBatch()
  batchSelection = null
  assert.deepEqual(imports.slice(2), [
    [...parts].reverse(),
    parts.slice(1),
    [parts[1]],
  ])
  assert.deepEqual(recoveryQueue.getSnapshot().items, [group])
  assert.equal(analyzed.length, 0)
  recoveryQueue.clear()
  drop({ payload: { type: "drop", paths: ["C:\\A.7z"] } })
  await settle()
  let view = harness.render(ExtractPage, props)
  const oldArchive = view.props.handlePickArchive()
  const oldOutput = view.props.handlePickOutputDir()
  const launch = view.props.handleStart()
  await view.props.handleStart()
  drop({ payload: { type: "drop", paths: ["C:\\B.7z"] } })
  paste({
    target: null,
    clipboardData: { getData: () => "C:\\C.7z" },
    preventDefault: () => {},
  })
  await settle()
  view = harness.render(ExtractPage, props)
  assert.equal(view.props.busy, true)
  assert.deepEqual(analyzed, ["C:\\A.7z"])
  assert.equal(starts, 1)
  starting.resolve({ taskId: "A", archivePath: "C:\\A.7z", running: true })
  await launch
  view = harness.render(ExtractPage, props)
  assert.equal(view.props.analysis.archivePath, view.props.task.archivePath)
  setTask({ ...task, running: false })
  archivePicker.resolve("C:\\stale.7z")
  outputPicker.resolve("C:\\stale-output")
  await Promise.all([oldArchive, oldOutput])
  view = harness.render(ExtractPage, props)
  assert.equal(view.props.analysis.archivePath, "C:\\A.7z")
  assert.equal(view.props.outputDir, null)
  await view.props.handleStart()
  view = harness.render(ExtractPage, props)
  assert.equal(view.props.busy, false)
  assert.match(view.props.error, /synthetic failure/)
  drop({ payload: { type: "drop", paths: ["C:\\D.7z"] } })
  await settle()
  assert.equal(
    harness.render(ExtractPage, props).props.analysis.archivePath,
    "C:\\D.7z"
  )
  view = harness.render(ExtractPage, props)
  await view.props.handlePickBatch()
  assert.deepEqual(harness.notifications.at(-1), {
    type: "error",
    message: "archive picker unavailable",
  })
  view.props.onOpenDirectory("C:\\output")
  await settle()
  assert.deepEqual(harness.notifications.at(-1), {
    type: "error",
    message: "directory unavailable",
  })
  assert.equal(harness.render(ExtractPage, props).props.error, null)
})

test("数据库恢复必须先预览确认，并阻止不可解密密码的恢复", async () => {
  for (const unreadablePasswordCount of [0, 1]) {
    const calls = []
    let refreshed = false
    const harness = sourceHarness({
      "@tauri-apps/plugin-dialog": {
        open: async () => "C:\\synthetic-backup.db",
      },
      "@tauri-apps/api/core": {
        invoke: async (command, payload) => {
          calls.push(command)
          if (command === "database_restore_preview")
            return {
              token: "verified-snapshot",
              candidateCount: 10,
              historyCount: 2,
              passwordCount: 1,
              unreadablePasswordCount,
            }
          assert.equal(command, "database_restore_apply")
          assert.equal(payload.token, "verified-snapshot")
          return { safetyBackupPath: "C:\\safety.db" }
        },
      },
      "@/lib/runtime": { isDesktopRuntime: () => true },
      "@/lib/dictionary": {
        isDictionaryImportRunning: () => false,
      },
      "@/lib/recovery-queue-session": {
        recoveryQueue: { getSnapshot: () => ({ running: false }) },
      },
      "@/lib/logging": {},
    })
    const { DatabaseRestorePanel } = harness.load(
      "src/components/home/database-restore-panel.tsx"
    )
    const render = () =>
      harness.render(DatabaseRestorePanel, {
        onRestored: () => {
          refreshed = true
        },
      })
    button(render(), "从备份恢复").props.onClick()
    await settle()
    const confirm = find(render(), (node) => node.type === "AlertDialogAction")
    assert.deepEqual(calls, ["database_restore_preview"])
    assert.equal(confirm.props.disabled, unreadablePasswordCount > 0)
    if (unreadablePasswordCount === 0) {
      confirm.props.onClick()
      await settle()
      assert.equal(refreshed, true)
      assert.deepEqual(calls, [
        "database_restore_preview",
        "database_restore_apply",
      ])
      assert.ok(find(render(), (node) => node.props?.role === "status"))
    }
    harness.hide()
  }
})

test("扫描上限和解密方式提交单项更新，校验和保存失败保留编辑", async (t) => {
  const saved = {
    recovery: { computeMode: "cpuOnly" },
  }
  const updates = []
  let rejectSave = false
  const harness = sourceHarness({
    "@/lib/recovery": {
      getRecoveryCapabilities: async () => ({ methods: [] }),
      refreshRecoveryCapabilities: async () => ({ methods: [] }),
    },
    "@/lib/settings": {
      DEFAULT_SCAN_MAX_FILES_PER_DIRECTORY: 10,
      MAX_SCAN_MAX_FILES_PER_DIRECTORY: 0xffffffff,
      getFullEngineBundleStatus: async () => ({}),
      getHashcatStatus: async () => ({}),
      getJohnPerlStatus: async () => ({}),
      getSettings: async () => structuredClone(saved),
      updateSettings: async (update) => {
        updates.push(structuredClone(update))
        if (rejectSave) throw new Error("disk unavailable")
        const field =
          update.kind === "recoveryComputeMode"
            ? "computeMode"
            : "scanMaxFilesPerDirectory"
        saved.recovery[field] = update.value
        return structuredClone(saved)
      },
    },
  })
  t.after(() => harness.hide())
  const { EngineSettingsPanel } = harness.load(
    "src/components/home/engine-settings-panel.tsx"
  )
  const recoveryCard = () =>
    find(
      harness.render(EngineSettingsPanel),
      (node) => node.type === "DefaultRecoveryCard"
    ).props
  const card = () =>
    find(
      harness.render(EngineSettingsPanel),
      (node) => node.type === "ExtractionBehaviorSettings"
    ).props
  card()
  await new Promise((resolve) => setTimeout(resolve, 0))
  await settle()
  assert.equal(card().scanLimitValue, "10")
  for (const invalid of ["", "-1", "1.5", "4294967296"]) {
    card().onScanLimitChange(invalid)
    card().onSaveScanLimit()
    await settle()
    assert.equal(recoveryCard().messageError, true)
    assert.equal(updates.length, 0)
  }
  card().onScanLimitChange("0")
  card().onSaveScanLimit()
  await settle()
  assert.deepEqual(updates, [{ kind: "scanMaxFilesPerDirectory", value: 0 }])
  recoveryCard().onChange("gpuPreferred")
  await settle()
  assert.deepEqual(updates, [
    { kind: "scanMaxFilesPerDirectory", value: 0 },
    { kind: "recoveryComputeMode", value: "gpuPreferred" },
  ])
  rejectSave = true
  card().onScanLimitChange("25")
  card().onSaveScanLimit()
  await settle()
  assert.equal(updates.length, 3)
  assert.deepEqual(updates[2], { kind: "scanMaxFilesPerDirectory", value: 25 })
  assert.equal(card().scanLimitValue, "25")
  assert.equal(recoveryCard().messageError, true)
  assert.equal(card().message, null)
  assert.equal(harness.notifications.at(-1).type, "error")
  assert.match(harness.notifications.at(-1).message, /disk unavailable/)
  rejectSave = false
  card().onSaveScanLimit()
  await settle()
  assert.equal(updates.length, 4)
  assert.deepEqual(updates[3], { kind: "scanMaxFilesPerDirectory", value: 25 })
  assert.equal(recoveryCard().messageError, false)
  assert.equal(card().scanLimitValue, "25")
})

test("保存 John / Perl 后刷新界面和共享能力缓存", async (t) => {
  let available = false
  let probes = 0
  const john = () => ({
    ready: available,
    johnCpuReady: available,
    johnToolsDirectory: "C:\\John",
    perlPath: "C:\\Perl\\perl.exe",
  })
  const harness = sourceHarness({
    "@tauri-apps/api/core": {
      invoke: async (command) => {
        assert.equal(command, "recovery_capabilities")
        probes += 1
        return { cpuAvailable: available, gpuAvailable: false, methods: [] }
      },
    },
    "@tauri-apps/plugin-dialog": {},
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@/lib/settings": {
      getFullEngineBundleStatus: async () => ({}),
      getHashcatStatus: async () => ({}),
      getJohnPerlStatus: async () => john(),
      getSettings: async () => ({}),
      setJohnPerl: async () => {
        available = !available
        return john()
      },
    },
  })
  t.after(() => harness.hide())
  const { EngineSettingsPanel } = harness.load(
    "src/components/home/engine-settings-panel.tsx"
  )
  const recovery = harness.load("src/lib/recovery.ts")
  harness.render(EngineSettingsPanel)
  await new Promise((resolve) => setTimeout(resolve, 0))
  await settle()
  assert.equal((await recovery.getRecoveryCapabilities()).cpuAvailable, false)
  for (const expected of [true, false]) {
    find(
      harness.render(EngineSettingsPanel),
      (node) => node.type === "JohnPerlCard"
    ).props.onSave()
    await settle()
    await settle()
    const tree = harness.render(EngineSettingsPanel)
    assert.equal(
      find(tree, (node) => node.type === "JohnPerlCard").props.status.ready,
      expected
    )
    assert.equal(
      find(tree, (node) => node.type === "DefaultRecoveryCard").props
        .capabilities.cpuAvailable,
      expected
    )
    assert.equal(
      (await recovery.getRecoveryCapabilities()).cpuAvailable,
      expected
    )
  }
  assert.equal(probes, 3)
})

test("AI 准备阶段锁住实际输入、拖放和异步文件选择结果", async () => {
  const ai = deferred()
  const files = deferred()
  const output = deferred()
  let drop
  let submitted
  let namingArguments
  let credentialSaves = 0
  let task = null
  const runningRef = { current: false }
  const harness = sourceHarness({
    "@tauri-apps/api/webview": {
      getCurrentWebview: () => ({
        onDragDropEvent: async (listener) => {
          drop = listener
          return () => {}
        },
      }),
    },
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@/lib/ai": {
      listAiProfiles: async () => ({
        profiles: [{ id: "local", name: "local" }],
        activeProfileId: "local",
      }),
      generateAiArchiveName: (...args) => {
        namingArguments = args
        return ai.promise
      },
      previewAiArchiveReference: async () =>
        ["first", "second"].map((name) => ({
          fileName: `${name}.txt`,
          sourcePath: `C:\\${name}.txt`,
          content: name,
          truncated: false,
        })),
    },
    "@/lib/compression": {
      getPermanentCompressionPasswordStatus: async () => ({
        hasPassword: false,
      }),
      pickCompressionFiles: () => files.promise,
      pickCompressionOutputDirectory: () => output.promise,
      savePermanentCompressionPassword: async () => {
        credentialSaves += 1
      },
      startCompression: async (request) => {
        submitted = request
        return { taskId: "test", running: true }
      },
    },
    "@/lib/settings": {
      getSettings: async () => ({}),
      updateSettings: async () => ({}),
    },
    "@/hooks/use-desktop-task": {
      useDesktopTask: () => ({
        task,
        running: runningRef.current,
        runningRef,
        setTask: (next) => {
          task = next
          runningRef.current = next.running
        },
      }),
    },
  })
  const { CompressPage } = harness.load("src/components/home/compress-page.tsx")
  let draft = {
    ...harness.load("src/lib/compression-draft.ts").createCompressionDraft(),
    sources: ["C:\\first.txt", "C:\\second.txt"],
    baseName: "original",
    useAiRename: true,
    useAiFileReference: true,
    aiReferenceExtensions: "txt, md, custom",
  }
  const props = () => ({
    draft,
    onDraftChange: (next) => {
      draft = typeof next === "function" ? next(draft) : next
    },
    onOpenAiSettings: () => {},
  })
  harness.render(CompressPage, props())
  await settle()
  const loading = harness.render(CompressPage, props())
  await loading.props.handleStart()
  assert.equal(
    namingArguments,
    undefined,
    "Wait for the reference list before naming"
  )
  await settle()
  const allSelected = harness.render(CompressPage, props())
  allSelected.props.referencePreview.setSelected("C:\\second.txt", false)
  const ready = harness.render(CompressPage, props())
  const picked = ready.props.handlePickFiles()
  const pickedOutput = ready.props.handlePickOutput()
  const operation = ready.props.handleStart()
  await ready.props.handleStart() // The synchronous lock also rejects double starts.
  const waiting = harness.render(CompressPage, props())
  const view = waiting.type(waiting.props)
  for (const id of [
    "archive-name",
    "compression-password",
    "compress-ai-rename",
    "compress-ai-file-reference",
    "compress-ai-reference-extensions",
  ]) {
    assert.equal(
      find(view, (node) => node.props?.id === id).props.disabled,
      true,
      id
    )
  }
  assert.equal(
    find(view, (node) => node.type === "Select" && node.props.value === "5")
      .props.disabled,
    true
  )
  const suffixes = find(
    view,
    (node) => node.props?.["aria-label"] === "选择参考文件后缀"
  )
  assert.equal(suffixes.props.disabled, true)
  assert.equal(suffixes.props.multiple, true)
  assert.deepEqual(suffixes.props.value, ["txt", "md", "custom"])
  waiting.props.updateDraft("password", "unexpected")
  waiting.props.updateDraft("aiReferenceExtensions", "unexpected")
  waiting.props.onRemoveSource(0)
  waiting.props.referencePreview.setSelected("C:\\first.txt", false)
  assert.deepEqual(
    harness.render(CompressPage, props()).props.referencePreview.selectedPaths,
    ["C:\\first.txt"]
  )
  await waiting.props.handleSavePermanentPassword()
  drop({ payload: { type: "drop", paths: ["C:\\dropped.txt"] } })
  files.resolve(["C:\\picked.txt"])
  await picked
  assert.equal(draft.password, "")
  assert.equal(draft.aiReferenceExtensions, "txt, md, custom")
  assert.deepEqual(namingArguments, [
    "original",
    "local",
    undefined,
    {
      sources: ["C:\\first.txt", "C:\\second.txt"],
      extensions: "txt, md, custom",
      selectedPaths: ["C:\\first.txt"],
    },
  ])
  assert.equal(draft.sources.length, 2)
  assert.equal(credentialSaves, 0)
  ai.resolve("AI_name")
  await operation
  assert.equal(submitted.sources.length, 2)
  assert.equal(submitted.password, undefined)
  assert.equal(draft.baseName, "AI_name")
  // A picker opened before the task must not apply even after that task ends.
  runningRef.current = false
  output.resolve("C:\\late-output")
  await pickedOutput
  assert.equal(draft.outputDirectory, null)
  harness.hide()
})

test("参考文件预览跟随来源和后缀变化，忽略迟到结果，支持刷新与关闭", async () => {
  const first = deferred()
  const second = deferred()
  const calls = []
  const file = (name) => ({
    fileName: name,
    sourcePath: `C:/${name}`,
    content: name,
    truncated: false,
  })
  const harness = sourceHarness({
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@/lib/ai": {
      previewAiArchiveReference: (request) => {
        calls.push(request)
        if (calls.length === 1) return first.promise
        if (calls.length === 2) return second.promise
        if (calls.length === 3) return Promise.reject(new Error("读取失败"))
        return Promise.resolve([file("refreshed.md")])
      },
    },
  })
  const { useAiReferencePreview } = harness.load(
    "src/hooks/use-ai-reference-preview.ts"
  )
  let sources = ["C:/first"]
  let extensions = "txt"
  let enabled = true
  const Component = () => useAiReferencePreview(sources, extensions, enabled)
  let preview = harness.render(Component)
  assert.equal(preview.loading, true)
  sources = ["C:/second"]
  preview = harness.render(Component)
  first.resolve([file("stale.txt")])
  await settle()
  preview = harness.render(Component)
  assert.deepEqual(preview.files, [])
  assert.equal(preview.loading, true)
  second.resolve([file("current.txt")])
  await settle()
  preview = harness.render(Component)
  assert.deepEqual(preview.files, [file("current.txt")])
  extensions = "md"
  preview = harness.render(Component)
  assert.deepEqual(preview.files, [])
  await settle()
  preview = harness.render(Component)
  assert.equal(preview.error, "读取失败")
  preview.refresh()
  harness.render(Component)
  await settle()
  preview = harness.render(Component)
  assert.equal(preview.error, null)
  assert.deepEqual(preview.files, [file("refreshed.md")])
  assert.deepEqual(calls.at(-1), { sources: ["C:/second"], extensions: "md" })
  enabled = false
  preview = harness.render(Component)
  await settle()
  assert.deepEqual(preview.files, [])
  assert.equal(calls.length, 4)
  sources = []
  enabled = true
  harness.render(Component)
  await settle()
  assert.equal(calls.length, 4)
  harness.hide()
})

test("参考文件默认全选，按路径区分重名文件，刷新和切换页面保留取消选择", async () => {
  const files = ["C:/one/README.md", "C:/two/README.md"].map((sourcePath) => ({
    fileName: "README.md",
    sourcePath,
    content: sourcePath,
    truncated: false,
  }))
  let calls = 0
  let locked = false
  let extensions = "md"
  const harness = sourceHarness({
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@/lib/ai": {
      previewAiArchiveReference: async () => {
        calls += 1
        return files
      },
    },
  })
  const { useAiReferencePreview } = harness.load(
    "src/hooks/use-ai-reference-preview.ts"
  )
  const Component = () =>
    useAiReferencePreview(["C:/"], extensions, true, () => locked)
  harness.render(Component)
  await settle()
  let preview = harness.render(Component)
  assert.deepEqual(
    preview.selectedPaths,
    files.map((file) => file.sourcePath)
  )
  preview.setSelected(files[0].sourcePath, false)
  preview = harness.render(Component)
  assert.deepEqual(preview.selectedPaths, [files[1].sourcePath])
  assert.equal(calls, 1, "Changing checkboxes must not reread files")
  preview.refresh()
  harness.render(Component)
  await settle()
  preview = harness.render(Component)
  assert.deepEqual(preview.selectedPaths, [files[1].sourcePath])
  extensions = "md, txt"
  harness.render(Component)
  await settle()
  preview = harness.render(Component)
  assert.deepEqual(preview.selectedPaths, [files[1].sourcePath])
  harness.hide()
  harness.render(Component)
  await settle()
  preview = harness.render(Component)
  assert.deepEqual(preview.selectedPaths, [files[1].sourcePath])
  locked = true
  preview.setSelected(files[1].sourcePath, false)
  preview.refresh()
  preview = harness.render(Component)
  assert.deepEqual(preview.selectedPaths, [files[1].sourcePath])
  assert.equal(calls, 4)
  locked = false
  preview.setSelected("C:/outside.md", true)
  preview.setSelected(files[1].sourcePath, false)
  preview = harness.render(Component)
  assert.deepEqual(preview.selectedPaths, [])
  preview.setSelected(files[0].sourcePath, true)
  preview = harness.render(Component)
  assert.deepEqual(preview.selectedPaths, [files[0].sourcePath])
  harness.hide()
})

test("后缀标签先读取再编辑，连续修改顺序保存且重新显示不会回写旧设置", async () => {
  const load = deferred()
  const firstWrite = deferred()
  const saved = []
  let loads = 0
  let locked = false
  const harness = sourceHarness({
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@/lib/settings": {
      getSettings: () => {
        loads += 1
        return load.promise
      },
      updateSettings: (update) => {
        saved.push(update)
        return saved.length === 1 ? firstWrite.promise : Promise.resolve({})
      },
    },
  })
  let draft = harness
    .load("src/lib/compression-draft.ts")
    .createCompressionDraft()
  const onDraftChange = (next) => {
    draft = typeof next === "function" ? next(draft) : next
  }
  const isLocked = () => locked
  const { useCompressionNamingPreferences } = harness.load(
    "src/hooks/use-compression-naming-preferences.ts"
  )
  const Component = () =>
    useCompressionNamingPreferences(draft, onDraftChange, isLocked)
  let controller = harness.render(Component)
  assert.equal(controller.ready, false)
  controller.change(["json"], ["ignored"])
  assert.deepEqual(draft.aiCustomReferenceExtensions, [])
  load.resolve({
    compressionNaming: {
      useAiRename: true,
      useAiFileReference: true,
      selectedExtensions: ["md", "custom"],
      customExtensions: ["custom", "unselected"],
    },
  })
  await settle()
  controller = harness.render(Component)
  assert.equal(controller.ready, true)
  assert.equal(draft.useAiRename, true)
  assert.equal(draft.useAiFileReference, true)
  assert.equal(draft.aiReferenceExtensions, "md, custom")
  assert.deepEqual(draft.aiCustomReferenceExtensions, ["custom", "unselected"])
  assert.equal(saved.length, 0)
  controller.change(["md"], ["unselected"])
  await settle()
  controller.change([], ["unselected"])
  await settle()
  assert.equal(saved.length, 1)
  firstWrite.resolve({})
  await settle()
  assert.deepEqual(
    saved.map((update) => update.value),
    [
      {
        useAiRename: true,
        useAiFileReference: true,
        selectedExtensions: ["md"],
        customExtensions: ["unselected"],
      },
      {
        useAiRename: true,
        useAiFileReference: true,
        selectedExtensions: [],
        customExtensions: ["unselected"],
      },
    ]
  )
  assert.ok(saved.every((update) => update.kind === "compressionNaming"))
  controller.setEnabled("useAiRename", false)
  assert.equal(draft.useAiRename, false)
  assert.equal(draft.useAiFileReference, true)
  controller.setEnabled("useAiFileReference", false)
  await settle()
  assert.equal(draft.useAiFileReference, false)
  assert.deepEqual(saved.at(-1).value, {
    useAiRename: false,
    useAiFileReference: false,
    selectedExtensions: [],
    customExtensions: ["unselected"],
  })
  locked = true
  controller.change(["txt"], [])
  controller.setEnabled("useAiRename", true)
  assert.equal(draft.useAiRename, false)
  assert.equal(draft.aiReferenceExtensions, "")
  harness.hide()
  harness.render(Component)
  await settle()
  assert.equal(loads, 1)
  assert.equal(saved.length, 4)
})

test("后缀标签读取失败不覆盖保存内容，读取与保存失败都可重试", async () => {
  let failLoad = true
  let failSave = true
  let writes = 0
  const harness = sourceHarness({
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@/lib/settings": {
      getSettings: async () => {
        if (failLoad) throw new Error("unreadable")
        return {
          compressionNaming: {
            selectedExtensions: [],
            customExtensions: ["rst"],
          },
        }
      },
      updateSettings: async () => {
        writes += 1
        if (failSave) throw new Error("unwritable")
        return {}
      },
    },
  })
  let draft = harness
    .load("src/lib/compression-draft.ts")
    .createCompressionDraft()
  const onDraftChange = (next) => {
    draft = typeof next === "function" ? next(draft) : next
  }
  const isLocked = () => false
  const { useCompressionNamingPreferences } = harness.load(
    "src/hooks/use-compression-naming-preferences.ts"
  )
  const Component = () =>
    useCompressionNamingPreferences(draft, onDraftChange, isLocked)
  harness.render(Component)
  await settle()
  let controller = harness.render(Component)
  assert.equal(controller.ready, false)
  assert.match(controller.error, /无法读取/)
  controller.change(["txt"], [])
  controller.setEnabled("useAiRename", true)
  assert.equal(draft.useAiRename, false)
  assert.equal(writes, 0)
  failLoad = false
  controller.retry()
  harness.render(Component)
  await settle()
  controller = harness.render(Component)
  assert.equal(controller.ready, true)
  assert.equal(draft.aiReferenceExtensions, "")
  assert.deepEqual(draft.aiCustomReferenceExtensions, ["rst"])
  assert.equal(draft.useAiRename, false)
  assert.equal(draft.useAiFileReference, false)
  controller.change(["rst"], ["rst"])
  await settle()
  controller = harness.render(Component)
  assert.match(controller.error, /保存失败/)
  assert.equal(draft.aiReferenceExtensions, "rst")
  failSave = false
  controller.retry()
  await settle()
  controller = harness.render(Component)
  assert.equal(controller.error, null)
  assert.equal(writes, 2)
})

test("返回压缩页保留永久密码选择，凭据删除后取消使用", async (t) => {
  let hasPassword = true
  const starts = []
  const harness = sourceHarness({
    "@/lib/runtime": { isDesktopRuntime: () => false },
    "@/lib/ai": { listAiProfiles: async () => ({ profiles: [] }) },
    "@/lib/compression": {
      getPermanentCompressionPasswordStatus: async () => ({ hasPassword }),
      startCompression: async (request) => {
        starts.push(request)
        return { running: false }
      },
    },
    "@/hooks/use-desktop-task": {
      useDesktopTask: () => ({
        task: null,
        running: false,
        runningRef: { current: false },
        setTask: () => {},
      }),
    },
  })
  t.after(() => harness.hide())
  const { CompressPage } = harness.load("src/components/home/compress-page.tsx")
  const draft = {
    ...harness.load("src/lib/compression-draft.ts").createCompressionDraft(),
    sources: ["C:\\fixture.txt"],
    baseName: "fixture",
  }
  const render = () =>
    harness.render(CompressPage, {
      draft,
      onDraftChange: () => {},
      onOpenAiSettings: () => {},
    })
  render()
  await settle()
  assert.equal(render().props.usePermanentPassword, true)
  render().props.setUsePermanentPassword(false)
  harness.hide()
  render()
  await settle()
  assert.equal(render().props.usePermanentPassword, false)
  await render().props.handleStart()
  assert.equal(starts[0].usePermanentPassword, false)
  render().props.setUsePermanentPassword(true)
  hasPassword = false
  harness.hide()
  render()
  await settle()
  assert.equal(render().props.usePermanentPassword, false)
})

test("新密码未确认时阻止压缩与永久保存，确认时保留空格", async (t) => {
  const starts = []
  const saves = []
  const harness = sourceHarness({
    "@/lib/runtime": { isDesktopRuntime: () => false },
    "@/lib/ai": { listAiProfiles: async () => ({ profiles: [] }) },
    "@/lib/compression": {
      getPermanentCompressionPasswordStatus: async () => ({
        hasPassword: true,
      }),
      startCompression: async (request) => {
        starts.push(request)
        return { running: false }
      },
      savePermanentCompressionPassword: async (password) => {
        saves.push(password)
        return { hasPassword: true }
      },
    },
    "@/hooks/use-desktop-task": {
      useDesktopTask: () => ({
        task: null,
        running: false,
        runningRef: { current: false },
        setTask: () => {},
      }),
    },
  })
  t.after(() => harness.hide())
  const { CompressPage } = harness.load("src/components/home/compress-page.tsx")
  let draft = {
    ...harness.load("src/lib/compression-draft.ts").createCompressionDraft(),
    sources: ["C:\\fixture.txt"],
    baseName: "fixture",
    password: " secret ",
  }
  const render = () =>
    harness.render(CompressPage, {
      draft,
      onDraftChange: (next) => {
        draft = typeof next === "function" ? next(draft) : next
      },
      onOpenAiSettings: () => {},
    })
  render()
  await settle()
  for (const confirmation of ["", "secret"]) {
    draft = { ...draft, passwordConfirmation: confirmation }
    let view = render()
    await view.props.handleStart()
    await view.props.handleSavePermanentPassword()
    view = render()
    assert.match(view.props.passwordError, /不一致/)
    const input = find(
      view.type(view.props),
      (node) => node.props?.id === "compression-password-confirmation"
    )
    assert.equal(input.props["aria-invalid"], true)
  }
  assert.equal(starts.length, 0)
  assert.equal(saves.length, 0)
  draft = { ...draft, passwordConfirmation: " secret " }
  await render().props.handleStart()
  assert.equal(starts[0].password, " secret ")
  await render().props.handleSavePermanentPassword()
  assert.deepEqual(saves, [" secret "])
  assert.equal(draft.password, "")
  assert.equal(draft.passwordConfirmation, "")
  await render().props.handleStart()
  assert.equal(starts[1].password, undefined)
  assert.equal(starts[1].usePermanentPassword, true)
})

function enableClock(t) {
  t.mock.timers.enable({ apis: ["setTimeout", "Date"], now: 1_000 })
  const previous = globalThis.window
  globalThis.window = {
    setTimeout: globalThis.setTimeout,
    clearTimeout: globalThis.clearTimeout,
  }
  t.after(() => {
    globalThis.window = previous
  })
}

const logResult = (entries, total, skip = 0, take = 200) => ({
  entries,
  totalCount: total,
  matchedCount: total,
  hasMore: skip + take < total,
  stats: {},
  directory: "preview",
})

test("日志轮询同一失败只通知一次，手动重试及恢复后的新失败重新通知", async (t) => {
  let harness
  t.after(() => harness?.hide())
  enableClock(t)
  let fails = true
  harness = sourceHarness({
    "@/lib/logging": {
      listLogs: async () => {
        if (fails) throw new Error("offline")
        return logResult([], 0)
      },
    },
  })
  const { LogsPage } = harness.load("src/components/home/logs-page.tsx")
  let tree = harness.render(LogsPage)
  const poll = async () => {
    t.mock.timers.tick(2_500)
    await settle()
    tree = harness.render(LogsPage)
  }
  t.mock.timers.tick(0)
  await settle()
  tree = harness.render(LogsPage)
  assert.equal(harness.notifications.length, 1)
  await poll()
  await poll()
  assert.equal(harness.notifications.length, 1)
  assert.equal(
    find(tree, (node) => node.type === "Alert"),
    null
  )
  button(tree, "刷新").props.onClick()
  await settle()
  tree = harness.render(LogsPage)
  assert.equal(harness.notifications.length, 2)
  fails = false
  await poll()
  fails = true
  await poll()
  assert.equal(harness.notifications.length, 3)
})

test("归档层级只展示实际路径，切换任务不沿用其他归档的格式与大小", (t) => {
  const utilities = sourceHarness({}).load(
    "src/components/home/recovery-view-utils.ts"
  )
  const harness = sourceHarness({
    "@/components/home/recovery-view-utils": utilities,
  })
  t.after(() => harness.hide())
  const { ArchiveStage } = harness.load(
    "src/components/redesign/archive-stage.tsx"
  )
  const archivePath = "C:\\测试分组\\外层归档.7z"
  const nestedPath = "C:\\测试分组\\输出\\嵌套归档.zip"
  const waitingPath = "C:\\测试分组\\输出\\待处理归档.zip"
  const task = {
    archivePath,
    archiveFormatLabel: "7z",
    rootExtractionCompleted: true,
    currentArchivePath: nestedPath,
    currentArchiveFormatLabel: "ZIP",
    running: true,
    completedArchivePaths: [archivePath],
    pendingArchivePaths: [waitingPath],
    skippedArchivePaths: [],
    dictionaryProgress: { percent: 25 },
    events: [{ archivePath: nestedPath, recursiveDepth: 2 }],
  }
  const tree = harness.render(ArchiveStage, {
    task,
    analysis: {
      archivePath: "C:\\测试分组\\另一个归档.rar",
      formatLabel: "RAR",
      fileSize: 9999999,
    },
  })
  const list = find(
    tree,
    (node) => node.props?.["aria-label"] === "已识别归档层级"
  )
  const rows = list.props.children
  assert.deepEqual(
    rows.map((row) => row.props["data-archive-path"]),
    [archivePath, nestedPath, waitingPath]
  )
  assert.equal(rows[0].props["data-state"], "done")
  assert.match(JSON.stringify(rows[0]), /7z/)
  assert.doesNotMatch(JSON.stringify(rows[0]), /RAR|9999999/)
  assert.equal(rows[1].props["data-state"], "running")
  assert.equal(rows[1].props["data-depth"], 2)
  assert.match(JSON.stringify(rows[1]), /25%/)
  assert.equal(rows[2].props["data-state"], "waiting")
  assert.equal(rows[2].props["data-depth"], undefined)
  const empty = harness.render(ArchiveStage, { task: null, analysis: null })
  assert.equal(empty, null)
})

test("打开仓库链接失败仅使用通知，不再创建页内提示", async (t) => {
  const harness = sourceHarness({
    "@tauri-apps/api/core": { isTauri: () => true },
    "@tauri-apps/plugin-opener": {
      openUrl: async () => {
        throw new Error("blocked")
      },
    },
    "@/components/ui/button": { buttonVariants: () => "" },
  })
  t.after(() => harness.hide())
  const { AppShell } = harness.load("src/components/app-shell.tsx")
  const tree = harness.render(AppShell, {
    activeNav: "extract",
    onNavChange() {},
  })
  await find(
    tree,
    (node) => node.props?.onRepositoryClick
  ).props.onRepositoryClick({
    preventDefault() {},
    currentTarget: { href: "https://github.com/ZhongYanZhiShi/ArcRecall" },
  })
  assert.equal(harness.notifications.at(-1).type, "error")
  assert.match(harness.notifications.at(-1).message, /无法打开浏览器/)
  assert.equal(
    find(
      harness.render(AppShell, { activeNav: "extract", onNavChange() {} }),
      (node) => node.props?.role === "alert"
    ),
    null
  )
})

test("日志固定分页可到达第 1001 条以后，并暂停非首页自动刷新", async (t) => {
  enableClock(t)
  const queries = []
  const all = Array.from({ length: 1201 }, (_, id) => ({
    id: String(id),
    level: "warn",
    context: {},
  }))
  const harness = sourceHarness({
    "@/lib/logging": {
      listLogs: async (query) => {
        queries.push(query)
        return logResult(
          all.slice(query.skip, query.skip + Math.min(1000, query.take)),
          all.length,
          query.skip,
          query.take
        )
      },
    },
  })
  const { LogsPage } = harness.load("src/components/home/logs-page.tsx")
  let tree = harness.render(LogsPage)
  const seen = new Set()
  for (let page = 0; page <= 6; page += 1) {
    t.mock.timers.tick(0)
    await settle()
    tree = harness.render(LogsPage)
    const list = find(tree, (node) => node.props?.["aria-label"] === "日志事件")
    list.props.children.forEach((node) => seen.add(node.props.entry.id))
    assert.equal(queries.at(-1).skip, page * 200)
    assert.equal(queries.at(-1).take, 200)
    if (page < 6) {
      button(tree, "下一页").props.onClick()
      tree = harness.render(LogsPage)
    }
  }
  assert.equal(seen.size, 1201)
  assert.equal(button(tree, "下一页").props.disabled, true)
  const count = queries.length
  t.mock.timers.tick(10_000)
  await settle()
  assert.equal(queries.length, count)
  harness.hide()
})

test("日志慢请求没有轮询堆积，快速搜索只查询最终关键词", async (t) => {
  enableClock(t)
  const first = deferred()
  const queries = []
  const harness = sourceHarness({
    "@/lib/logging": {
      listLogs: (query) => {
        queries.push(query)
        return queries.length === 1
          ? first.promise
          : Promise.resolve(logResult([], 0))
      },
    },
  })
  const { LogsPage } = harness.load("src/components/home/logs-page.tsx")
  let tree = harness.render(LogsPage)
  t.mock.timers.tick(0)
  t.mock.timers.tick(7_500)
  await settle()
  assert.equal(queries.length, 1)
  for (const value of ["e", "er", "error"]) {
    find(tree, (node) => node.props?.id === "log-search").props.onChange({
      target: { value },
    })
    tree = harness.render(LogsPage)
    t.mock.timers.tick(100)
    await settle()
  }
  assert.equal(queries.length, 1)
  t.mock.timers.tick(200)
  tree = harness.render(LogsPage)
  t.mock.timers.tick(0)
  assert.equal(queries.length, 1)
  first.resolve(logResult([], 0))
  await settle()
  assert.equal(queries.length, 2)
  assert.equal(queries[1].searchText, "error")
  harness.hide()
})

test("历史路径打开所在文件夹时保留中文、根目录和网络路径", async () => {
  const opened = []
  const harness = sourceHarness({
    "@/lib/settings": { openPath: async (path) => opened.push(path) },
  })
  const { historyLocationDirectory, openHistoryLocation } = harness.load(
    "src/lib/history-location.ts"
  )
  for (const [archive, parent] of [
    [
      String.raw`C:\[测试分组] 中文目录\加密归档.dll`,
      String.raw`C:\[测试分组] 中文目录`,
    ],
    ["C:\\加密归档.dll", "C:\\"],
    [String.raw`\\?\C:\加密归档.dll`, "\\\\?\\C:\\"],
    [String.raw`\\服务器\共享目录\加密归档.dll`, String.raw`\\服务器\共享目录`],
    ["/加密归档.zip", "/"],
  ]) {
    assert.equal(historyLocationDirectory(archive, "archive"), parent)
    await openHistoryLocation(archive, "archive")
    assert.equal(opened.at(-1), parent)
  }
  await openHistoryLocation(String.raw`D:\输出\中文目录`, "output")
  assert.equal(opened.at(-1), String.raw`D:\输出\中文目录`)
  assert.throws(
    () => historyLocationDirectory("加密归档.dll", "archive"),
    /没有可打开/
  )
})

test("历史加载失败使用通知并可刷新恢复，查看密码失败不会插入页面提示", async (t) => {
  let fails = true
  const harness = sourceHarness({
    "@/lib/history": {
      HISTORY_PAGE_SIZE: 100,
      listRecoveryHistory: async () => {
        if (fails) throw new Error("history database unavailable")
        return {
          entries: [
            {
              id: 1,
              hasPassword: true,
              firstSuccessAtMs: 1000,
              lastVerifiedAtMs: 2000,
            },
          ],
          matchedCount: 1,
          totalCount: 1,
          passwordCount: 1,
        }
      },
      revealHistoryPassword: async () => {
        throw new Error("credential unavailable")
      },
      deleteRecoveryHistory: async () => true,
      clearRecoveryHistory: async () => 3,
    },
    "@/lib/sensitive-clipboard": {},
  })
  t.after(() => harness.hide())
  const { HistoryPage } = harness.load("src/components/home/history-page.tsx")
  harness.render(HistoryPage)
  await settle()
  let tree = harness.render(HistoryPage)
  assert.deepEqual(harness.notifications.at(-1), {
    type: "error",
    message: "history database unavailable",
  })
  assert.equal(
    find(tree, (node) => node.type === "Alert"),
    null
  )
  assert.equal(
    find(tree, (node) => node.type?.name === "HistoryState").props.title,
    "暂时无法显示历史"
  )
  fails = false
  button(tree, "刷新").props.onClick()
  await settle()
  tree = harness.render(HistoryPage)
  const cell = find(tree, (node) => node.type?.name === "HistoryEntry")
  assert.ok(cell)
  cell.props.onReveal(cell.props.entry)
  await settle()
  tree = harness.render(HistoryPage)
  assert.deepEqual(harness.notifications.at(-1), {
    type: "error",
    message: "credential unavailable",
  })
  assert.equal(
    find(tree, (node) => node.type === "Alert"),
    null
  )
  fails = true
  const entryToDelete = find(tree, (node) => node.type?.name === "HistoryEntry")
  entryToDelete.props.onDelete(entryToDelete.props.entry)
  tree = harness.render(HistoryPage)
  find(
    tree,
    (node) =>
      node.type === "AlertDialogAction" &&
      [node.props.children].flat().includes("删除")
  ).props.onClick()
  await settle()
  tree = harness.render(HistoryPage)
  assert.equal(harness.notifications.at(-1).type, "warning")
  assert.match(harness.notifications.at(-1).message, /已删除，但列表刷新失败/)
  find(
    tree,
    (node) =>
      node.type === "AlertDialogAction" &&
      [node.props.children].flat().includes("清空历史")
  ).props.onClick()
  await settle()
  assert.equal(harness.notifications.at(-1).type, "warning")
  assert.match(
    harness.notifications.at(-1).message,
    /已清空 3 条历史记录，但列表刷新失败/
  )
})

test("历史明文按绝对期限隐藏，Activity 清理后异步结果不能重新显示密码", async (t) => {
  enableClock(t)
  let pendingReveal = null
  const harness = sourceHarness({
    "@/lib/history": {
      HISTORY_PAGE_SIZE: 100,
      listRecoveryHistory: async () => ({
        entries: [
          {
            id: 1,
            fingerprintPrefix: "test",
            hasPassword: true,
            firstSuccessAtMs: 1000,
            lastVerifiedAtMs: 2000,
          },
        ],
        matchedCount: 1,
        totalCount: 1,
        passwordCount: 1,
      }),
      revealHistoryPassword: () =>
        pendingReveal?.promise ?? Promise.resolve("test-secret"),
    },
    "@/lib/sensitive-clipboard": {},
  })
  const { HistoryPage } = harness.load("src/components/home/history-page.tsx")
  const passwordCell = (tree) =>
    find(tree, (node) => node.type?.name === "HistoryEntry")
  harness.render(HistoryPage)
  await settle()
  let tree = harness.render(HistoryPage)
  passwordCell(tree).props.onReveal(passwordCell(tree).props.entry)
  await settle()
  tree = harness.render(HistoryPage)
  assert.equal(passwordCell(tree).props.revealed, "test-secret")
  t.mock.timers.tick(30_000)
  tree = harness.render(HistoryPage)
  assert.equal(passwordCell(tree).props.revealed, null)
  passwordCell(tree).props.onReveal(passwordCell(tree).props.entry)
  await settle()
  tree = harness.render(HistoryPage)
  harness.hide()
  tree = harness.render(HistoryPage)
  assert.equal(passwordCell(tree).props.revealed, null)
  await settle()
  tree = harness.render(HistoryPage)
  pendingReveal = deferred()
  passwordCell(tree).props.onReveal(passwordCell(tree).props.entry)
  harness.hide()
  pendingReveal.resolve("late-secret")
  await settle()
  tree = harness.render(HistoryPage)
  assert.equal(passwordCell(tree)?.props.revealed ?? null, null)
  await settle()
  tree = harness.render(HistoryPage)
  assert.equal(passwordCell(tree).props.revealed, null)
  harness.hide()
})

test("放弃 AI 草稿立即清除密钥和提示词更改，重新读取失败也不会恢复草稿", async (t) => {
  const previousWindow = globalThis.window
  globalThis.window = { addEventListener() {}, removeEventListener() {} }
  let failReload = false
  const dirtyStates = []
  const saved = {
    profiles: [
      {
        id: "local",
        name: "已保存配置",
        provider: "ollama",
        baseUrl: "http://127.0.0.1:11434/v1",
        model: "saved-model",
        hasApiKey: true,
      },
    ],
    activeProfileId: "local",
    renamePrompt: "已保存提示词",
  }
  const harness = sourceHarness({
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@tauri-apps/api/core": {
      invoke: async (command) => {
        assert.equal(command, "ai_profiles_list")
        if (failReload) throw new Error("读取失败")
        return structuredClone(saved)
      },
    },
  })
  t.after(() => {
    harness.hide()
    globalThis.window = previousWindow
  })
  const { useAiSettingsController } = harness.load(
    "src/components/home/use-ai-settings-controller.ts"
  )
  const onDirtyChange = (dirty) => dirtyStates.push(dirty)
  const render = () =>
    harness.render(useAiSettingsController, { onDirtyChange })
  render()
  await settle()
  let controller = render()
  controller.setDraft((draft) => ({
    ...draft,
    name: "未保存配置",
    apiKey: "synthetic-secret",
    clearApiKey: true,
  }))
  controller.setPrompt("未保存提示词")
  controller = render()
  assert.equal(dirtyStates.at(-1), true)
  controller.discardUnsavedChanges()
  controller = render()
  assert.equal(controller.draft.name, "已保存配置")
  assert.equal(controller.draft.apiKey, "")
  assert.equal(controller.draft.clearApiKey, false)
  assert.equal(controller.prompt, "已保存提示词")
  assert.equal(dirtyStates.at(-1), false)

  harness.hide()
  failReload = true
  render().retryLoad()
  render()
  await settle()
  controller = render()
  assert.equal(controller.draft.apiKey, "")
  assert.equal(controller.profileDirty, false)
  assert.equal(controller.promptDirty, false)
  assert.match(controller.profileFeedback.message, /读取失败/)
  controller.setDraft((draft) => ({ ...draft, name: "再次编辑" }))
  render()
  assert.equal(dirtyStates.at(-1), true)
})

test("工作台与设置分类的放弃操作在导航前调用草稿清除接口", async (t) => {
  const previousWindow = globalThis.window
  globalThis.window = {
    matchMedia: () => ({ matches: true }),
    requestIdleCallback: () => 1,
    cancelIdleCallback() {},
  }
  const pageHarness = sourceHarness({
    "@/components/update-provider": updateContextMock,
  })
  const settingsHarness = sourceHarness({})
  t.after(() => {
    pageHarness.hide()
    settingsHarness.hide()
    globalThis.window = previousWindow
  })
  const Page = pageHarness.load("src/app/page.tsx").default
  await pageHarness.resolveImports()
  let tree = pageHarness.render(Page)
  const shell = () => find(tree, (node) => node.type === "AppShell")
  shell().props.onNavChange("settings")
  tree = pageHarness.render(Page)
  const settings = find(tree, (node) => node.type === "SettingsPage")
  let discarded = 0
  settings.props.ref.current = {
    canLeave: () => true,
    discardAiChanges: () => discarded++,
  }
  settings.props.onAiDirtyChange(true)
  tree = pageHarness.render(Page)
  shell().props.onNavChange("logs")
  tree = pageHarness.render(Page)
  assert.equal(shell().props.activeNav, "settings")
  button(tree, "放弃更改").props.onClick()
  tree = pageHarness.render(Page)
  assert.equal(discarded, 1)
  assert.equal(shell().props.activeNav, "logs")

  const { SettingsPage } = settingsHarness.load(
    "src/components/home/settings-page.tsx"
  )
  const settingsProps = { initialCategory: "ai", onDatabaseRestored() {} }
  tree = settingsHarness.render(SettingsPage, settingsProps)
  const panel = find(tree, (node) => node.type === "AiSettingsPanel")
  panel.props.ref.current = {
    isSubmitting: () => false,
    discardUnsavedChanges: () => discarded++,
  }
  panel.props.onDirtyChange(true)
  tree = settingsHarness.render(SettingsPage, settingsProps)
  find(tree, (node) => node.type === "Tabs").props.onValueChange("engine")
  tree = settingsHarness.render(SettingsPage, settingsProps)
  assert.equal(find(tree, (node) => node.type === "Tabs").props.value, "ai")
  button(tree, "放弃更改").props.onClick()
  tree = settingsHarness.render(SettingsPage, settingsProps)
  assert.equal(discarded, 2)
  assert.equal(find(tree, (node) => node.type === "Tabs").props.value, "engine")
})

test("批次在页面隐藏期间换任务并完成，返回页面恢复最新结果和可用输入", async (t) => {
  enableClock(t)
  const testWindow = globalThis.window
  Object.assign(globalThis.window, {
    addEventListener() {},
    removeEventListener() {},
    matchMedia: () => ({ matches: true }),
  })
  const oldFrame = globalThis.requestAnimationFrame
  const oldCancelFrame = globalThis.cancelAnimationFrame
  globalThis.requestAnimationFrame = () => 1
  globalThis.cancelAnimationFrame = () => {}
  let latest = null
  let sequence = 0
  const harness = sourceHarness({
    "@tauri-apps/api/webview": {
      getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
    },
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@/lib/dictionary": {
      countDictionary: async () => 0,
    },
    "@/lib/settings": { getSettings: async () => ({}) },
    "@/lib/sensitive-clipboard": {},
    "@/lib/recovery": {
      getRecoveryCapabilities: async () => ({ methods: [] }),
      analyzeArchive: async (path) => ({
        archivePath: path,
        suggestedOutputDirectory: path + ".out",
      }),
      startRecovery: async ({ archivePath }) => {
        latest = {
          taskId: `batch-${++sequence}`,
          archivePath,
          running: true,
          completed: false,
        }
        return latest
      },
      getRecoveryStatus: async (id) =>
        !id || latest?.taskId === id ? latest : null,
      openOutputDirectory: async () => {},
    },
  })
  t.after(() => {
    const currentWindow = globalThis.window
    globalThis.window = testWindow
    harness.hide()
    globalThis.window = currentWindow
    globalThis.requestAnimationFrame = oldFrame
    globalThis.cancelAnimationFrame = oldCancelFrame
  })
  const { ExtractPage } = harness.load("src/components/home/extract-page.tsx")
  const render = () =>
    harness.render(ExtractPage, { onOpenEngineSettings() {} })
  render()
  await settle()
  const { recoveryQueue } = harness.load("src/lib/recovery-queue-session.ts")
  recoveryQueue.enqueue(["C:\\first.zip", "C:\\second.zip"])
  const completion = recoveryQueue.start({})
  await settle()
  let view = render()
  assert.equal(view.props.task.taskId, "batch-1")
  assert.equal(view.props.running, true)
  harness.hide()
  for (let item = 1; item <= 2; item++) {
    latest = { ...latest, running: false, completed: true, success: true }
    t.mock.timers.tick(700)
    await settle()
  }
  await completion
  render()
  await settle()
  view = render()
  assert.equal(view.props.task.taskId, "batch-2")
  assert.equal(view.props.task.completed, true)
  assert.equal(view.props.running, false)
  assert.equal(view.props.busy, false)
  assert.equal(view.props.queueContent.props.children.props.disabled, false)
})

test("历史页面每次恢复都刷新，隐藏前的迟到响应不能覆盖新结果", async (t) => {
  enableClock(t)
  const pending = []
  const harness = sourceHarness({
    "@/lib/history": {
      HISTORY_PAGE_SIZE: 100,
      listRecoveryHistory: () => {
        const request = deferred()
        pending.push(request)
        return request.promise
      },
    },
    "@/lib/sensitive-clipboard": {},
  })
  t.after(() => harness.hide())
  const { HistoryPage } = harness.load("src/components/home/history-page.tsx")
  const result = (id) => ({
    entries: [
      {
        id,
        fingerprintPrefix: `item-${id}`,
        hasPassword: true,
        firstSuccessAtMs: 1000,
        lastVerifiedAtMs: 2000,
      },
    ],
    matchedCount: 1,
    totalCount: 1,
    passwordCount: 1,
  })
  harness.render(HistoryPage)
  assert.equal(pending.length, 1)
  pending[0].resolve(result(1))
  await settle()
  let tree = harness.render(HistoryPage)
  const row = () => find(tree, (node) => node.type?.name === "HistoryEntry")
  assert.equal(row().props.entry.id, 1)
  harness.hide()
  harness.render(HistoryPage)
  assert.equal(pending.length, 2)
  harness.hide()
  harness.render(HistoryPage)
  assert.equal(pending.length, 3)
  pending[2].resolve(result(3))
  await settle()
  tree = harness.render(HistoryPage)
  assert.equal(row().props.entry.id, 3)
  pending[1].resolve(result(2))
  await settle()
  tree = harness.render(HistoryPage)
  assert.equal(row().props.entry.id, 3)
})

test("批次轮询保留选中详情，新任务密码默认隐藏且执行状态独立", async (t) => {
  t.mock.timers.enable({ apis: ["setTimeout", "setInterval"] })
  const oldWindow = globalThis.window
  const oldFrame = globalThis.requestAnimationFrame
  const oldCancelFrame = globalThis.cancelAnimationFrame
  globalThis.window = {
    addEventListener() {},
    removeEventListener() {},
    matchMedia: () => ({ matches: true }),
  }
  globalThis.requestAnimationFrame = () => 1
  globalThis.cancelAnimationFrame = () => {}
  let latest = null,
    sequence = 0
  const harness = sourceHarness({
    "@tauri-apps/api/webview": {
      getCurrentWebview: () => ({ onDragDropEvent: async () => () => {} }),
    },
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@/lib/dictionary": {
      countDictionary: async () => 0,
    },
    "@/lib/settings": { getSettings: async () => ({}) },
    "@/lib/sensitive-clipboard": {},
    "@/lib/recovery": {
      getRecoveryCapabilities: async () => ({ methods: [] }),
      analyzeArchive: async (path) => ({
        archivePath: path,
        suggestedOutputDirectory: path + ".out",
      }),
      startRecovery: async ({ archivePath }) =>
        (latest = {
          taskId: `batch-${++sequence}`,
          archivePath,
          running: true,
          completed: false,
        }),
      getRecoveryStatus: async (id) =>
        !id || latest?.taskId === id ? latest : null,
      openOutputDirectory: async () => {},
    },
  })
  t.after(() => {
    harness.hide()
    globalThis.window = oldWindow
    globalThis.requestAnimationFrame = oldFrame
    globalThis.cancelAnimationFrame = oldCancelFrame
  })
  const { ExtractPage } = harness.load("src/components/home/extract-page.tsx")
  const render = () =>
    harness.render(ExtractPage, { onOpenEngineSettings() {} })
  render()
  await settle()
  const { recoveryQueue } = harness.load("src/lib/recovery-queue-session.ts")
  recoveryQueue.enqueue(["C:\\first.zip", "C:\\second.zip"])
  const completion = recoveryQueue.start({})
  await settle()
  let view = render()
  latest = {
    ...latest,
    running: false,
    completed: true,
    success: true,
    recoveredPassword: "synthetic-first",
    rootExtractionCompleted: true,
  }
  t.mock.timers.tick(700)
  await settle()
  view = render()
  assert.equal(view.props.task.taskId, "batch-2")
  assert.equal(view.props.task.recoveredPassword, undefined)
  view.props.queueContent.props.children.props.onView(
    recoveryQueue.getSnapshot().items[0].id
  )
  view = render()
  assert.equal(view.props.task.taskId, "batch-1")
  assert.equal(view.props.task.completed, true)
  view.props.setShowRecoveredPassword(true)
  view = render()
  latest = { ...latest, elapsedMs: 1400 }
  t.mock.timers.tick(700)
  await settle()
  view = render()
  assert.equal(view.props.task.taskId, "batch-1")
  assert.equal(view.props.showRecoveredPassword, true)
  assert.equal(view.props.running, true)
  latest = {
    ...latest,
    running: false,
    completed: true,
    success: true,
    recoveredPassword: "synthetic-second",
    rootExtractionCompleted: true,
  }
  t.mock.timers.tick(700)
  await settle()
  await completion
  view = render()
  assert.equal(view.props.task.taskId, "batch-1")
  assert.equal(view.props.running, false)
  view.props.queueContent.props.children.props.onView(
    recoveryQueue.getSnapshot().items[1].id
  )
  view = render()
  assert.equal(view.props.task.taskId, "batch-2")
  assert.equal(view.props.showRecoveredPassword, false)
  assert.equal(view.props.task.recoveredPassword, "synthetic-second")
  harness.hide()
  view = render()
  await settle()
  view = render()
  assert.equal(view.props.task.taskId, "batch-2")
  assert.equal(view.props.showRecoveredPassword, false)
})

test("AI 初次加载期间阻止编辑操作，完成或失败后解除加载状态", async (t) => {
  const oldWindow = globalThis.window
  globalThis.window = { addEventListener() {}, removeEventListener() {} }
  t.after(() => {
    globalThis.window = oldWindow
  })
  for (const fails of [false, true]) {
    let resolve, reject
    const pending = new Promise((done, fail) => {
      resolve = done
      reject = fail
    })
    let saves = 0
    const harness = sourceHarness({
      "@/lib/ai": {
        AI_PROVIDER_DEFAULTS: {
          ollama: {
            label: "Ollama",
            baseUrl: "http://127.0.0.1:11434/v1",
            model: "",
          },
        },
        listAiProfiles: () => pending,
        upsertAiProfile: async () => {
          saves++
        },
      },
    })
    const { useAiSettingsController } = harness.load(
      "src/components/home/use-ai-settings-controller.ts"
    )
    const render = () => harness.render(useAiSettingsController, {})
    let current = render()
    assert.equal(current.busy, true)
    await current.handleSaveProfile()
    assert.equal(saves, 0)
    if (fails) reject(new Error("read unavailable"))
    else resolve({ profiles: [], activeProfileId: "", renamePrompt: "saved" })
    await settle()
    current = render()
    assert.equal(current.busy, false)
    if (fails) assert.match(current.profileFeedback.message, /read unavailable/)
    current.setDraft((d) => ({
      ...d,
      name: "new-unsaved-name",
      model: "chosen-model",
    }))
    await settle()
    current = render()
    assert.equal(current.draft.name, "new-unsaved-name")
    assert.equal(current.draft.model, "chosen-model")
    harness.hide()
  }
})

test("AI 配置重新加载的迟到结果不覆盖正在编辑的草稿和提示词", async (t) => {
  const oldWindow = globalThis.window
  globalThis.window = { addEventListener() {}, removeEventListener() {} }
  const refresh = deferred()
  const saved = { profiles: [], activeProfileId: "", renamePrompt: "saved" }
  let reads = 0
  const harness = sourceHarness({
    "@/lib/ai": {
      AI_PROVIDER_DEFAULTS: {
        ollama: {
          label: "Ollama",
          baseUrl: "http://127.0.0.1:11434/v1",
          model: "",
        },
      },
      listAiProfiles: () =>
        ++reads === 1 ? Promise.resolve(saved) : refresh.promise,
    },
  })
  t.after(() => {
    harness.hide()
    globalThis.window = oldWindow
  })
  const { useAiSettingsController } = harness.load(
    "src/components/home/use-ai-settings-controller.ts"
  )
  const render = () => harness.render(useAiSettingsController, {})
  render()
  await settle()
  assert.equal(render().busy, false)
  harness.hide()
  render().retryLoad()
  let current = render()
  current.setDraft((draft) => ({ ...draft, name: "unsaved" }))
  current.setPrompt("unsaved prompt")
  refresh.resolve({ ...saved, renamePrompt: "stale refresh" })
  await settle()
  current = render()
  assert.equal(reads, 2)
  assert.equal(current.draft.name, "unsaved")
  assert.equal(current.prompt, "unsaved prompt")
})

test("统一记录按类型查询，检查重试防止重复提交并可取消", async () => {
  const queries = []
  const started = []
  const cancelled = []
  const pending = deferred()
  const record = {
    taskId: "batch-record",
    operation: "batchIntegrityCheck",
    state: "partial",
    archivePath: "C:/测试归档.zip",
    sourcePaths: ["C:/测试归档.zip"],
    startedAtMs: 1,
    elapsedMs: 1,
    pendingArchivePaths: [],
    skippedScanDirectories: [],
    checkItems: [{ path: "C:/测试归档.zip", state: "failed", checkedAtMs: 1 }],
  }
  const harness = sourceHarness({
    "@/lib/workflows": {
      listTaskRecords: async (...args) => {
        queries.push(args)
        return [record]
      },
      cancelArchiveAction: async (id) => {
        cancelled.push(id)
        pending.resolve()
      },
    },
    "@tauri-apps/api/core": {
      invoke: (command, args) => {
        started.push({ command, args })
        return pending.promise
      },
    },
    "@/lib/recovery-queue-session": {},
    "@/lib/recovery": {},
  })
  const { TaskRecordsPanel } = harness.load(
    "src/components/home/task-records-panel.tsx"
  )
  const render = () => harness.render(TaskRecordsPanel)
  button(render(), "任务记录").props.onClick()
  render()
  await settle()
  find(
    render(),
    (node) => node.props?.["aria-label"] === "任务类型"
  ).props.onChange({ target: { value: "batchIntegrityCheck" } })
  render()
  await settle()
  assert.deepEqual(queries.at(-1), [0, false, "batchIntegrityCheck", {}])
  button(render(), "准备重试").props.onClick()
  find(
    render(),
    (node) => node.props?.["aria-label"] === "重试已知密码"
  ).props.onChange({ target: { value: "temporary-secret" } })
  const start = button(render(), "重新执行")
  start.props.onClick()
  start.props.onClick()
  await settle()
  assert.equal(started.length, 1)
  assert.equal(started[0].command, "archive_batch_check_run")
  assert.equal(started[0].args.password, "temporary-secret")
  const sheet = find(render(), (node) => node.type === "Sheet")
  sheet.props.onOpenChange(false)
  assert.equal(find(render(), (node) => node.type === "Sheet").props.open, true)
  button(render(), "停止当前操作").props.onClick()
  await settle()
  assert.deepEqual(cancelled, [started[0].args.id])
  assert.equal(button(render(), "停止当前操作"), null)
  assert.equal(
    find(render(), (node) => node.props?.["aria-label"] === "重试已知密码"),
    null
  )
  harness.hide()
})

test("压缩模板使用本地日期且不再次解释来源中的占位符，保留当前会话密码", () => {
  const harness = sourceHarness({
    "./runtime": { isDesktopRuntime: () => false },
    "@tauri-apps/api/core": {},
  })
  const { draftWithCompressionPreset } = harness.load(
    "src/lib/compression-presets.ts"
  )
  const draft = {
    sources: ["C:/资料/{date}.txt"],
    baseName: "",
    password: "session-only",
    passwordConfirmation: "session-only",
    useAiRename: false,
  }
  const preset = {
    nameTemplate: "{name}-{date}",
    options: {
      format: "zip",
      level: 5,
      outputDirectory: null,
      encryptFileNames: false,
    },
    openWhenDone: false,
  }
  const result = draftWithCompressionPreset(draft, preset, new Date(2026, 0, 2))
  assert.equal(result.baseName, "{date}.txt-2026-01-02")
  assert.equal(result.password, draft.password)
  assert.equal(result.outputMode, "sibling")
  assert.deepEqual(result.sources, draft.sources)
})

test("历史重压缩加载偏好后仍关闭 AI，显式开启才更新偏好", async () => {
  const writes = []
  const harness = sourceHarness({
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@/lib/settings": {
      getSettings: async () => ({
        compressionNaming: {
          useAiRename: true,
          useAiFileReference: true,
          selectedExtensions: ["md"],
          customExtensions: [],
        },
      }),
      updateSettings: async (update) => writes.push(update),
    },
  })
  let draft = {
    ...harness.load("src/lib/compression-draft.ts").createCompressionDraft(),
    retryPrepared: true,
  }
  const change = (update) => {
    draft = update(draft)
  }
  const { useCompressionNamingPreferences } = harness.load(
    "src/hooks/use-compression-naming-preferences.ts"
  )
  const render = () =>
    harness.render(() =>
      useCompressionNamingPreferences(draft, change, () => false)
    )
  render()
  await settle()
  assert.equal(draft.useAiRename, false)
  assert.equal(draft.useAiFileReference, false)
  assert.equal(draft.aiReferenceExtensions, "md")
  assert.equal(writes.length, 0)
  render().setEnabled("useAiRename", true)
  await settle()
  assert.equal(draft.useAiRename, true)
  assert.equal(writes.at(-1).value.useAiFileReference, false)
  harness.hide()
})

test("归档预览切页后完成或失败均解除忙碌，并可重新读取", async () => {
  for (const fail of [false, true]) {
    let resolve, reject
    const pending = new Promise((done, failed) => {
      resolve = done
      reject = failed
    })
    let reads = 0
    const result = {
      entries: [],
      sessionId: "preview-test",
      matchedCount: 0,
      selectionError: null,
      totalEntries: 0,
      totalBytes: 0,
      truncated: false,
    }
    const harness = sourceHarness({
      "@/lib/workflows": {
        closeArchivePreview: async () => {},
        previewArchive: () =>
          ++reads === 1 ? pending : Promise.resolve(result),
      },
    })
    const { ArchivePreviewButton } = harness.load(
      "src/components/home/archive-preview.tsx"
    )
    const render = () =>
      harness.render(ArchivePreviewButton, {
        path: "C:/测试归档.zip",
        password: "",
        disabled: false,
      })
    button(render(), "预览内容").props.onClick()
    find(render(), (node) => node.type === "Sheet").props.onOpenChange(false)
    harness.hide()
    if (fail) reject(new Error("读取失败"))
    else resolve(result)
    await settle()
    assert.equal(button(render(), "预览内容").props.disabled, false)
    button(render(), "预览内容").props.onClick()
    await settle()
    assert.equal(reads, 2)
    assert.equal(button(render(), "重新读取").props.disabled, false)
    harness.hide()
  }
})

test("完整目录按后端查询分页，筛选全选覆盖当前页之外并保留跨页选择", async () => {
  const calls = []
  const base = {
    sessionId: "preview-index",
    totalEntries: 6000,
    totalBytes: 6000,
    matchedCount: 6000,
    truncated: false,
    selectionError: null,
  }
  const entry = (path) => ({
    path,
    size: 1,
    directory: false,
    encrypted: false,
  })
  const harness = sourceHarness({
    "@/lib/workflows": {
      previewArchive: async () => ({ ...base, entries: [entry("首页.txt")] }),
      closeArchivePreview: async () => {},
      queryArchivePreview: async (id, query) => {
        calls.push({ id, query })
        return { ...base, entries: [entry("后页.txt")] }
      },
      selectArchivePreviewMatches: async (id, query) => {
        calls.push({ id, query, select: true })
        return ["首页.txt", "后页.txt", "末页.txt"]
      },
    },
  })
  const { ArchivePreviewButton } = harness.load(
    "src/components/home/archive-preview.tsx"
  )
  const render = () =>
    harness.render(ArchivePreviewButton, {
      path: "C:/大型归档.zip",
      password: "",
      disabled: false,
    })
  button(render(), "预览内容").props.onClick()
  await settle()
  find(render(), (node) => node.type === "Checkbox").props.onCheckedChange(true)
  button(render(), "下一页").props.onClick()
  await settle()
  assert.equal(calls[0].query.skip, 100)
  assert.equal(
    button(render(), "提取所选（").props.children.join(""),
    "提取所选（1）"
  )
  assert.equal(button(render(), "提取所选（").props.disabled, false)
  find(
    render(),
    (node) => node.props?.["aria-label"] === "搜索归档内容"
  ).props.onChange({ target: { value: "未应用的草稿" } })
  button(render(), "选择筛选结果").props.onClick()
  await settle()
  assert.equal(calls.at(-1).query.text, "")
  assert.equal(
    button(render(), "提取所选（").props.children.join(""),
    "提取所选（3）"
  )
  assert.equal(button(render(), "提取所选（").props.disabled, false)
  button(render(), "搜索全部条目").props.onClick()
  await settle()
  assert.equal(calls.at(-1).query.text, "未应用的草稿")
  assert.equal(calls.at(-1).query.skip, 0)
  harness.hide()
})

test("重复检查固定输入快照并防止并发，只有明确点击才移除队列项", async () => {
  const pending = deferred()
  const requests = []
  const removals = []
  const busy = []
  const paths = ["C:/归档.zip"]
  const harness = sourceHarness({
    "@/lib/archive-duplicates": {
      checkArchiveDuplicates: (id, paths) => {
        requests.push({ id, paths })
        return pending.promise
      },
      cancelDuplicateCheck: async () => {},
    },
  })
  const { ArchiveDuplicates } = harness.load(
    "src/components/home/archive-duplicates.tsx"
  )
  const render = () =>
    harness.render(ArchiveDuplicates, {
      paths,
      disabled: false,
      onBusyChange: (value) => busy.push(value),
      onRemove: (path) => removals.push(path),
    })
  button(render(), "检查重复归档").props.onClick()
  button(render(), "检查重复归档").props.onClick()
  paths.push("C:/后来加入.zip")
  assert.deepEqual(requests[0].paths, ["C:/归档.zip"])
  assert.equal(requests.length, 1)
  pending.resolve({
    cancelled: false,
    items: [
      {
        path: "C:/归档.zip",
        sameAs: "C:/已有归档.zip",
        previous: null,
        outputAvailable: false,
        error: null,
      },
    ],
  })
  await settle()
  assert.deepEqual(busy, [true, false])
  assert.deepEqual(removals, [])
  button(render(), "从队列移除此项").props.onClick()
  assert.deepEqual(removals, ["C:/归档.zip"])
  assert.equal(button(render(), "已从队列移除").props.disabled, true)
  harness.hide()
})

test("重新探测会同步恢复后的解压设置，普通切页保留输入", async () => {
  let settings = {
    recovery: { flattenOutputDirectories: false, scanMaxFilesPerDirectory: 10 },
  }
  const harness = sourceHarness({
    "@/lib/settings": {
      getSettings: async () => structuredClone(settings),
      getFullEngineBundleStatus: async () => ({}),
      getHashcatStatus: async () => ({}),
      getJohnPerlStatus: async () => ({}),
    },
    "@/lib/recovery": {
      getRecoveryCapabilities: async () => ({}),
      refreshRecoveryCapabilities: async () => ({}),
    },
  })
  const { EngineSettingsPanel } = harness.load(
    "src/components/home/engine-settings-panel.tsx"
  )
  const card = () =>
    find(
      harness.render(EngineSettingsPanel),
      (node) => node.type === "ExtractionBehaviorSettings"
    ).props
  card()
  await new Promise((resolve) => setTimeout(resolve, 0))
  await settle()
  card().onScanLimitChange("25")
  harness.hide()
  assert.equal(card().scanLimitValue, "25")
  settings = {
    recovery: { flattenOutputDirectories: true, scanMaxFilesPerDirectory: 0 },
  }
  find(
    harness.render(EngineSettingsPanel),
    (node) => node.type === "DefaultRecoveryCard"
  ).props.onRefresh()
  await settle()
  assert.equal(card().appSettings.recovery.flattenOutputDirectories, true)
  harness.hide()
})

test("统一备份预览显示各类数据范围，取消不应用恢复", async () => {
  const calls = []
  const harness = sourceHarness({
    "@/lib/file-dialog": {
      openRememberingDirectory: async () => "C:/备份.arcrecall",
    },
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@/lib/recovery-queue-session": {},
    "@/lib/logging": {},
    "@tauri-apps/api/core": {
      invoke: async (command) => {
        calls.push(command)
        return {
          token: "snapshot",
          unified: true,
          presetCount: 3,
          taskRecordCount: 15,
          candidateCount: 20,
          historyCount: 4,
          passwordCount: 1,
          unreadablePasswordCount: 0,
        }
      },
    },
  })
  const { DatabaseRestorePanel } = harness.load(
    "src/components/home/database-restore-panel.tsx"
  )
  const render = () =>
    harness.render(DatabaseRestorePanel, {
      onRestored: () => {
        throw new Error("must not restore")
      },
    })
  button(render(), "从备份恢复").props.onClick()
  await settle()
  assert.match(
    JSON.stringify(render()),
    /3 个处理预设、15 条任务记录及通用设置/
  )
  assert.match(
    JSON.stringify(render()),
    /旧版备份不含压缩预设，将保留当前压缩预设/
  )
  find(render(), (node) => node.type === "AlertDialog").props.onOpenChange(
    false
  )
  await settle()
  assert.deepEqual(calls, [
    "database_restore_preview",
    "database_restore_discard",
  ])
  harness.hide()
})
