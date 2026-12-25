import assert from "node:assert/strict"
import { spawnSync } from "node:child_process"
import { createHash } from "node:crypto"
import {
  mkdirSync,
  mkdtempSync,
  readFileSync,
  readdirSync,
  rmSync,
  writeFileSync,
} from "node:fs"
import os from "node:os"
import path from "node:path"
import test from "node:test"
import { fileURLToPath } from "node:url"

import { verifyInstallers } from "./release-artifacts.mjs"
import {
  assertPlatform,
  execute,
  mergeUpdaterManifest,
  parseArguments,
  releaseLocal,
} from "./release-local.mjs"

const VERSION = "0.2.0"
const TAG = `v${VERSION}`
const COMMIT = "a".repeat(40)
const ASSET = `ArcRecall_${VERSION}_x64-basic-setup.exe`
const FULL_ASSET = `ArcRecall_${VERSION}_x64-full-setup.exe`
const FILES = [
  ASSET,
  ASSET + ".sig",
  FULL_ASSET,
  FULL_ASSET + ".sig",
  "latest.json",
]
const isUpload = (args) => args[1]?.startsWith("https://uploads.github.com/")
const digest = (contents) =>
  "sha256:" + createHash("sha256").update(contents).digest("hex")

test("普通桌面构建无需发布配置即可使用正式更新通道", () => {
  const config = JSON.parse(
    readFileSync(
      new URL("../src-tauri/tauri.conf.json", import.meta.url),
      "utf8"
    )
  )
  const { pubkey, endpoints } = config.plugins.updater
  const [comment, key] = Buffer.from(pubkey, "base64")
    .toString("utf8")
    .trim()
    .split(/\r?\n/)
  assert.match(comment, /^untrusted comment:/)
  assert.equal(Buffer.from(key, "base64").length, 42)
  assert.ok(
    endpoints.includes(
      "https://github.com/ZhongYanZhiShi/ArcRecall/releases/latest/download/latest.json"
    )
  )
})
const MAC_ENTRY = {
  url: "https://example.com/mac.app.tar.gz",
  signature: "mac-signature",
}

function fixture(t, overrides = {}) {
  const version = overrides.version ?? VERSION
  const tag = `v${version}`
  const asset = `ArcRecall_${version}_x64-setup.exe`
  const root = mkdtempSync(path.join(os.tmpdir(), "arcrecall-release-test-"))
  t.after(() => rmSync(root, { recursive: true, force: true }))
  const write = (relative, contents) => {
    const destination = path.join(root, relative)
    mkdirSync(path.dirname(destination), { recursive: true })
    writeFileSync(destination, contents)
  }
  const scripts = {
    "test:desktop": "smoke",
    "test:desktop:update": "upgrade",
    "test:desktop:lifecycle": "lifecycle",
  }
  write("package.json", JSON.stringify({ version, scripts }))
  write(
    "src-tauri/tauri.conf.json",
    JSON.stringify({
      version,
      plugins: { updater: { pubkey: "test-public-key" } },
    })
  )
  write("src-tauri/Cargo.toml", `[package]\nversion = "${version}"\n`)
  write(
    `.github/release-notes/${tag}.md`,
    "Release notes with `code` and $literal values.\n"
  )
  const calls = []
  let releaseReads = 0
  let hiddenReads = overrides.hiddenReads ?? 0
  let idReads = 0
  let remoteRelease = overrides.release
    ? { id: 1, ...structuredClone(overrides.release) }
    : null
  const old = remoteRelease?.assets.find(
    (asset) => asset.name === "latest.json"
  )
  const previous = JSON.stringify(overrides.manifest)
  if (old && previous)
    Object.assign(old, {
      id: 77,
      digest: digest(previous),
      state: "uploaded",
      size: Buffer.byteLength(previous),
    })
  const execute = (command, args, options) => {
    calls.push({ command, args, options })
    if (overrides.fail?.(command, args))
      throw new Error("simulated command failure")
    if (command === "git") {
      if (args[0] === "status") return overrides.dirty ? " M package.json" : ""
      if (args[0] === "remote")
        return "git@github.com:ZhongYanZhiShi/ArcRecall.git"
      if (args[0] === "rev-parse")
        return args[1] === "HEAD" ? COMMIT : (overrides.tagCommit ?? COMMIT)
      if (args[0] === "ls-remote")
        return `${overrides.remoteCommit ?? COMMIT}\trefs/tags/${tag}^{}`
    }
    if (command === "gh" && args[0] === "api") {
      if (args[1] === "user") return overrides.login ?? "ZhongYanZhiShi"
      if (args[1].endsWith("/releases/assets/77")) {
        if (args.includes("DELETE")) {
          remoteRelease.assets = remoteRelease.assets.filter(
            (asset) => asset.id !== 77
          )
          return ""
        }
        return previous
      }
      if (isUpload(args)) {
        const file = args.at(-1)
        const name = path.basename(file)
        assert.equal(
          args[1],
          "https://uploads.github.com/repos/ZhongYanZhiShi/ArcRecall/releases/1/assets?name=" +
            name
        )
        assert.ok(args.includes("Content-Type: application/octet-stream"))
        assert.equal(args.at(-2), "--input")
        assert.ok(!remoteRelease.assets.some((a) => a.name === name))
        const contents = readFileSync(file)
        const asset = {
          name,
          state: "uploaded",
          size: contents.length,
          digest: digest(contents),
        }
        overrides.changeAsset?.(asset)
        remoteRelease.assets.push(asset)
        overrides.afterFile?.(asset)
        overrides.afterUpload?.(remoteRelease)
        return JSON.stringify(asset)
      }
      if (args.includes("POST")) {
        const body = JSON.parse(options.input)
        remoteRelease = {
          id: 1,
          tag_name: body.tag_name,
          draft: body.draft,
          prerelease: body.prerelease,
          assets: [],
        }
        if (overrides.lostCreate) throw new Error("response lost")
        if (overrides.missingId) return "{}"
        return JSON.stringify(
          overrides.idOnly ? { id: remoteRelease.id } : remoteRelease
        )
      }
      if (args.includes("PATCH")) {
        if (!overrides.unconfirmedPublish)
          remoteRelease.draft = JSON.parse(options.input).draft
        if (overrides.lostPublish) throw new Error("response lost")
        return JSON.stringify(remoteRelease)
      }
      if (args[1].endsWith("/releases/1")) {
        if (++idReads <= (overrides.delayId ?? 0)) throw new Error("404")
        if (idReads <= (overrides.incompleteReads ?? 0))
          return JSON.stringify({ id: 1, draft: true, tag_name: null })
        return JSON.stringify(remoteRelease)
      }
      if (remoteRelease && hiddenReads-- > 0) return "[[]]"
      releaseReads++
      const release =
        overrides.changedRelease && releaseReads > 1
          ? overrides.changedRelease
          : remoteRelease
      return JSON.stringify([release ? [release] : []])
    }
    if (command === "pnpm" && args.includes("tauri")) {
      const edition = args.includes("src-tauri/tauri.windows.basic.conf.json")
        ? "basic"
        : "full"
      const installer = `target/local-release/x86_64-pc-windows-msvc/release/bundle/nsis/${asset}`
      write(installer, `fresh ${edition} installer`)
      if (
        overrides.missingSignature !== true &&
        overrides.missingSignature !== edition
      )
        write(
          `${installer}.sig`,
          overrides.emptySignature === edition
            ? " \n"
            : `${edition}-signature\n`
        )
    }
    return ""
  }
  return {
    root,
    write,
    calls,
    publish: (options = {}, dependencies = {}) =>
      releaseLocal(
        { tag, ...options },
        {
          root,
          execute,
          log: () => {},
          verifyInstallers: () => {},
          sleep: () => {},
          ...dependencies,
          platform: "win32",
          arch: "x64",
          env: {
            TAURI_UPDATER_PUBLIC_KEY: "test-public-key",
            TAURI_SIGNING_PRIVATE_KEY: "test-private-key",
          },
        }
      ),
  }
}

function mutations(calls) {
  return calls.filter(
    ({ command, args }) => command === "gh" && args.includes("--method")
  )
}
const operation = ({ args }) =>
  isUpload(args) ? path.basename(args.at(-1)) : args[3]

test("创建响应仅提供 ID 时不再依赖标签列表，短暂的 404 会自动重查", (t) => {
  const f = fixture(t, { hiddenReads: Infinity, delayId: 3, idOnly: true })
  const waits = []
  f.publish({ publish: true }, { sleep: (ms) => waits.push(ms) })
  assert.deepEqual(waits, [1000, 2000, 4000])
  assert.deepEqual(mutations(f.calls).map(operation), [
    "POST",
    ...FILES,
    "PATCH",
  ])
  assert.equal(
    f.calls.filter(({ args }) => args.includes("--paginate")).length,
    2
  )
})

test("创建、上传及发布响应丢失时按远端结果继续，每项只写一次", (t) => {
  const f = fixture(t, {
    lostCreate: true,
    hiddenReads: 2,
    lostPublish: true,
    afterFile: () => {
      throw new Error("response lost")
    },
  })
  f.publish({ publish: true })
  assert.deepEqual(mutations(f.calls).map(operation), [
    "POST",
    ...FILES,
    "PATCH",
  ])
})

test("创建响应缺少 ID 或草稿信息暂时不完整时等待同一草稿，不重复创建", (t) => {
  const f = fixture(t, { missingId: true, hiddenReads: 2, incompleteReads: 1 })
  const waits = []
  f.publish({ publish: true }, { sleep: (ms) => waits.push(ms) })
  assert.deepEqual(waits, [1000, 2000, 1000])
  assert.deepEqual(mutations(f.calls).map(operation), [
    "POST",
    ...FILES,
    "PATCH",
  ])
})

test("仅清理本次上传收到 502 后留下的空占位附件，再重试该文件", (t) => {
  for (const [httpStatus, size, digest, canRetry] of [
    [502, 0, null, true],
    [502, 1, null, false],
    [502, 0, "sha256:unexpected", false],
    [undefined, 0, null, false],
  ]) {
    let first = true
    const f = fixture(t, {
      afterFile(asset) {
        if (!first) return
        first = false
        Object.assign(asset, { id: 77, state: "starter", size, digest })
        throw Object.assign(new Error("gateway"), { httpStatus })
      },
    })
    if (canRetry) {
      f.publish({ publish: true })
      assert.deepEqual(mutations(f.calls).map(operation), [
        "POST",
        ASSET,
        "DELETE",
        ...FILES,
        "PATCH",
      ])
    } else {
      assert.throws(() => f.publish({ publish: true }), /完整性校验/)
      assert.deepEqual(mutations(f.calls).map(operation), ["POST", ASSET])
    }
  }
})

test("按 ID 持续查不到草稿时有界退出，重试时列表不可见也不再创建", (t) => {
  const f = fixture(t, { delayId: 7, hiddenReads: Infinity })
  const waits = []
  assert.throws(
    () => f.publish({ publish: true }, { sleep: (ms) => waits.push(ms) }),
    /未能确认/
  )
  assert.equal(waits.length, 5)
  assert.deepEqual(mutations(f.calls).map(operation), ["POST"])
  f.publish({ publish: true })
  assert.deepEqual(mutations(f.calls).map(operation), [
    "POST",
    ...FILES,
    "PATCH",
  ])
  assert.equal(f.calls.filter(({ args }) => args[0] === "test:ui").length, 1)
})

test("中断后同一提交重试只补缺失附件，校验后可直接发布已完成的草稿", (t) => {
  let offline = true
  const f = fixture(t, {
    fail: (cmd, args) =>
      offline &&
      cmd === "gh" &&
      isUpload(args) &&
      args.at(-1).endsWith(FULL_ASSET),
  })
  assert.throws(() => f.publish({ publish: true }), /simulated/)
  const offset = f.calls.length
  offline = false
  f.publish()
  assert.deepEqual(
    mutations(f.calls.slice(offset)).map(operation),
    FILES.slice(2)
  )
  const finished = f.calls.length
  f.publish({ publish: true })
  assert.deepEqual(mutations(f.calls.slice(finished)).map(operation), ["PATCH"])
  assert.equal(f.calls.filter(({ args }) => args.includes("tauri")).length, 2)
  assert.ok(
    !readdirSync(path.join(f.root, "artifacts")).some((name) =>
      name.startsWith("resume-")
    )
  )
})

test("本地产物在中断后被改写时拒绝续传", (t) => {
  const f = fixture(t)
  const output = f.publish()
  writeFileSync(path.join(output, ASSET), "different")
  const offset = f.calls.length
  assert.throws(() => f.publish({ publish: true }), /本地发布文件已改变/)
  assert.equal(mutations(f.calls.slice(offset)).length, 0)
})

test("推送成功后网络断开，重试会先核对远端标签再复用已经验证的文件", (t) => {
  const f = fixture(t)
  assert.throws(
    () =>
      f.publish(
        {},
        {
          pushSource: () => {
            throw new Error("network interrupted")
          },
        }
      ),
    /network interrupted/
  )
  assert.equal(mutations(f.calls).length, 0)
  const offset = f.calls.length
  f.publish(
    { publish: true },
    { remoteTag: true, pushSource: () => assert.fail("已经推送过标签") }
  )
  const retry = f.calls.slice(offset)
  assert.ok(retry.some(({ args }) => args[0] === "ls-remote"))
  assert.ok(
    !retry.some(
      ({ args }) => args.includes("tauri") || args.includes("install")
    )
  )
  assert.deepEqual(mutations(retry).map(operation), ["POST", ...FILES, "PATCH"])
})

test("内置公钥不匹配时在构建和推送前终止", (t) => {
  const f = fixture(t)
  f.write(
    "src-tauri/tauri.conf.json",
    JSON.stringify({
      version: VERSION,
      plugins: { updater: { pubkey: "other" } },
    })
  )
  assert.throws(
    () => f.publish({}, { pushSource: () => assert.fail() }),
    /内置公钥/
  )
  assert.ok(!f.calls.some(({ args }) => args[0] === "install"))
  assert.equal(mutations(f.calls).length, 0)
})

test("发布前的测试、两版构建或签名校验任一失败都不调用推送", (t) => {
  for (const [program, step] of [
    ...[
      "format:check",
      "lint",
      "typecheck",
      "test",
      "build",
      "test:ui",
      "test:desktop",
      "test:desktop:lifecycle",
      "test:desktop:update",
      "src-tauri/tauri.windows.basic.conf.json",
      "src-tauri/tauri.windows.full.conf.json",
    ].map((name) => ["pnpm", name]),
    ...["fmt", "clippy", "test", "build"].map((name) => ["cargo", name]),
    ["verify", "signatures"],
  ]) {
    const f = fixture(t, {
      fail: (cmd, args) => cmd === program && args.includes(step),
    })
    let pushed = false
    assert.throws(
      () =>
        f.publish(
          {},
          {
            pushSource: () => {
              pushed = true
            },
            verifyInstallers: () => {
              assert.equal(step, "signatures")
              throw new Error("simulated verification failure")
            },
          }
        ),
      /simulated/
    )
    assert.equal(pushed, false, step)
    assert.equal(mutations(f.calls).length, 0)
  }
})

test("向导完成所有检查和两版验签后才推送已测提交，先推送再创建草稿", (t) => {
  const f = fixture(t)
  let verified = false
  let pushed = false
  f.publish(
    {},
    {
      verifyInstallers: (_dir, names) => {
        assert.deepEqual(names, [ASSET, FULL_ASSET])
        verified = true
      },
      pushSource: (commit) => {
        assert.equal(commit, COMMIT)
        assert.equal(verified, true)
        for (const check of [
          "test",
          "test:ui",
          "test:desktop",
          "test:desktop:lifecycle",
          "test:desktop:update",
        ]) {
          assert.ok(
            f.calls.some(
              ({ command, args }) => command === "pnpm" && args[0] === check
            )
          )
        }
        assert.equal(
          f.calls.find(
            ({ command, args }) => command === "cargo" && args[0] === "test"
          ).options.env.RUST_TEST_THREADS,
          "2"
        )
        assert.equal(
          f.calls.filter(({ args }) => args.includes("tauri")).length,
          2
        )
        assert.equal(mutations(f.calls).length, 0)
        pushed = true
      },
    }
  )
  assert.equal(pushed, true)
  assert.deepEqual(mutations(f.calls).map(operation), ["POST", ...FILES])
})

test("版本参数拒绝注入、路径和不合法预发布编号", () => {
  for (const tag of [
    "",
    "v01.2.0",
    "v1.0.0-beta.01",
    "v1.0.0;echo",
    "../v1.0.0",
  ]) {
    assert.throws(() => parseArguments(["--tag", tag]))
  }
  assert.deepEqual(
    parseArguments(["--", "--tag", "v1.0.0-beta.1", "--dry-run"]),
    {
      tag: "v1.0.0-beta.1",
      dryRun: true,
      help: false,
    }
  )
  assert.throws(() => parseArguments(["--tag", TAG, "--skip-checks"]))
})

test("M1 在原生兼容完成前明确阻止发布", () => {
  assert.throws(() => assertPlatform("darwin", "arm64"), /历史密码保护/)
  assert.throws(() => assertPlatform("linux", "x64"), /Windows x64/)
})

test("子进程参数不经过 shell 展开", () => {
  const literal = 'a b;$(echo secret)&quote"'
  assert.equal(
    execute(
      process.execPath,
      ["-e", "process.stdout.write(process.argv[1])", literal],
      { capture: true }
    ),
    literal
  )
})

test("测试和普通子进程不会继承发布私钥和密码，API 请求正文按原样传入", () => {
  const input = '临时说明\n含有 $ 和引号 "\n'
  assert.equal(
    execute(
      process.execPath,
      [
        "-e",
        `
    if (process.env.TAURI_SIGNING_PRIVATE_KEY || process.env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD) process.exit(1)
    process.stdin.pipe(process.stdout)
  `,
      ],
      {
        capture: true,
        raw: true,
        input,
        env: {
          TAURI_SIGNING_PRIVATE_KEY: "fixture-only",
          TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "fixture-only",
        },
      }
    ),
    input
  )
})

test("Tauri 临时签名可验证，拒绝不同的版本、内容及签名", (t) => {
  const f = fixture(t)
  const cli = fileURLToPath(
    new URL("../node_modules/@tauri-apps/cli/tauri.js", import.meta.url)
  )
  const signer = (...args) =>
    execute(process.execPath, [cli, "signer", ...args], {
      cwd: f.root,
      capture: true,
    })
  const key = path.join(f.root, "fixture.key")
  signer("generate", "--ci", "--write-keys", key)
  const publicKey = readFileSync(key + ".pub", "utf8")
  for (const name of [ASSET, FULL_ASSET]) {
    f.write(name, name)
    signer(
      "sign",
      "--private-key-path",
      key,
      "--app-version",
      VERSION,
      path.join(f.root, name)
    )
  }
  const verify = (version = VERSION) =>
    verifyInstallers(f.root, [ASSET, FULL_ASSET], version, publicKey)
  verify()
  assert.throws(() => verify("0.2.1"), /签名版本/)
  f.write(FULL_ASSET, "changed")
  assert.throws(() => verify(), /签名校验失败/)
  f.write(FULL_ASSET + ".sig", "invalid")
  assert.throws(() => verify(), /签名/)
})

test(
  "签名配置只添加共用公钥和签名开关，不给基础版混入完整版资源",
  {
    skip: process.platform !== "win32",
  },
  (t) => {
    const root = mkdtempSync(
      path.join(os.tmpdir(), "arcrecall-signing-config-")
    )
    t.after(() => rmSync(root, { recursive: true, force: true }))
    mkdirSync(path.join(root, "scripts"))
    mkdirSync(path.join(root, "src-tauri"))
    const script = path.join(root, "scripts", "prepare-updater-config.ps1")
    writeFileSync(
      script,
      readFileSync(new URL("./prepare-updater-config.ps1", import.meta.url))
    )
    const pubkey = Buffer.from(
      `untrusted comment: test key\n${Buffer.alloc(42).toString("base64")}\n`
    ).toString("base64")
    const result = spawnSync(
      "powershell.exe",
      ["-NoProfile", "-ExecutionPolicy", "Bypass", "-File", script],
      {
        encoding: "utf8",
        windowsHide: true,
        env: {
          ...process.env,
          TAURI_UPDATER_PUBLIC_KEY: pubkey,
          TAURI_SIGNING_PRIVATE_KEY: "unused-test-key",
        },
      }
    )
    assert.equal(result.status, 0, result.stderr)
    const config = JSON.parse(
      readFileSync(
        path.join(root, "src-tauri", "tauri.updater.release.conf.json"),
        "utf8"
      ).replace(/^\uFEFF/, "")
    )
    assert.deepEqual(config.bundle, { createUpdaterArtifacts: true })
    assert.equal(config.plugins.updater.pubkey, pubkey)
  }
)

for (const [name, overrides, expected] of [
  ["非发布者", { login: "collaborator" }, /不是发布者/],
  ["未提交源码", { dirty: true }, /未提交改动/],
  ["HEAD 与标签不一致", { tagCommit: "b".repeat(40) }, /HEAD/],
  ["远端标签不一致", { remoteCommit: "b".repeat(40) }, /远端标签/],
  [
    "已发布版本",
    { release: { tag_name: TAG, draft: false, prerelease: false, assets: [] } },
    /已正式发布/,
  ],
]) {
  test(`${name}在构建和远端写入之前终止`, (t) => {
    const f = fixture(t, overrides)
    assert.throws(() => f.publish(), expected)
    assert.equal(mutations(f.calls).length, 0)
    assert.ok(
      !f.calls.some(
        ({ command, args }) => command === "pnpm" && args[0] === "install"
      )
    )
  })
}

test("dry-run 只做预检查，不安装、构建或上传", (t) => {
  for (const publish of [false, true]) {
    const f = fixture(t)
    f.publish({ publish, dryRun: true })
    assert.equal(mutations(f.calls).length, 0)
    assert.ok(
      !f.calls.some(
        ({ command, args }) => command === "pnpm" && args[0] === "install"
      )
    )
  }
})

test("自动发布参数可以单独交给向导，本地打包与自动发布不能混用", () => {
  assert.equal(
    parseArguments(["--publish"], { requireTag: false }).publish,
    true
  )
  assert.throws(() => parseArguments(["--publish"]), /指定版本/)
  assert.throws(
    () => parseArguments(["--tag", TAG, "--publish", "--package-only"]),
    /不能/
  )
})

test("仅本地打包生成两版安装包、各自签名和基础版更新清单，不访问 GitHub", (t) => {
  const f = fixture(t, {
    login: "someone",
    remoteCommit: "b".repeat(40),
    tagCommit: "c".repeat(40),
  })
  const output = f.publish({ packageOnly: true })
  assert.deepEqual(
    readdirSync(output).sort(),
    [
      ASSET,
      `${ASSET}.sig`,
      FULL_ASSET,
      `${FULL_ASSET}.sig`,
      "latest.json",
    ].sort()
  )
  const manifest = JSON.parse(
    readFileSync(path.join(output, "latest.json"), "utf8")
  )
  assert.equal(manifest.version, VERSION)
  assert.equal(
    manifest.platforms["windows-x86_64"].signature,
    "basic-signature"
  )
  assert.ok(manifest.platforms["windows-x86_64"].url.endsWith(`/${ASSET}`))
  for (const [edition, name] of [
    ["basic", ASSET],
    ["full", FULL_ASSET],
  ]) {
    assert.equal(
      readFileSync(path.join(output, name), "utf8"),
      `fresh ${edition} installer`
    )
    assert.equal(
      readFileSync(path.join(output, `${name}.sig`), "utf8"),
      `${edition}-signature\n`
    )
  }
  const builds = f.calls.filter(
    ({ command, args }) => command === "pnpm" && args.includes("tauri")
  )
  assert.equal(builds.length, 2)
  for (const [index, edition] of ["basic", "full"].entries()) {
    assert.ok(
      builds[index].args.includes(
        `src-tauri/tauri.windows.${edition}.conf.json`
      )
    )
    assert.ok(
      builds[index].args.includes("src-tauri/tauri.updater.release.conf.json")
    )
  }
  assert.ok(!f.calls.some(({ command }) => command === "gh"))
  assert.ok(
    !f.calls.some(
      ({ command, args }) =>
        command === "git" &&
        ["ls-remote", "push", "tag", "commit"].includes(args[0])
    )
  )
  for (const check of ["clippy", "test"]) {
    assert.equal(
      f.calls.find(
        ({ command, args }) => command === "cargo" && args[0] === check
      ).options.env.CARGO_TARGET_DIR,
      path.join(f.root, "target", "local-release")
    )
  }
})

test("自动发布必须等两版安装包、两份签名和清单全部上传并验证通过", (t) => {
  const f = fixture(t)
  f.publish({ publish: true })
  const writes = mutations(f.calls)
  assert.deepEqual(writes.map(operation), ["POST", ...FILES, "PATCH"])
  assert.equal(JSON.parse(writes[0].options.input).draft, true)
  assert.match(writes.at(-1).args[1], /\/releases\/1$/)
  assert.deepEqual(JSON.parse(writes.at(-1).options.input), {
    draft: false,
    make_latest: "true",
  })
})

test("自动发布 beta 保留预发布标记且不设为 Latest", (t) => {
  const f = fixture(t, { version: "0.2.0-beta.1" })
  f.publish({ publish: true })
  const writes = mutations(f.calls)
  assert.equal(JSON.parse(writes[0].options.input).prerelease, true)
  assert.equal(JSON.parse(writes.at(-1).options.input).make_latest, "false")
})

test("任一附件上传失败都不正式发布，并保留完整本地产物", (t) => {
  for (const name of [ASSET, FULL_ASSET, "latest.json"]) {
    const f = fixture(t, {
      fail: (command, args) =>
        command === "gh" &&
        isUpload(args) &&
        args.some((arg) => arg.endsWith(name)),
    })
    assert.throws(() => f.publish({ publish: true }), /simulated/)
    assert.ok(!mutations(f.calls).some(({ args }) => args.includes("PATCH")))
    const output = path.join(
      f.root,
      "artifacts",
      readdirSync(path.join(f.root, "artifacts"))[0]
    )
    assert.equal(
      JSON.parse(readFileSync(path.join(output, "latest.json"), "utf8"))
        .version,
      VERSION
    )
  }
})

test("任一远端附件哈希、大小或上传状态不正确都保留草稿", (t) => {
  for (const name of [
    ASSET,
    `${ASSET}.sig`,
    FULL_ASSET,
    `${FULL_ASSET}.sig`,
    "latest.json",
  ]) {
    for (const [field, value] of [
      ["digest", "sha256:wrong"],
      ["size", 0],
      ["state", "new"],
    ]) {
      const f = fixture(t, {
        changeAsset: (asset) => {
          if (asset.name === name) asset[field] = value
        },
      })
      assert.throws(() => f.publish({ publish: true }), /完整性校验/)
      assert.ok(!mutations(f.calls).some(({ args }) => args.includes("PATCH")))
    }
  }
})

test("上传期间草稿被替换或公开时停止自动发布", (t) => {
  for (const afterUpload of [
    (release) => {
      release.id = 2
    },
    (release) => {
      release.draft = false
    },
  ]) {
    const f = fixture(t, { afterUpload })
    assert.throws(() => f.publish({ publish: true }), /草稿或源码已变化/)
    assert.ok(!mutations(f.calls).some(({ args }) => args.includes("PATCH")))
  }
})

test("发布结果不确定时不报成功", (t) => {
  const uncertain = fixture(t, { unconfirmedPublish: true })
  assert.throws(() => uncertain.publish({ publish: true }), /未能确认/)
})

for (const [version, prerelease] of [
  ["0.2.0-beta.1", false],
  [VERSION, true],
]) {
  test(`${version} 与草稿预发布标记不匹配时在构建前终止`, (t) => {
    for (const dryRun of [false, true]) {
      const f = fixture(t, {
        version,
        release: {
          tag_name: `v${version}`,
          draft: true,
          prerelease,
          assets: [],
        },
      })
      assert.throws(() => f.publish({ dryRun }), /Pre-release/)
      assert.equal(mutations(f.calls).length, 0)
      assert.ok(
        !f.calls.some(
          ({ command, args }) => command === "pnpm" && args[0] === "install"
        )
      )
    }
  })
}

test("正确标记的 beta 草稿可复用", (t) => {
  const version = "0.2.0-beta.1"
  const existing = fixture(t, {
    version,
    release: {
      tag_name: `v${version}`,
      draft: true,
      prerelease: true,
      assets: [],
    },
  })
  existing.publish()
  assert.deepEqual(
    mutations(existing.calls).map(operation),
    FILES.map((name) => name.replace(VERSION, version))
  )
})

test("构建期间取消 beta 草稿的预发布标记会阻止上传", (t) => {
  const version = "0.2.0-beta.1"
  const release = {
    tag_name: `v${version}`,
    draft: true,
    prerelease: true,
    assets: [],
  }
  const f = fixture(t, {
    version,
    release,
    changedRelease: { ...release, prerelease: false },
  })
  assert.throws(() => f.publish(), /Pre-release/)
  assert.ok(
    f.calls.some(
      ({ command, args }) => command === "pnpm" && args.includes("tauri")
    )
  )
  assert.equal(mutations(f.calls).length, 0)
})

test("校验或构建失败不会创建 Release", (t) => {
  for (const fail of [
    (command, args) => command === "cargo" && args[0] === "test",
    (command, args) => command === "pnpm" && args.includes("tauri"),
    (command, args) =>
      command === "pnpm" &&
      args.includes("src-tauri/tauri.windows.full.conf.json"),
  ]) {
    const f = fixture(t, { fail })
    assert.throws(() => f.publish(), /simulated/)
    assert.equal(mutations(f.calls).length, 0)
  }
})

test("缺失签名时不能使用上一次构建残留的签名", (t) => {
  const f = fixture(t, { missingSignature: true })
  f.write(
    `target/local-release/x86_64-pc-windows-msvc/release/bundle/nsis/ArcRecall_${VERSION}_x64-setup.exe.sig`,
    "stale signature"
  )
  assert.throws(() => f.publish(), /ENOENT/)
  assert.equal(mutations(f.calls).length, 0)
})

test("完整版缺失或签名为空时不能沿用基础版签名或上传不完整产物", (t) => {
  for (const overrides of [
    { missingSignature: "full" },
    { emptySignature: "basic" },
    { emptySignature: "full" },
  ]) {
    const f = fixture(t, overrides)
    assert.throws(() => f.publish(), /ENOENT|签名为空/)
    assert.equal(mutations(f.calls).length, 0)
  }
})

test("草稿中任一版本的安装包或签名已存在时在构建之前停止", (t) => {
  for (const name of [
    ASSET,
    `${ASSET}.sig`,
    FULL_ASSET,
    `${FULL_ASSET}.sig`,
    `ArcRecall_${VERSION}_x64-setup.exe`,
    `ArcRecall_${VERSION}_x64-setup.exe.sig`,
  ]) {
    const f = fixture(t, {
      release: {
        tag_name: TAG,
        draft: true,
        prerelease: false,
        assets: [{ name }],
      },
    })
    assert.throws(() => f.publish(), /同名/)
    assert.equal(mutations(f.calls).length, 0)
    assert.ok(!f.calls.some(({ args }) => args.includes("tauri")))
    assert.ok(
      !f.calls.some(
        ({ command, args }) => command === "pnpm" && args[0] === "install"
      )
    )
  }
})

test("构建过程中 Release 状态变化会阻止上传", (t) => {
  const f = fixture(t, {
    changedRelease: {
      tag_name: TAG,
      draft: true,
      prerelease: false,
      assets: [],
    },
  })
  assert.throws(() => f.publish(), /Release 已变化/)
  assert.equal(mutations(f.calls).length, 0)
})

test("成功构建只创建草稿，安装包先于更新清单上传", (t) => {
  const f = fixture(t)
  f.publish()
  const writes = mutations(f.calls)
  assert.deepEqual(writes.map(operation), ["POST", ...FILES])
  assert.ok(writes[0].args.includes("--input"))
  const body = JSON.parse(writes[0].options.input)
  assert.equal(body.draft, true)
  assert.equal(body.tag_name, TAG)
  assert.equal(body.target_commitish, COMMIT)
  assert.match(body.body, /Release notes with `code` and \$literal/)
  const manifest = JSON.parse(readFileSync(writes.at(-1).args.at(-1), "utf8"))
  assert.equal(manifest.version, VERSION)
  assert.equal(
    manifest.platforms["windows-x86_64"].signature,
    "basic-signature"
  )
  assert.ok(
    manifest.platforms["windows-x86_64"].url.endsWith(`/${TAG}/${ASSET}`)
  )
})

test("追加 Windows 产物保留同一草稿的 macOS 更新入口", (t) => {
  const f = fixture(t, {
    release: {
      tag_name: TAG,
      draft: true,
      prerelease: false,
      assets: [{ name: "latest.json" }, { name: "Mac.dmg" }],
    },
    manifest: { version: VERSION, platforms: { "darwin-aarch64": MAC_ENTRY } },
  })
  f.publish()
  const writes = mutations(f.calls)
  assert.deepEqual(writes.map(operation), [
    ...FILES.slice(0, 4),
    "DELETE",
    "latest.json",
  ])
  assert.match(writes[4].args[1], /\/assets\/77$/)
  const manifest = JSON.parse(readFileSync(writes.at(-1).args.at(-1), "utf8"))
  assert.deepEqual(manifest.platforms["darwin-aarch64"], MAC_ENTRY)
})

test("更新清单拒绝跨版本合并、损坏的平台数据和空签名", () => {
  const next = {
    version: VERSION,
    notes: "notes",
    signature: "signature",
    assetName: ASSET,
  }
  assert.throws(
    () => mergeUpdaterManifest({ version: "0.1.0", platforms: {} }, next),
    /版本/
  )
  assert.throws(
    () =>
      mergeUpdaterManifest({ version: VERSION, platforms: { mac: {} } }, next),
    /不完整/
  )
  assert.throws(
    () => mergeUpdaterManifest(undefined, { ...next, signature: " " }),
    /签名为空/
  )
})

test("更新清单必须是对象，platforms 和各平台条目不能是数组或标量", () => {
  const next = {
    version: VERSION,
    notes: "notes",
    signature: "signature",
    assetName: ASSET,
  }
  for (const previous of [
    null,
    false,
    0,
    "",
    [],
    ...[null, [], 7, "platforms"].map((platforms) => ({
      version: VERSION,
      platforms,
    })),
    ...[null, [], true, "entry"].map((entry) => ({
      version: VERSION,
      platforms: { "darwin-aarch64": entry },
    })),
  ]) {
    assert.throws(() => mergeUpdaterManifest(previous, next), /latest.json/)
  }
})

test("更新清单拒绝类型错误、空白签名和无效下载地址", () => {
  const next = {
    version: VERSION,
    notes: "notes",
    signature: "signature",
    assetName: ASSET,
  }
  for (const entry of [
    { ...MAC_ENTRY, url: 123 },
    { ...MAC_ENTRY, signature: true },
    { ...MAC_ENTRY, signature: " \n" },
    ...[
      "",
      "invalid",
      "/relative/path",
      "http://example.com/mac.tar.gz",
      "file:///tmp/mac.tar.gz",
      "https:example.com/mac.tar.gz",
      "https://",
      "https://example.com:invalid/file",
      "https://user:password@example.com/file",
      " https://example.com/file",
      "https://exa\nmple.com/file",
    ].map((url) => ({ ...MAC_ENTRY, url })),
  ]) {
    assert.throws(
      () =>
        mergeUpdaterManifest(
          { version: VERSION, platforms: { "darwin-aarch64": entry } },
          next
        ),
      /latest.json/
    )
  }
})

test("有效 HTTPS 下载地址和其他平台信息保持不变", () => {
  const entry = {
    ...MAC_ENTRY,
    url: "https://downloads.example.com:8443/mac%20app.tar.gz?version=0.2.0",
  }
  const previous = { version: VERSION, platforms: { "darwin-aarch64": entry } }
  const merged = mergeUpdaterManifest(previous, {
    version: VERSION,
    notes: "notes",
    signature: "signature",
    assetName: ASSET,
  })
  assert.deepEqual(merged.platforms["darwin-aarch64"], entry)
  assert.deepEqual(Object.keys(previous.platforms), ["darwin-aarch64"])
})

test("下载到损坏清单时不上传任何资产", (t) => {
  for (const manifest of [
    null,
    {
      version: VERSION,
      platforms: { "darwin-aarch64": { url: 123, signature: true } },
    },
  ]) {
    const f = fixture(t, {
      release: {
        tag_name: TAG,
        draft: true,
        prerelease: false,
        assets: [{ name: "latest.json" }],
      },
      manifest,
    })
    assert.throws(() => f.publish(), /latest.json/)
    assert.equal(mutations(f.calls).length, 0)
  }
})
