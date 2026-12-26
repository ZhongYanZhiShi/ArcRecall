import assert from "node:assert/strict"
import test from "node:test"
import { createRecoveryQueue } from "../src/lib/recovery-queue.ts"
import { createQueueJournal, journalItems } from "../src/lib/queue-journal.ts"
import { buildRecoveryReport } from "../src/lib/recovery-report.ts"
import { sourceHarness } from "./helpers/source-harness.mjs"

test("资源管理器重复轮询在写入、确认各失败一次后仅加入一项", async (t) => {
  let poll
  t.mock.method(globalThis, "setInterval", (fn) => {
    poll = fn
    return 1
  })
  let stored = [],
    writes = 0,
    acks = 0
  const harness = sourceHarness({
    "@/lib/runtime": { isDesktopRuntime: () => true },
    "@/lib/recovery": {},
    "@tauri-apps/api/core": {
      invoke: async (command, args) => {
        if (command === "recovery_queue_load")
          return { version: 1, enabled: true, items: [] }
        if (command === "desktop_launch_list")
          return [{ id: "1", action: "queue", path: "C:/分卷归档.7z.002" }]
        if (command === "archive_group_paths") {
          assert.deepEqual(args.paths, ["C:/分卷归档.7z.002"])
          return [
            {
              path: "C:/分卷归档.7z.001",
              volumePaths: ["C:/分卷归档.7z.001", "C:/分卷归档.7z.002"],
            },
          ]
        }
        if (command === "recovery_queue_save") {
          if (++writes === 1) throw Error("暂时无法写入")
          stored = structuredClone(args.items)
          return
        }
        if (command === "desktop_launch_ack") {
          if (++acks === 1) throw Error("暂时无法确认")
          return
        }
        throw Error(command)
      },
    },
  })
  const { DesktopLaunchBridge } = harness.load(
    "src/components/home/desktop-launch-bridge.tsx"
  )
  const { recoveryQueue } = harness.load("src/lib/recovery-queue-session.ts")
  harness.render(DesktopLaunchBridge, { onOpenExtract: () => {} })
  await new Promise(setImmediate)
  assert.equal(acks, 0)
  await poll()
  assert.equal(acks, 1)
  assert.equal(harness.notifications.length, 0)
  assert.deepEqual(
    stored.map((item) => item.path),
    ["C:/分卷归档.7z.001"]
  )
  recoveryQueue.clear()
  await poll()
  await poll()
  assert.equal(acks, 2)
  assert.equal(harness.notifications.length, 1)
  assert.equal(recoveryQueue.getSnapshot().items.length, 0)
})

test("保存确认等待写入期间的编辑，恢复原内容仍覆盖中间快照", async () => {
  const queue = createRecoveryQueue(queueApi())
  const first = Promise.withResolvers(),
    second = Promise.withResolvers()
  const entered = Promise.withResolvers(),
    again = Promise.withResolvers()
  let stored = [],
    count = 0
  const journal = createQueueJournal(queue, {
    load: async () => ({ enabled: true, items: [] }),
    save: async (_, items) => {
      if (++count === 1) {
        entered.resolve()
        await first.promise
      } else {
        again.resolve()
        await second.promise
      }
      stored = items
    },
  })
  await journal.initialize()
  queue.enqueue(["文档.zip"])
  const flush = journal.flush()
  await entered.promise
  await new Promise(setImmediate)
  queue.clear()
  first.resolve()
  await again.promise
  const pending = await Promise.race([
    flush.then(() => false),
    new Promise((resolve) => setImmediate(() => resolve(true))),
  ])
  second.resolve()
  await flush
  assert.ok(pending)
  assert.deepEqual(stored, [])
})

test("队列记忆排除废弃字段和重试密码", () => {
  const rows = journalItems({
    items: [
      {
        id: 1,
        path: "C:/资料归档.zip",
        state: "waiting",
        options: {
          dictionaryGroup: "资料分组",
          knownPassword: "temporary-secret",
        },
      },
    ],
  })
  assert.equal(Object.hasOwn(rows[0].options, "dictionaryGroup"), false)
  assert.ok(!JSON.stringify(rows).includes("temporary-secret"))
})

const task = {
  taskId: "example",
  archivePath: "C:/private/source.zip",
  outputDirectory: "C:/private/output",
  recoveredPassword: "$HEX[616263]",
  dictionaryProgress: {
    currentIndex: 2,
    candidate: "private-live-candidate",
    percent: null,
    batch: false,
  },
  message: "secret message",
  events: [{ message: "secret event" }],
  success: true,
  completed: true,
  running: false,
  cancelled: false,
  archiveFormat: "zip",
  computeMode: "cpuOnly",
  recursiveEnabled: true,
  rootExtractionCompleted: true,
  candidateCount: 5,
  attemptedCount: 2,
  elapsedMs: 50,
  scannedFileCount: 3,
  depthLimitReached: false,
  countLimitReached: false,
  completedArchivePaths: ["C:/private/source.zip"],
  skippedArchivePaths: ["C:/private/nested.zip"],
  timings: [{ operation: "scan", durationMs: 5, secret: "must not export" }],
}
function queueApi(overrides = {}) {
  return {
    analyze: async (path) => ({
      archivePath: path,
      suggestedOutputDirectory: path + "-out",
    }),
    start: async () => task,
    status: async () => task,
    wait: async () => {},
    cancel: async () => true,
    openOutput: async () => {},
    ...overrides,
  }
}

test("报告仅导出白名单，默认不含路径，显式开启也不含密码和日志", () => {
  const report = buildRecoveryReport(task)
  assert.equal(report.summary.skippedArchives, 1)
  for (const includePaths of [false, true]) {
    const serialized = JSON.stringify(buildRecoveryReport(task, includePaths))
    for (const secret of [
      task.recoveredPassword,
      task.dictionaryProgress.candidate,
      task.message,
      "secret event",
      "must not export",
    ])
      assert.ok(!serialized.includes(secret))
    assert.equal(serialized.includes("C:/private"), includePaths)
  }
})

test("任务记忆默认关闭，开启后串行写入并阻止密码和事件进入记录", async () => {
  const writes = []
  const queue = createRecoveryQueue(queueApi())
  const journal = createQueueJournal(queue, {
    load: async () => ({ version: 1, enabled: false, items: [] }),
    save: async (enabled, items) => writes.push({ enabled, items }),
  })
  await journal.initialize()
  queue.enqueue([task.archivePath], {
    knownPassword: task.recoveredPassword,
    computeMode: "cpuOnly",
  })
  assert.equal(writes.length, 0)
  await journal.setEnabled(true)
  await queue.start({})
  await journal.flush()
  assert.equal(writes.at(-1).items[0].state, "success")
  assert.ok(!JSON.stringify(writes).includes(task.recoveredPassword))
  assert.ok(!JSON.stringify(writes).includes(task.dictionaryProgress.candidate))
  assert.ok(
    !JSON.stringify(journalItems(queue.getSnapshot())).includes("events")
  )
  await journal.setEnabled(false)
  assert.equal(writes.at(-1).enabled, false)
})

test("恢复不会自动启动，丢失源文件不可执行，重试保留选项", async () => {
  const starts = []
  const queue = createRecoveryQueue(
    queueApi({
      start: async (request) => {
        starts.push(request)
        return task
      },
    })
  )
  const journal = createQueueJournal(queue, {
    load: async () => ({
      version: 1,
      enabled: true,
      items: [
        {
          id: 7,
          path: "a.zip",
          state: "running",
          options: { computeMode: "cpuOnly", recursive: false },
        },
        {
          id: 8,
          path: "missing.zip",
          state: "waiting",
          options: {},
          blockedReason: "missing",
        },
      ],
    }),
    save: async () => {},
  })
  await journal.initialize()
  assert.equal(starts.length, 0)
  assert.equal(queue.getSnapshot().items[0].state, "waiting")
  await queue.start({
    computeMode: "gpuPreferred",
    recursive: true,
    knownPassword: "reentered",
  })
  assert.equal(starts.length, 1)
  assert.equal(starts[0].computeMode, "cpuOnly")
  assert.equal(starts[0].recursive, false)
  assert.equal(starts[0].knownPassword, "reentered")
})

test("记录写入失败时不得启动原生任务，关闭记录后仍可执行", async () => {
  let fail = false
  let starts = 0
  let journal
  const queue = createRecoveryQueue(
    queueApi({
      checkpoint: () => journal.flush(),
      start: async () => {
        starts++
        return task
      },
    })
  )
  journal = createQueueJournal(queue, {
    load: async () => ({ version: 1, enabled: false, items: [] }),
    save: async () => {
      if (fail) throw new Error("disk full")
    },
  })
  await journal.initialize()
  await journal.setEnabled(true)
  fail = true
  queue.enqueue(["a.zip", "b.zip"])
  await queue.start({})
  assert.equal(starts, 0)
  assert.deepEqual(
    queue.getSnapshot().items.map((item) => item.state),
    ["waiting", "waiting"]
  )
  assert.match(journal.getSnapshot().error, /disk full/)
  fail = false
  await journal.setEnabled(false)
  queue.retryFailed()
  await queue.start({})
  assert.equal(starts, 2)
})

test("单项恢复不会启动队列内其他等待项，重试已在队列中的归档只执行一次", async () => {
  const starts = []
  const queue = createRecoveryQueue(
    queueApi({
      start: async (request) => {
        starts.push(request)
        return task
      },
    })
  )
  queue.enqueue(["a.zip", "b.zip"])
  queue.enqueue(["a.zip"], { recursive: false, exactOutputDirectory: "C:/out" })
  const selected = queue.getSnapshot().items[0]
  await queue.start({}, selected.id)
  assert.equal(starts.length, 1)
  assert.equal(starts[0].outputDirectory, "C:/out")
  assert.equal(queue.getSnapshot().items[1].state, "waiting")
})

test("记忆读取和开关写入失败时保留原数据，重试执行相应操作", async () => {
  const queue = createRecoveryQueue(queueApi())
  let unreadable = true
  let writable = false
  let stored = {
    enabled: true,
    items: [{ id: 1, path: "保存的归档.zip", state: "waiting" }],
  }
  const journal = createQueueJournal(queue, {
    load: async () => {
      if (unreadable) throw Error("版本未知")
      return stored
    },
    save: async (enabled, items) => {
      if (!writable) throw Error("无法保存")
      stored = { enabled, items: enabled ? structuredClone(items) : [] }
    },
  })
  await journal.initialize()
  await assert.rejects(journal.setEnabled(true), /版本未知/)
  await assert.rejects(journal.flush(), /版本未知/)
  unreadable = false
  await journal.retry()
  assert.equal(queue.getSnapshot().items[0].path, "保存的归档.zip")
  await assert.rejects(journal.setEnabled(false), /无法保存/)
  writable = true
  queue.clear()
  await assert.rejects(journal.flush(), /无法保存/)
  assert.equal(stored.items.length, 1)
  await journal.retry()
  assert.deepEqual(stored, { enabled: false, items: [] })
  writable = false
  await assert.rejects(journal.setEnabled(true), /无法保存/)
  queue.enqueue(["新归档.zip"])
  writable = true
  await journal.retry()
  assert.equal(stored.enabled, true)
  assert.equal(stored.items[0].path, "新归档.zip")
  assert.equal(journal.getSnapshot().error, null)
})

test("保存记录时停止解压批次会保留成功结果和警告，后续项仍等待", async () => {
  const entered = Promise.withResolvers()
  const release = Promise.withResolvers()
  const cancellations = []
  const opened = []
  const queue = createRecoveryQueue(
    queueApi({
      start: async () => ({
        taskId: task.taskId,
        phase: "savingRecord",
        running: true,
      }),
      cancel: async (id) => {
        cancellations.push(id)
        return false
      },
      wait: async () => {
        entered.resolve()
        await release.promise
      },
      status: async () => ({ ...task, saveWarning: "任务记录保存失败" }),
      openOutput: async (path) => {
        opened.push(path)
      },
    })
  )
  queue.enqueue(["归档一.zip", "归档二.zip"])
  const running = queue.start({ openWhenDone: true })
  await entered.promise
  await queue.stop()
  release.resolve()
  await running
  assert.deepEqual(cancellations, [])
  assert.deepEqual(opened, [])
  const [first, second] = queue.getSnapshot().items
  assert.equal(first.state, "success")
  assert.equal(first.task.saveWarning, "任务记录保存失败")
  assert.equal(second.state, "waiting")
})

test("关闭记忆期间的队列变化不会重新创建记录，启用期间的变化会补写", async () => {
  const queue = createRecoveryQueue(queueApi())
  const writes = []
  let release
  let block = false
  const journal = createQueueJournal(queue, {
    load: async () => ({ version: 1, enabled: false, items: [] }),
    save: async (enabled, items) => {
      writes.push({ enabled, items })
      if (block) {
        block = false
        await new Promise((done) => {
          release = done
        })
      }
    },
  })
  await journal.initialize()
  block = true
  const enabling = journal.setEnabled(true)
  await new Promise((done) => setImmediate(done))
  queue.enqueue(["a.zip"])
  release()
  await enabling
  assert.equal(writes.at(-1).items.length, 1)
  block = true
  const disabling = journal.setEnabled(false)
  await new Promise((done) => setImmediate(done))
  queue.enqueue(["b.zip"])
  release()
  await disabling
  await journal.flush()
  assert.equal(writes.at(-1).enabled, false)
})

test("Windows 路径大小写和分隔符不同仍只启动选中项，允许输入新密码重试", async () => {
  const starts = []
  const queue = createRecoveryQueue(
    queueApi({
      start: async (request) => {
        starts.push(request)
        return task
      },
    })
  )
  queue.enqueue(["c:/files/demo.zip", "c:/files/other.zip"])
  const [id] = queue.enqueue(["C:\\FILES\\demo.zip"], {
    knownPassword: "old",
    computeMode: "cpuOnly",
  })
  assert.equal(typeof id, "number")
  await queue.start({ knownPassword: "new" }, id)
  assert.equal(starts.length, 1)
  assert.equal(starts[0].knownPassword, "new")
  assert.equal(queue.getSnapshot().items[1].state, "waiting")
})
