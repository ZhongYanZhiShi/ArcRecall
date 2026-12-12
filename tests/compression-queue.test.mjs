import assert from "node:assert/strict"
import test from "node:test"
import { createCompressionQueue } from "../src/lib/compression-queue.ts"
import { sourceHarness } from "./helpers/source-harness.mjs"

const request = (name) => ({
  sources: [`C:/资料/${name}`],
  baseName: name,
  format: "zip",
  level: 5,
  verifyAfterCompression: true,
})
const finished = (taskId) => ({
  taskId,
  running: false,
  completed: true,
  success: true,
})
const deferred = () => {
  let resolve
  const promise = new Promise((done) => {
    resolve = done
  })
  return { promise, resolve }
}

test("开启队列记忆时的重排和连续移除会保存，关闭期间的修改不会重新创建记录", async () => {
  let stored = { enabled: false, items: [] }
  const saves = []
  const first = deferred(),
    second = deferred(),
    disabling = deferred()
  const firstEntered = deferred(),
    secondEntered = deferred(),
    disableEntered = deferred()
  function openSession() {
    return sourceHarness({
      "@/lib/runtime": { isDesktopRuntime: () => true },
      "@/lib/compression": {},
      "@tauri-apps/api/core": {
        invoke: async (command, args) => {
          if (command === "compression_queue_load")
            return structuredClone(stored)
          assert.equal(command, "compression_queue_save")
          saves.push(args)
          if (saves.length === 1) {
            firstEntered.resolve()
            await first.promise
          } else if (saves.length === 2) {
            secondEntered.resolve()
            await second.promise
          } else if (!args.enabled) {
            disableEntered.resolve()
            await disabling.promise
          }
          stored = {
            enabled: args.enabled,
            items: args.enabled ? structuredClone(args.items) : [],
          }
        },
      },
    }).load("src/lib/compression-queue-session.ts")
  }

  const { compressionQueue: queue, compressionQueueMemory: memory } =
    openSession()
  await memory.initialize()
  queue.add([request("文档"), request("照片"), request("音频")], true)
  const [documents, photos, audio] = queue.getSnapshot().items
  const enabling = memory.setEnabled(true)
  await firstEntered.promise
  queue.move(audio.id, -1)
  first.resolve()
  await secondEntered.promise
  assert.deepEqual(
    saves[1].items.map((item) => item.id),
    [documents.id, audio.id, photos.id]
  )
  queue.remove(documents.id)
  queue.remove(photos.id)
  second.resolve()
  await enabling
  const reopened = openSession()
  await reopened.compressionQueueMemory.initialize()
  assert.deepEqual(
    reopened.compressionQueue
      .getSnapshot()
      .items.map((item) => item.request.baseName),
    ["音频"]
  )
  const turningOff = memory.setEnabled(false)
  await disableEntered.promise
  queue.remove(audio.id)
  disabling.resolve()
  await turningOff
  assert.equal(await memory.flush(), false)
  assert.equal(saves.at(-1).enabled, false)
  assert.deepEqual(stored, { enabled: false, items: [] })
})

test("批量压缩顺序可调整，启动失败继续后续项，快照排除密码", async () => {
  const starts = []
  const queue = createCompressionQueue({
    start: async (r) => {
      starts.push(r.baseName)
      if (r.baseName === "失败") throw new Error("来源不存在")
      assert.equal(r.password, "session-only")
      return finished(r.baseName)
    },
    status: async (id) => finished(id),
    cancel: async () => {},
    wait: async () => {},
  })
  queue.add(
    [
      { ...request("资料"), password: "must-not-store" },
      request("失败"),
      request("照片"),
    ],
    true
  )
  assert.ok(!JSON.stringify(queue.getSnapshot()).includes("must-not-store"))
  queue.move(queue.getSnapshot().items[2].id, -1)
  await queue.run({ password: "session-only" })
  assert.deepEqual(starts, ["资料", "照片", "失败"])
  assert.deepEqual(
    queue.getSnapshot().items.map((item) => item.state),
    ["success", "success", "failed"]
  )
  assert.ok(!JSON.stringify(queue.getSnapshot()).includes("session-only"))
  queue.retryFailed()
  assert.deepEqual(
    queue.getSnapshot().items.map((item) => item.state),
    ["success", "success", "waiting"]
  )
  await assert.rejects(queue.run(), /加密任务/)
})

test("当前项完成后暂停保留等待项，停止在启动响应前仍取消正确任务", async () => {
  const started = deferred()
  const cancellations = []
  const queue = createCompressionQueue({
    start: () => started.promise,
    status: async (id) => finished(id),
    cancel: async (id) => {
      cancellations.push(id)
    },
    wait: async () => {},
  })
  queue.add([request("资料"), request("照片")], false)
  const run = queue.run()
  queue.pauseAfterCurrent(true)
  started.resolve(finished("first"))
  await run
  assert.deepEqual(
    queue.getSnapshot().items.map((item) => item.state),
    ["success", "waiting"]
  )
  const pending = deferred()
  const entered = deferred()
  const stopped = createCompressionQueue({
    start: () => {
      entered.resolve()
      return pending.promise
    },
    status: async (id) => ({
      ...finished(id),
      success: false,
      cancelled: true,
    }),
    cancel: async (id) => {
      cancellations.push(id)
    },
    wait: async () => {},
  })
  stopped.add([request("资料"), request("照片")], false)
  const stopping = stopped.run()
  await entered.promise
  await stopped.stop()
  pending.resolve({ taskId: "cancel-me", running: true })
  await stopping
  assert.deepEqual(cancellations, ["cancel-me"])
  assert.deepEqual(
    stopped.getSnapshot().items.map((item) => item.state),
    ["cancelled", "waiting"]
  )
})

for (const scenario of [
  "启动前停止",
  "启动前写入失败",
  "等待标识时停止后写入失败",
  "保存标识时停止",
]) {
  test(`压缩队列${scenario}，保留等待项并按启动状态处理取消`, async () => {
    const beforeStart = scenario.startsWith("启动前")
    const entered = deferred()
    const gate = deferred()
    const starts = []
    const cancellations = []
    let writes = 0
    const queue = createCompressionQueue({
      checkpoint: async () => {
        if (++writes === (beforeStart ? 1 : 2)) {
          entered.resolve()
          await gate.promise
          if (scenario.endsWith("失败")) throw new Error("保存失败")
        }
      },
      start: async (req) => {
        starts.push(req.baseName)
        if (scenario.startsWith("等待")) {
          entered.resolve()
          await gate.promise
        }
        return { taskId: "native", running: true }
      },
      status: async () => ({
        ...finished("native"),
        success: false,
        cancelled: true,
      }),
      cancel: async (id) => {
        cancellations.push(id)
        return true
      },
      wait: async () => {},
    })
    queue.add([request("文档"), request("照片")], false)
    const run = queue.run()
    await entered.promise
    if (scenario.includes("停止")) await queue.stop()
    gate.resolve()
    await run
    if (scenario.startsWith("等待")) {
      assert.deepEqual(cancellations, ["native"])
      await queue.stop()
    }
    assert.deepEqual(starts, beforeStart ? [] : ["文档"])
    assert.deepEqual(cancellations, beforeStart ? [] : ["native"])
    const [first, second] = queue.getSnapshot().items
    assert.equal(second.state, "waiting")
    if (beforeStart) assert.equal(first.state, "waiting")
    else assert.equal(first.taskId, "native")
  })
}

test("状态读取失败暂停并保留任务 ID，继续不会重复启动", async () => {
  let starts = 0
  let failed = true
  const queue = createCompressionQueue({
    start: async () => {
      starts++
      return finished("native")
    },
    status: async (id) => {
      if (failed) throw new Error("暂时不可读取")
      return finished(id)
    },
    cancel: async () => {},
    wait: async () => {},
  })
  queue.add([request("资料")], false)
  await queue.run()
  assert.equal(queue.getSnapshot().items[0].state, "running")
  failed = false
  await queue.run()
  assert.equal(starts, 1)
  assert.equal(queue.getSnapshot().items[0].state, "success")
})

test("停止请求失败后可手动重试，重复点击仅取消同一任务一次，结束时保留真实结果", async () => {
  const entered = deferred()
  const release = deferred()
  const attempts = []
  const queue = createCompressionQueue({
    start: async () => ({ taskId: "active", running: true }),
    status: async (id) => {
      entered.resolve()
      await release.promise
      return finished(id)
    },
    cancel: async (id) => {
      attempts.push(id)
      if (attempts.length === 1) throw Error("连接失败")
      return false
    },
    wait: async () => {},
  })
  queue.add([request("文档")], false)
  const running = queue.run()
  await entered.promise
  await queue.stop()
  assert.match(queue.getSnapshot().error, /连接失败/)
  await Promise.all([queue.stop(), queue.stop()])
  release.resolve()
  assert.equal(await running, false)
  assert.deepEqual(attempts, ["active", "active"])
  assert.equal(queue.getSnapshot().items[0].state, "success")
  assert.equal(queue.getSnapshot().error, null)
})

test("队列容量和无效批次不会部分加入，完成项可清理后重新导入", async () => {
  const queue = createCompressionQueue({
    start: async () => finished("unused"),
    status: async (id) => finished(id),
    cancel: async () => {},
    wait: async () => {},
  })
  assert.throws(() =>
    queue.add([request("资料"), { ...request("照片"), baseName: "" }], false)
  )
  assert.equal(queue.getSnapshot().items.length, 0)
  queue.add(
    Array.from({ length: 200 }, (_, index) => request(`资料-${index}`)),
    false
  )
  assert.throws(() => queue.add([request("额外")], false), /200/)
  assert.equal(queue.getSnapshot().items.length, 200)
  await queue.run()
  assert.ok(queue.getSnapshot().items.every((item) => item.state === "success"))
  queue.clearFinished()
  assert.equal(queue.getSnapshot().items.length, 0)
  queue.add([request("资料-0")], false)
  await queue.run()
  assert.equal(queue.getSnapshot().items[0].state, "success")
})

test("原生任务确认不存在时暂停剩余队列，允许明确重新排队而不自动重复", async () => {
  let starts = 0
  const queue = createCompressionQueue({
    start: async () => {
      starts++
      return finished("missing")
    },
    status: async () => null,
    cancel: async () => {},
    wait: async () => {},
  })
  queue.add([request("资料"), request("照片")], false)
  await queue.run()
  assert.equal(starts, 1)
  assert.deepEqual(
    queue.getSnapshot().items.map((item) => item.state),
    ["failed", "waiting"]
  )
  queue.retryFailed()
  assert.deepEqual(
    queue.getSnapshot().items.map((item) => item.state),
    ["waiting", "waiting"]
  )
})

test("恢复队列不会重跑中断项，加密等待项需要重新确认密码", async () => {
  const starts = []
  const queue = createCompressionQueue({
    start: async (r) => {
      starts.push(r)
      return finished("new")
    },
    status: async () => finished("new"),
    cancel: async () => {},
    wait: async () => {},
  })
  queue.restore([
    {
      id: "old",
      request: request("中断来源"),
      passwordRequired: true,
      state: "running",
      taskId: "old-task",
    },
    {
      id: "next",
      request: request("待处理来源"),
      passwordRequired: true,
      state: "waiting",
    },
  ])
  assert.equal(queue.getSnapshot().items[0].state, "cancelled")
  assert.equal(queue.getSnapshot().items[0].taskId, undefined)
  await assert.rejects(queue.run(), /重新输入密码/)
  assert.equal(starts.length, 0)
  await queue.run({ password: "new-session-secret" })
  assert.equal(starts.length, 1)
  assert.equal(starts[0].baseName, "待处理来源")
  assert.ok(!JSON.stringify(queue.getSnapshot()).includes("new-session-secret"))
})

test("启动后保存队列失败时保留原生任务标识，继续仅观察原任务", async () => {
  let checkpoints = 0,
    starts = 0
  const queue = createCompressionQueue({
    checkpoint: async () => {
      if (++checkpoints === 2) throw new Error("磁盘写入失败")
    },
    start: async () => {
      starts++
      return { ...finished("native-id"), running: true }
    },
    status: async () => finished("native-id"),
    cancel: async () => {},
    wait: async () => {},
  })
  queue.add([request("资料")], false)
  await queue.run()
  assert.equal(queue.getSnapshot().items[0].taskId, "native-id")
  assert.equal(queue.getSnapshot().items[0].state, "running")
  await queue.run()
  assert.equal(starts, 1)
  assert.equal(queue.getSnapshot().items[0].state, "success")
})
