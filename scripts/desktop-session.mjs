import assert from "node:assert/strict"
import { spawn, spawnSync } from "node:child_process"
import { once } from "node:events"
import { writeFile } from "node:fs/promises"
import { createServer } from "node:net"
import { join, resolve } from "node:path"
import { setTimeout as delay } from "node:timers/promises"
import { chromium } from "@playwright/test"

// One isolated data root survives restarts. The process, WebView and CDP
// connection belong to one launch and are replaced together.
export function createDesktopSession({
  binary,
  root,
  data,
  evidence,
  onReady,
}) {
  let child, browser, page, exited
  let isolated = false
  const errors = []
  const invoke = (command, args = {}) =>
    page.evaluate(
      ({ command, args }) => window.__TAURI_INTERNALS__.invoke(command, args),
      { command, args }
    )

  async function launch() {
    let startupOutput = ""
    try {
      const server = createServer().listen(0, "127.0.0.1")
      await once(server, "listening")
      const port = server.address().port
      await new Promise((done) => server.close(done))
      const endpoint = `http://127.0.0.1:${port}`
      child = spawn(binary, [], {
        windowsHide: true,
        env: {
          ...process.env,
          ARC_RECALL_TEST_DATA_ROOT: data,
          WEBVIEW2_USER_DATA_FOLDER: join(root, `webview-${port}`),
          WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}`,
        },
        stdio: ["ignore", "pipe", "pipe"],
      })
      // Register before readiness checks. A failed launch or a test that quits
      // the application can finish the process before cleanup begins.
      exited = new Promise((done) => child.once("close", done))
      let processError
      child.on("error", (error) => {
        processError = error
        errors.push(error.message)
      })
      const capture = (chunk) => {
        startupOutput = (startupOutput + chunk.toString()).slice(-16 * 1024)
      }
      child.stdout.on("data", capture)
      child.stderr.on("data", capture)
      const deadline = Date.now() + 90_000
      for (;;) {
        if (processError) throw processError
        if (child.exitCode !== null || child.signalCode !== null)
          throw new Error(
            `Desktop exited: ${child.exitCode ?? child.signalCode}`
          )
        if (Date.now() >= deadline)
          throw new Error("WebView2 CDP did not start within 90 seconds")
        const ready = await fetch(`${endpoint}/json/version`, {
          signal: AbortSignal.timeout(1500),
        }).then(
          (response) => response.ok,
          () => false
        )
        if (ready) break
        await delay(200)
      }
      browser = await chromium.connectOverCDP(endpoint, { timeout: 30_000 })
      const context = browser.contexts()[0]
      page =
        context.pages().find((p) => /tauri|localhost/.test(p.url())) ??
        context.pages()[0] ??
        (await context.waitForEvent("page", { timeout: 30_000 }))
      page.on("pageerror", (error) => errors.push(error.message))
      await page.waitForURL((url) => url.protocol !== "about:", {
        waitUntil: "commit",
        timeout: 30_000,
      })
      assert.match(
        page.url(),
        /^(?:https?:\/\/tauri\.localhost|tauri:\/\/localhost)(?:\/|$)/,
        "Desktop acceptance requires an embedded frontend built with tauri/custom-protocol."
      )
      await page.waitForFunction(
        () => Boolean(window.__TAURI_INTERNALS__?.invoke),
        undefined,
        { timeout: 30_000 }
      )
      const info = await invoke("database_info")
      assert.equal(
        resolve(info.rootPath),
        resolve(data),
        "Refusing to test against a non-isolated data root"
      )
      isolated = true
      await onReady(page)
      return page
    } catch (error) {
      await writeFile(
        join(evidence, "startup-failure.txt"),
        `${error}\n${startupOutput}`
      )
      const diagnostics = child?.pid
        ? spawnSync(
            "pwsh.exe",
            [
              "-NoProfile",
              "-Command",
              `Get-Process -Id ${child.pid} | Select-Object ProcessName,Responding,MainWindowTitle,MainWindowHandle | ConvertTo-Json; Get-CimInstance Win32_Process -Filter 'ParentProcessId = ${child.pid}' | Select-Object Name,ProcessId,CommandLine | ConvertTo-Json`,
            ],
            { windowsHide: true, encoding: "utf8", timeout: 10_000 }
          )
        : null
      await writeFile(
        join(evidence, "startup-processes.txt"),
        `${diagnostics?.stdout ?? ""}\n${diagnostics?.stderr ?? ""}`
      )
      throw error
    }
  }

  async function close(requireGraceful = true) {
    if (!child) return
    let forced = false
    try {
      if (child.pid && child.exitCode === null && child.signalCode === null) {
        if (isolated && page && !page.isClosed()) {
          void invoke("background_exit").catch(() => {})
          await Promise.race([exited, delay(8000, undefined, { ref: false })])
        }
        if (child.exitCode === null && child.signalCode === null) {
          forced = true
          spawnSync("taskkill", ["/PID", String(child.pid), "/T", "/F"], {
            windowsHide: true,
            stdio: "ignore",
            timeout: 10_000,
          })
          await Promise.race([
            exited,
            delay(10_000, undefined, { ref: false }).then(() => {
              throw new Error(
                "Desktop process did not exit after forced cleanup"
              )
            }),
          ])
        }
      }
      if (requireGraceful) {
        assert.equal(forced, false, "Desktop did not finish graceful shutdown")
        assert.equal(child.exitCode, 0, "Desktop exited abnormally")
      }
    } finally {
      await browser?.close().catch(() => {})
      child = browser = page = exited = undefined
      isolated = false
    }
  }

  return {
    get page() {
      return page
    },
    get child() {
      return child
    },
    invoke,
    close,
    async restart(whileClosed) {
      await close()
      await whileClosed?.()
      return launch()
    },
    async run(verify, failureScreenshot = "failure.png") {
      try {
        await launch()
        await verify()
        await close()
        assert.deepEqual(errors, [])
      } catch (error) {
        if (page && !page.isClosed()) {
          console.error(
            await page
              .locator("body")
              .innerText({ timeout: 3000 })
              .catch(() => "Page unavailable")
          )
          await page
            .screenshot({
              path: join(evidence, failureScreenshot),
              timeout: 5000,
            })
            .catch(() => {})
        }
        throw error
      } finally {
        await close(false)
      }
    },
  }
}
