import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import test from "node:test"
import { execute } from "./release-local.mjs"
import { uploadOptions } from "./release-network.mjs"

test("上传直连保留已有代理例外且不修改调用方环境", () => {
  const env = {
    NO_PROXY: "localhost",
    no_proxy: "internal.test",
    HTTPS_PROXY: "http://proxy.test",
  }
  const result = uploadOptions(
    env,
    () => true,
    () => {}
  )
  assert.deepEqual(result, {
    timeout: 600000,
    env: {
      NO_PROXY: "localhost,internal.test,uploads.github.com",
      no_proxy: "localhost,internal.test,uploads.github.com",
    },
  })
  assert.equal(env.NO_PROXY, "localhost")
  assert.equal(env.HTTPS_PROXY, "http://proxy.test")
})

test("直连失败回退原网络，强制直连失败停止，代理模式不探测", () => {
  assert.deepEqual(
    uploadOptions(
      {},
      () => false,
      () => {}
    ),
    { timeout: 600000 }
  )
  assert.throws(
    () => uploadOptions({ ARC_RELEASE_UPLOAD_ROUTE: "direct" }, () => false),
    /直连探测失败/
  )
  assert.deepEqual(
    uploadOptions(
      {
        ARC_RELEASE_UPLOAD_ROUTE: "proxy",
        ARC_RELEASE_UPLOAD_TIMEOUT_SECONDS: "120",
      },
      () => {
        throw new Error("unexpected probe")
      },
      () => {}
    ),
    { timeout: 120000 }
  )
  for (const value of ["0", "NaN", "59", "7201", "1.5"]) {
    assert.throws(
      () =>
        uploadOptions(
          { ARC_RELEASE_UPLOAD_TIMEOUT_SECONDS: value },
          () => true
        ),
      /60–7200/
    )
  }
  assert.throws(
    () => uploadOptions({ ARC_RELEASE_UPLOAD_ROUTE: "invalid" }),
    /auto、direct 或 proxy/
  )
})

test("子进程超时终止等待并报告超时原因", () => {
  assert.throws(
    () =>
      execute(process.execPath, ["-e", "setInterval(() => {}, 1000)"], {
        timeout: 150,
        capture: true,
      }),
    /ETIMEDOUT/
  )
})

test(
  "能效核心选择尊重现有亲和性并拒绝同构或跨组拓扑",
  { skip: process.platform !== "win32" },
  () => {
    const result = spawnSync(
      "powershell.exe",
      [
        "-NoProfile",
        "-ExecutionPolicy",
        "Bypass",
        "-Command",
        `
    $ErrorActionPreference = 'Stop'
    . ./scripts/release-cpu.ps1
    $cores = @(
      [pscustomobject]@{Group=0;Index=0;Efficiency=1},
      [pscustomobject]@{Group=0;Index=1;Efficiency=1},
      [pscustomobject]@{Group=0;Index=2;Efficiency=0},
      [pscustomobject]@{Group=0;Index=3;Efficiency=0}
    )
    if ((Select-ReleaseCpuMask $cores 15) -ne 12) { throw 'wrong efficiency mask' }
    if ((Select-ReleaseCpuMask $cores 7) -ne 4) { throw 'expanded allowed mask' }
    if ((Select-ReleaseCpuMask $cores 3) -ne 0) { throw 'unavailable cores selected' }
    if ((Select-ReleaseCpuMask $cores[0..1] 15) -ne 0) { throw 'homogeneous topology changed' }
    $cores[3].Group=1
    if ((Select-ReleaseCpuMask $cores 15) -ne 0) { throw 'multi-group topology changed' }
    $env:ARC_RELEASE_CPU='default'
    $before=[System.Diagnostics.Process]::GetCurrentProcess().ProcessorAffinity
    Initialize-ReleaseCpu
    if ([System.Diagnostics.Process]::GetCurrentProcess().ProcessorAffinity -ne $before) { throw 'default changed affinity' }
    $env:ARC_RELEASE_CPU='invalid'
    try { Initialize-ReleaseCpu; throw 'accepted invalid mode' } catch { if ($_.Exception.Message -eq 'accepted invalid mode') { throw } }
    exit 0
  `,
      ],
      { encoding: "utf8", windowsHide: true, timeout: 15000 }
    )
    assert.equal(result.status, 0, result.stderr || result.error?.message)
  }
)
