import assert from "node:assert/strict"
import { mkdtemp, readFile, rm } from "node:fs/promises"
import { tmpdir } from "node:os"
import { join } from "node:path"
import test from "node:test"
import { createDesktopSession } from "./desktop-session.mjs"

test(
  "桌面进程提前退出会保留启动诊断并结束会话",
  { skip: process.platform !== "win32", timeout: 20000 },
  async (t) => {
    const root = await mkdtemp(join(tmpdir(), "desktop-startup-"))
    t.after(() => rm(root, { recursive: true, force: true }))
    // With an empty stdin Node exits normally without ever starting a WebView.
    const desktop = createDesktopSession({
      binary: process.execPath,
      root,
      data: root,
      evidence: root,
      onReady: () => assert.fail("unexpected WebView"),
    })
    await assert.rejects(
      desktop.run(() => assert.fail("unexpected scenario")),
      /Desktop exited: 0/
    )
    assert.match(
      await readFile(join(root, "startup-failure.txt"), "utf8"),
      /Desktop exited: 0/
    )
    await readFile(join(root, "startup-processes.txt"))
    assert.equal(desktop.child, undefined)
    assert.equal(desktop.page, undefined)
  }
)
