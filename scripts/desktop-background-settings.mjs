import assert from "node:assert/strict"
import { mkdir, writeFile, access } from "node:fs/promises"
import { randomBytes } from "node:crypto"
import { join } from "node:path"
import { expect } from "@playwright/test"

export async function verifyBackgroundSettings({
  invoke,
  page,
  data,
  evidence,
}) {
  const idle = { supported: true, activeTasks: 0, sleepRequestActive: false }
  assert.deepEqual(await invoke("background_status"), idle)
  assert.deepEqual((await invoke("settings_get")).background, {
    lowLoad: false,
    preventSleep: false,
  })
  await page.getByRole("button", { name: "设置", exact: true }).click()
  await page.getByRole("tab", { name: "常规", exact: true }).click()
  const low = page.getByRole("button", { name: "低负载", exact: true })
  const sleep = page.getByRole("switch", { name: "任务运行时阻止自动休眠" })
  await low.click()
  await expect
    .poll(async () => (await invoke("settings_get")).background.lowLoad)
    .toBe(true)
  await sleep.click()
  await expect(sleep).toBeChecked()
  await expect
    .poll(async () => (await invoke("settings_get")).background.preventSleep)
    .toBe(true)
  assert.deepEqual(await invoke("background_status"), idle)

  const fixture = join(data, "[测试分组] 后台任务")
  await mkdir(fixture)
  const large = join(fixture, "随机数据.bin")
  await writeFile(large, randomBytes(64 * 1024 * 1024))
  const start = (sources, baseName, level = 9) =>
    invoke("compression_start", {
      request: {
        sources,
        outputDirectory: fixture,
        baseName,
        format: "sevenZip",
        level,
      },
    })
  const task = await start([large], "取消压缩")
  await expect
    .poll(async () => (await invoke("background_status")).sleepRequestActive)
    .toBe(true)
  await expect(
    page.getByText(/防休眠请求已启用 · 1 项任务正在运行/)
  ).toBeVisible()
  await page.screenshot({
    path: join(evidence, "background-settings.png"),
    animations: "disabled",
  })
  await sleep.click()
  await expect(sleep).not.toBeChecked()
  await expect
    .poll(async () => (await invoke("background_status")).sleepRequestActive)
    .toBe(false)
  assert.equal(
    (await invoke("compression_status", { taskId: task.taskId })).running,
    true
  )
  await sleep.click()
  await expect(sleep).toBeChecked()
  await expect
    .poll(async () => (await invoke("background_status")).sleepRequestActive)
    .toBe(true)
  await invoke("compression_cancel", { taskId: task.taskId })
  await expect
    .poll(
      async () =>
        (await invoke("compression_status", { taskId: task.taskId })).running,
      { timeout: 30_000 }
    )
    .toBe(false)
  assert.equal(
    (await invoke("compression_status", { taskId: task.taskId })).cancelled,
    true
  )
  await expect.poll(() => invoke("background_status")).toEqual(idle)

  const small = join(fixture, "资料.txt")
  await writeFile(small, "low load completion test")
  const completed = await start([small], "完整输出", 1)
  await expect
    .poll(
      async () =>
        (await invoke("compression_status", { taskId: completed.taskId }))
          .running,
      { timeout: 30_000 }
    )
    .toBe(false)
  const result = await invoke("compression_status", {
    taskId: completed.taskId,
  })
  assert.equal(result.success, true, result.message)
  await access(result.outputPath)
  await expect.poll(() => invoke("background_status")).toEqual(idle)
  await assert.rejects(start([join(fixture, "缺失.txt")], "失败输出"))
  await expect.poll(() => invoke("background_status")).toEqual(idle)
  console.log(
    "PASS: real low-load compression, live power request toggling, release on success/failure/cancellation"
  )
}

export async function verifyBackgroundRestart({ invoke, page }) {
  assert.deepEqual((await invoke("settings_get")).background, {
    lowLoad: true,
    preventSleep: true,
  })
  assert.deepEqual(await invoke("background_status"), {
    supported: true,
    activeTasks: 0,
    sleepRequestActive: false,
  })
  await page.getByRole("button", { name: "设置", exact: true }).click()
  await page.getByRole("tab", { name: "常规", exact: true }).click()
  await expect(
    page.getByRole("button", { name: "低负载", exact: true })
  ).toHaveAttribute("aria-pressed", "true")
  await expect(
    page.getByRole("switch", { name: "任务运行时阻止自动休眠" })
  ).toBeChecked()
  console.log(
    "PASS: persisted background preferences restored after real app restart, no idle power request"
  )
}
