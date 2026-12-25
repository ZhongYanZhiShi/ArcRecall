import assert from "node:assert/strict"
import { mkdir, writeFile, readFile, readdir } from "node:fs/promises"
import { join } from "node:path"
import { spawnSync } from "node:child_process"
import { expect } from "@playwright/test"

export async function verifyIndexedPreview({
  invoke,
  page,
  data,
  evidence,
  sevenZip,
}) {
  const fixture = join(data, "完整目录预览测试")
  const source = join(fixture, "输入")
  const folder = "[测试分组] 中文目录"
  await mkdir(join(source, folder), { recursive: true })
  for (let start = 0; start < 5105; start += 100) {
    await Promise.all(
      Array.from({ length: Math.min(100, 5105 - start) }, (_, i) => {
        const number = String(start + i).padStart(5, "0")
        return writeFile(
          join(source, folder, `资料${number}.txt`),
          `contents ${number}`
        )
      })
    )
  }
  await mkdir(join(source, `${folder}-其他`))
  await writeFile(join(source, `${folder}-其他`, "图片.png"), "unselected")
  const archive = join(fixture, "大型目录.zip")
  const created = spawnSync(sevenZip, ["a", "-tzip", archive, "."], {
    cwd: source,
    windowsHide: true,
    encoding: "utf8",
  })
  assert.equal(created.status, 0, created.stderr)
  const first = await invoke("archive_preview", { path: archive })
  assert.equal(first.totalEntries, 5108)
  assert.equal(first.entries.length, 100)
  assert.equal(first.matchedCount, 5108)
  assert.equal(first.selectionError, null)
  const query = { text: "资料05104", kind: "files", extension: ".TXT", skip: 0 }
  const last = await invoke("archive_preview_query", {
    id: first.sessionId,
    query,
  })
  assert.equal(last.matchedCount, 1)
  const selected = await invoke("archive_preview_matches", {
    id: first.sessionId,
    query,
  })
  assert.equal(selected.length, 1)
  const extracted = await invoke("archive_action_run", {
    id: crypto.randomUUID(),
    request: { path: archive, selectedPaths: selected, outputParent: fixture },
  })
  assert.equal(
    await readFile(join(extracted.outputDirectory, selected[0]), "utf8"),
    "contents 05104"
  )
  assert.equal(
    (await readdir(join(extracted.outputDirectory, folder))).length,
    1
  )
  const folderSelection = await invoke("archive_action_run", {
    id: crypto.randomUUID(),
    request: { path: archive, selectedPaths: [folder], outputParent: fixture },
  })
  assert.equal(
    (await readdir(join(folderSelection.outputDirectory, folder))).length,
    5105
  )
  assert.deepEqual(await readdir(folderSelection.outputDirectory), [folder])
  const records = await invoke("task_records_list", {
    skip: 0,
    failedOnly: false,
    operation: "selectiveExtraction",
  })
  assert.ok(
    records.some(
      (record) =>
        record.state === "success" && record.selectedPaths.includes(selected[0])
    )
  )
  await invoke("archive_preview_close", { id: first.sessionId })
  await assert.rejects(
    invoke("archive_preview_query", { id: first.sessionId, query })
  )
  const cancelled = await page.evaluate(async (path) => {
    const id = crypto.randomUUID()
    const pending = window.__TAURI_INTERNALS__
      .invoke("archive_preview", { path, id })
      .then(
        () => "completed",
        (error) => String(error)
      )
    await window.__TAURI_INTERNALS__.invoke("archive_preview_close", { id })
    return pending
  }, archive)
  assert.equal(cancelled, "读取目录已取消。")

  await page.evaluate((path) => {
    const data = new DataTransfer()
    data.setData("text/plain", path)
    window.dispatchEvent(new ClipboardEvent("paste", { clipboardData: data }))
  }, archive)
  await page.getByRole("button", { name: "预览内容", exact: true }).click()
  const dialog = page.getByRole("dialog", { name: "归档内容预览" })
  await expect(dialog.getByText(/当前查询匹配 5,108 项/)).toBeVisible({
    timeout: 30_000,
  })
  await dialog.getByRole("button", { name: "下一页", exact: true }).click()
  await expect(dialog.getByText("2 / 52", { exact: true })).toBeVisible()
  await dialog.getByRole("textbox", { name: "搜索归档内容" }).fill("资料05104")
  await dialog.getByRole("textbox", { name: "按扩展名筛选" }).fill("txt")
  await dialog
    .getByRole("button", { name: "搜索全部条目", exact: true })
    .click()
  await expect(dialog.getByText(/当前查询匹配 1 项/)).toBeVisible()
  await dialog
    .getByRole("button", { name: "选择筛选结果", exact: true })
    .click()
  await expect(
    dialog.getByRole("button", { name: "提取所选（1）", exact: true })
  ).toBeEnabled()
  await page.screenshot({
    path: join(evidence, "archive-full-index.png"),
    animations: "disabled",
  })
  await page.keyboard.press("Escape")
  console.log(
    "PASS: native full-index search beyond 5000 entries, exact and directory extraction, record persistence, session cleanup and paged UI"
  )
}
