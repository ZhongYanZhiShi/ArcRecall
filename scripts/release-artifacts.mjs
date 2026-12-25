import { createHash, createPublicKey, verify } from "node:crypto"
import {
  copyFileSync,
  existsSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmdirSync,
  unlinkSync,
} from "node:fs"
import path from "node:path"

// The Full bundle includes an entire directory. Seed only the resources listed
// in this commit. prepare-engine-bundle.ps1 verifies each digest before use.
function seedEngineCache(root, tree) {
  const cache = "src-tauri/resources/engine-bundle/windows-x86_64"
  const source = path.join(root, cache)
  if (!existsSync(source)) return
  const manifest = path.join(
    tree,
    "third-party/engine-bundle/windows-x86_64/manifest.json"
  )
  for (const { relativePath } of JSON.parse(readFileSync(manifest, "utf8"))
    .resources) {
    const file = path.resolve(source, relativePath)
    if (!file.startsWith(source + path.sep))
      throw new Error("引擎资源路径超出缓存目录。")
    if (!existsSync(file)) continue
    const destination = path.join(tree, cache, path.relative(source, file))
    mkdirSync(path.dirname(destination), { recursive: true })
    copyFileSync(file, destination)
  }
}

// Git for Windows can unregister a worktree but leave pnpm junctions behind.
// Only unlink those junctions and empty directories. Never follow their targets.
function removeModuleLinks(dir) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const file = path.join(dir, entry.name)
    if (entry.isSymbolicLink()) unlinkSync(file)
    else if (entry.isDirectory()) removeModuleLinks(file)
  }
  rmdirSync(dir)
}

export function withReleaseTree(root, run, log, build) {
  const outputRoot = path.join(root, "artifacts")
  mkdirSync(outputRoot, { recursive: true })
  const tree = mkdtempSync(path.join(outputRoot, "rel-"))
  const git = (...args) =>
    run("git", ["-c", "core.longpaths=true", "worktree", ...args])
  git("add", "--detach", tree, "HEAD")
  try {
    seedEngineCache(root, tree)
    return build(tree, outputRoot)
  } finally {
    try {
      git("remove", tree)
      if (lstatSync(tree, { throwIfNoEntry: false })?.isDirectory()) {
        const modules = path.join(tree, "node_modules")
        if (lstatSync(modules, { throwIfNoEntry: false })?.isDirectory())
          removeModuleLinks(modules)
        rmdirSync(tree)
      }
    } catch {
      log(`临时工作树未清理，已保留以便检查：${tree}`)
    }
  }
}

export function describeAssets(output, names) {
  return names.map((name) => {
    const bytes = readFileSync(path.join(output, name))
    if (!bytes.length) throw new Error(`发布文件为空：${name}`)
    return {
      name,
      size: bytes.length,
      digest: "sha256:" + createHash("sha256").update(bytes).digest("hex"),
    }
  })
}

const decode = (value) =>
  Buffer.from(value.trim(), "base64").toString("utf8").trim().split(/\r?\n/)

// Match Tauri's minisign packet and its signed trusted comment. Checking only
// that a .sig exists would let a wrong signing key strand installed clients.
export function verifyInstallers(output, names, version, publicKey) {
  const key = Buffer.from(decode(publicKey)[1] ?? "", "base64")
  if (key.length !== 42 || key.toString("ascii", 0, 2) !== "Ed")
    throw new Error("更新公钥格式错误。")
  const pub = createPublicKey({
    key: Buffer.concat([
      Buffer.from("302a300506032b6570032100", "hex"),
      key.subarray(10),
    ]),
    type: "spki",
    format: "der",
  })
  for (const name of names) {
    const file = path.join(output, name)
    const [, data, comment, globalSignature] = decode(
      readFileSync(file + ".sig", "utf8")
    )
    const packet = Buffer.from(data ?? "", "base64")
    const signature = packet.subarray(10)
    const prefix = "trusted comment: "
    if (
      packet.length !== 74 ||
      !packet.subarray(2, 10).equals(key.subarray(2, 10)) ||
      !comment?.startsWith(prefix) ||
      !comment.endsWith("\tversion:" + version) ||
      !verify(
        null,
        Buffer.concat([signature, Buffer.from(comment.slice(prefix.length))]),
        pub,
        Buffer.from(globalSignature ?? "", "base64")
      )
    )
      throw new Error(`${name} 的签名公钥或签名版本不符。`)
    const algorithm = packet.toString("ascii", 0, 2)
    const bytes = readFileSync(file)
    const message =
      algorithm === "ED"
        ? createHash("blake2b512").update(bytes).digest()
        : bytes
    if (
      !bytes.length ||
      !["ED", "Ed"].includes(algorithm) ||
      !verify(null, message, pub, signature)
    )
      throw new Error(`${name} 的安装包签名校验失败。`)
  }
}
