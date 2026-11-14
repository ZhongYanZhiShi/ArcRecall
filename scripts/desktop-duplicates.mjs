import assert from "node:assert/strict"
import { mkdir, copyFile, rename, truncate } from "node:fs/promises"
import { join, resolve } from "node:path"
import { expect } from "@playwright/test"

export async function verifyDuplicates({
  invoke,
  page,
  archive,
  password,
  data,
  evidence,
}) {
  const fixture = join(data, "重复归档检查测试")
  await mkdir(fixture)
  const copy = join(fixture, "[测试分组] 同内容副本.dll")
  await copyFile(archive, copy)
  const output = join(fixture, "原输出")
  const task = await invoke("recovery_start", {
    request: {
      archivePath: archive,
      outputDirectory: output,
      knownPassword: password,
      recursive: false,
      computeMode: "cpuOnly",
      avoidOutputCollision: true,
    },
  })
  await expect
    .poll(
      async () =>
        (await invoke("recovery_status", { taskId: task.taskId })).running,
      { timeout: 60_000 }
    )
    .toBe(false)
  const completed = await invoke("recovery_status", { taskId: task.taskId })
  assert.equal(completed.success, true)
  const check = (paths) =>
    invoke("archive_duplicates_check", { id: crypto.randomUUID(), paths })
  const report = await check([archive, copy, join(fixture, "缺失.zip")])
  assert.equal(report.items[1].sameAs, archive)
  assert.equal(report.items[1].previous.archivePath, archive)
  assert.equal(report.items[1].outputAvailable, true)
  assert.ok(report.items[2].error)
  assert.ok(!JSON.stringify(report).includes(password))
  const paste = (paths) =>
    page.evaluate((paths) => {
      const data = new DataTransfer()
      data.setData("text/plain", paths.join("\n"))
      window.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data }))
    }, paths)
  await paste([copy])
  await page.getByRole("button", { name: "检查重复归档", exact: true }).click()
  let dialog = page.getByRole("dialog", { name: "重复归档检查", exact: true })
  await expect(
    dialog.getByRole("button", { name: "打开历史输出", exact: true })
  ).toBeEnabled()
  await page.screenshot({
    path: join(evidence, "archive-duplicate-history.png"),
    animations: "disabled",
  })
  await dialog
    .getByRole("button", { name: "返回，保留待处理任务", exact: true })
    .click()
  await paste([archive, copy])
  const queue = page.getByRole("region", { name: "批次队列", exact: true })
  await queue.getByRole("button", { name: "选择等待项", exact: true }).click()
  await queue.getByRole("button", { name: "检查重复归档", exact: true }).click()
  dialog = page.getByRole("dialog", { name: "重复归档检查", exact: true })
  const row = dialog
    .locator("li")
    .filter({ has: page.getByText(copy, { exact: true }) })
  await expect(row.getByText(/与本批归档内容相同/)).toBeVisible()
  await row.getByRole("button", { name: "从队列移除此项", exact: true }).click()
  await expect(
    row.getByRole("button", { name: "已从队列移除", exact: true })
  ).toBeDisabled()
  await dialog
    .getByRole("button", { name: "返回，保留待处理任务", exact: true })
    .click()
  await expect(
    queue.getByText("批次队列 · 1 项", { exact: true })
  ).toBeVisible()
  assert.ok(
    resolve(completed.outputDirectory).startsWith(resolve(fixture) + "\\")
  )
  await rename(completed.outputDirectory, completed.outputDirectory + "-已移动")
  assert.equal((await check([copy])).items[0].outputAvailable, false)
  const longCheck = join(fixture, "长检查.7z")
  await copyFile(archive, longCheck)
  await truncate(longCheck, 256 * 1024 * 1024)
  const cancelled = await page.evaluate(async (path) => {
    const id = crypto.randomUUID()
    const pending = window.__TAURI_INTERNALS__.invoke(
      "archive_duplicates_check",
      { id, paths: [path] }
    )
    await window.__TAURI_INTERNALS__.invoke("archive_duplicates_cancel", { id })
    return pending
  }, longCheck)
  assert.equal(cancelled.cancelled, true)
  console.log(
    "PASS: native cross-path content matching, successful history, output availability, secret exclusion, cancellation and explicit queue removal"
  )
}
