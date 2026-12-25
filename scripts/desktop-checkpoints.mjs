import assert from "node:assert/strict"
import { mkdir, copyFile, readFile, appendFile } from "node:fs/promises"
import { join } from "node:path"
import { expect } from "@playwright/test"

export async function prepareCheckpoints({ invoke, archive, password, data }) {
  const folder = join(data, "[测试分组] 断点继续")
  await mkdir(folder)
  const paths = [join(folder, "取消归档.dll"), join(folder, "退出归档.dll")]
  for (const path of paths) await copyFile(archive, path)
  await invoke("dictionary_add", {
    candidates: [
      ...Array.from({ length: 100 }, (_, i) => `错误候选-${i}`),
      password,
    ],
  })
  const start = (path, index) =>
    invoke("recovery_start", {
      request: {
        archivePath: path,
        outputDirectory: join(folder, `输出-${index}`),
        recursive: false,
        computeMode: "cpuOnly",
      },
    })
  const awaitProgress = async (task) => {
    await expect
      .poll(
        async () => {
          const status = await invoke("recovery_status", {
            taskId: task.taskId,
          })
          assert.ok(status.running, status.message)
          return status.attemptedCount
        },
        { timeout: 30_000, intervals: [25] }
      )
      .toBeGreaterThanOrEqual(3)
  }
  const first = await start(paths[0], 0)
  await awaitProgress(first)
  assert.equal(await invoke("recovery_cancel", { taskId: first.taskId }), true)
  await expect
    .poll(
      async () =>
        (await invoke("recovery_status", { taskId: first.taskId })).running
    )
    .toBe(false)
  const second = await start(paths[1], 1)
  await awaitProgress(second)
  // The harness exits through the real application's shutdown handler while this task runs.
  return { paths, folder }
}

export async function verifyCheckpointRestart({
  invoke,
  page,
  evidence,
  fixture,
}) {
  const items = await invoke("recovery_checkpoints")
  assert.equal(items.length, 2)
  assert.ok(items.every((item) => !item.busy && item.completedCandidates >= 2))
  await page.getByRole("button", { name: "继续密码恢复", exact: true }).click()
  const dialog = page.getByRole("dialog", {
    name: "可继续的密码恢复",
    exact: true,
  })
  await expect(
    dialog.getByRole("region", { name: "取消归档.dll", exact: true })
  ).toBeVisible()
  await page.screenshot({
    path: join(evidence, "recovery-checkpoints.png"),
    animations: "disabled",
  })
  await dialog
    .getByRole("region", { name: "取消归档.dll", exact: true })
    .getByRole("button", { name: "继续恢复", exact: true })
    .click()
  await expect(dialog).not.toBeVisible()
  await expect
    .poll(async () => (await invoke("recovery_status")).completed, {
      timeout: 60_000,
    })
    .toBe(true)
  const result = await invoke("recovery_status")
  assert.equal(result.success, true, result.message)
  assert.equal(
    await readFile(join(result.outputDirectory, "payload.txt"), "utf8"),
    "ArcRecall isolated native test\n"
  )
  assert.equal((await invoke("recovery_checkpoints")).length, 1)
  await page.getByText("更多工具", { exact: true }).click()
  await expect(
    page.getByRole("button", { name: "继续密码恢复", exact: true })
  ).toBeEnabled()
  await appendFile(fixture.paths[1], "changed-source")
  await page.getByRole("button", { name: "继续密码恢复", exact: true }).click()
  await dialog
    .getByRole("region", { name: "退出归档.dll", exact: true })
    .getByRole("button", { name: "继续恢复", exact: true })
    .click()
  await expect(dialog).not.toBeVisible()
  await expect
    .poll(async () => (await invoke("recovery_status")).running)
    .toBe(false)
  const failure = await invoke("recovery_status")
  assert.equal(failure.success, false)
  assert.match(failure.message, /内容已经改变/)
  await page.getByText("更多工具", { exact: true }).click()
  await expect(
    page.getByRole("button", { name: "继续密码恢复", exact: true })
  ).toBeEnabled()
  await page.getByRole("button", { name: "继续密码恢复", exact: true }).click()
  const row = dialog.getByRole("region", { name: "退出归档.dll", exact: true })
  await row.getByRole("button", { name: "删除断点", exact: true }).click()
  await row.getByRole("button", { name: "确认删除断点", exact: true }).click()
  await expect(
    dialog.getByText("没有可继续的密码恢复任务。", { exact: true })
  ).toBeVisible()
  assert.equal((await invoke("recovery_checkpoints")).length, 0)
}
