import assert from "node:assert/strict"
import {
  mkdir,
  copyFile,
  readFile,
  readdir,
  rename,
  unlink,
} from "node:fs/promises"
import { join } from "node:path"
import { spawnSync } from "node:child_process"
import { expect } from "@playwright/test"
import { writeRarVolumes } from "./fixtures/rar-volumes.mjs"

export async function verifyAdditionalFormats({
  invoke,
  page,
  archive,
  password,
  data,
  evidence,
  sevenZip,
}) {
  const fixture = join(data, "[测试分组] 新格式")
  await mkdir(fixture)
  const run = (args) => {
    const result = spawnSync(sevenZip, args, {
      windowsHide: true,
      encoding: "utf8",
    })
    assert.equal(result.status, 0, result.stdout + result.stderr)
  }
  const recover = async (path, name) => {
    const started = await invoke("recovery_start", {
      request: {
        archivePath: path,
        outputDirectory: join(fixture, name),
        knownPassword: password,
        recursive: true,
        computeMode: "cpuOnly",
        avoidOutputCollision: true,
      },
    })
    await expect
      .poll(
        async () =>
          (await invoke("recovery_status", { taskId: started.taskId })).running,
        { timeout: 60_000 }
      )
      .toBe(false)
    const result = await invoke("recovery_status", { taskId: started.taskId })
    assert.equal(result.success, true, result.message)
    assert.equal(result.skippedNestedArchiveCount, 0)
    return result
  }
  const contents = async (directory, name) => {
    const result = []
    for (const entry of await readdir(directory, { withFileTypes: true })) {
      const path = join(directory, entry.name)
      if (entry.isDirectory()) result.push(...(await contents(path, name)))
      else if (entry.name === name) result.push(await readFile(path, "utf8"))
    }
    return result
  }
  const inner = join(fixture, "加密归档.dll")
  await copyFile(archive, inner)
  const tar = join(fixture, "嵌套归档.tar")
  run(["a", "-ttar", tar, inner])
  for (const kind of ["tar", "gzip", "xz"]) {
    const path = join(fixture, `伪装-${kind}.dll`)
    if (kind === "tar") await copyFile(tar, path)
    else run(["a", `-t${kind}`, path, tar])
    assert.equal((await invoke("archive_analyze", { path })).format, kind)
    const preview = await invoke("archive_preview", { path, password: "" })
    assert.ok(preview.totalEntries > 0, `${kind}: ${JSON.stringify(preview)}`)
    if (kind === "xz") assert.ok(preview.selectionError)
    else assert.equal(preview.selectionError, null)
    if (kind === "tar") {
      const selected = await invoke("archive_action_run", {
        id: crypto.randomUUID(),
        request: {
          path,
          password: "",
          selectedPaths: ["加密归档.dll"],
          outputParent: fixture,
        },
      })
      assert.deepEqual(
        await readFile(join(selected.outputDirectory, "加密归档.dll")),
        await readFile(archive)
      )
    }
    await invoke("archive_preview_close", { id: preview.sessionId })
    const result = await recover(path, `展开-${kind}`)
    assert.equal(result.extractedNestedArchiveCount, kind === "tar" ? 1 : 2)
    assert.deepEqual(await contents(result.outputDirectory, "payload.txt"), [
      "ArcRecall isolated native test\n",
    ])
  }
  for (const [format, old] of [
    ["rar3", false],
    ["rar3", true],
    ["rar5", false],
  ]) {
    const directory = join(fixture, `${format}-${old}`)
    await mkdir(directory)
    let paths = await writeRarVolumes(directory, format, old)
    run(["t", paths[0]]) // The fixture is independently accepted by the real engine.
    if (!old) {
      paths = await Promise.all(
        paths.map(async (path) => {
          const disguised = path.replace(/\.rar$/, ".dll")
          await rename(path, disguised)
          return disguised
        })
      )
    }
    for (const path of paths) {
      const analysis = await invoke("archive_analyze", { path })
      assert.equal(analysis.volumeCount, 3)
      assert.equal(analysis.format, format)
      assert.equal(analysis.archivePath, paths[0])
    }
    const scanned = await invoke("archive_folder_scan", {
      id: crypto.randomUUID(),
      path: directory,
      includeSubfolders: false,
    })
    assert.equal(scanned.entries.length, 1)
    assert.equal(scanned.entries[0].volumeCount, 3)
    const result = await recover(paths[2], `分卷输出-${format}-${old}`)
    assert.equal(
      await readFile(join(result.outputDirectory, "payload.txt"), "utf8"),
      "stored multipart archive payload"
    )
    const preview = await invoke("archive_preview", {
      path: paths[1],
      password: "",
    })
    assert.ok(preview.entries.some((entry) => entry.path === "payload.txt"))
    await invoke("archive_preview_close", { id: preview.sessionId })
    await unlink(paths[2])
    await assert.rejects(invoke("archive_analyze", { path: paths[0] }), /末尾/)
  }
  await page.evaluate(
    (path) => {
      const clipboardData = new DataTransfer()
      clipboardData.setData("text/plain", path)
      window.dispatchEvent(new ClipboardEvent("paste", { clipboardData }))
    },
    join(fixture, "伪装-gzip.dll")
  )
  await expect(page.getByText("GZIP", { exact: true }).first()).toBeVisible()
  await page.screenshot({
    path: join(evidence, "additional-archive-formats.png"),
    animations: "disabled",
  })
  console.log(
    "PASS: real TAR/GZIP/XZ previews and encrypted nesting; RAR3/RAR5 any-volume recovery, renamed volumes, scan deduplication, preview and missing-tail rejection"
  )
}
