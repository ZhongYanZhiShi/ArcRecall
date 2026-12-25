import path from "node:path"

// gh runs synchronously. Poll reads after an ambiguous response instead of
// repeating a draft creation or publication that may already have succeeded.
const pause = (ms) =>
  Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, ms)
const delays = [0, 1000, 2000, 4000, 8000, 15000]

export function uploadRelease({
  run,
  repo,
  tag,
  commit,
  notes,
  output,
  files,
  draft,
  resumeId,
  previousManifest,
  publish,
  assertSource,
  remember,
  find,
  log,
  sleep = pause,
}) {
  const endpoint = `repos/${repo}/releases`
  const prerelease = tag.includes("-")
  const api = (url, method, body) =>
    JSON.parse(
      run(
        "gh",
        [
          "api",
          url,
          ...(method
            ? [
                "--method",
                method,
                "-H",
                "Content-Type: application/json",
                "--input",
                "-",
              ]
            : []),
        ],
        { capture: true, timeout: 30000, input: JSON.stringify(body) }
      )
    )

  function poll(label, read, ready) {
    let cause
    for (const delay of delays) {
      if (delay) {
        log(`${label}，${delay / 1000} 秒后重新查询。`)
        sleep(delay)
      }
      let value
      try {
        value = read()
      } catch (error) {
        cause = error
        continue
      }
      if (value && ready(value)) return value
    }
    throw new Error(`${label}。未能确认 GitHub 状态，已保留本地产物。`, {
      cause,
    })
  }

  if (!draft && !resumeId) {
    try {
      draft = api(endpoint, "POST", {
        tag_name: tag,
        target_commitish: commit,
        name: `ArcRecall ${tag}`,
        body: notes,
        draft: true,
        prerelease,
      })
    } catch {
      // A dropped response does not tell us whether GitHub created the draft.
    }
    if (!Number.isSafeInteger(draft?.id) || draft.id <= 0)
      draft = poll(
        "未能确认草稿创建结果",
        find,
        (item) => Number.isSafeInteger(item.id) && item.id > 0
      )
  }
  const id = resumeId ?? draft?.id
  if (!Number.isSafeInteger(id) || id <= 0)
    throw new Error("无法确认原草稿 ID。")
  const url = `${endpoint}/${id}`
  const read = () => api(url)
  const check = (value, published = false) => {
    if (
      value.id !== id ||
      (value.tag_name != null && value.tag_name !== tag) ||
      (value.prerelease != null && value.prerelease !== prerelease) ||
      (!published && value.draft === false)
    )
      throw new Error("草稿或源码已变化，停止操作。")
    return (
      value.tag_name === tag &&
      value.prerelease === prerelease &&
      typeof value.draft === "boolean" &&
      Array.isArray(value.assets)
    )
  }
  // Persist the returned ID immediately. The first GET validates the tag and
  // draft state before we write any assets, even for a partial POST response.
  remember(id)
  log(`已锁定 ${tag} 的 GitHub 草稿 ID ${id}。`)

  // Upload to this exact draft, even while the tag lookup and release list lag.
  function status(value, file) {
    const found = value.assets.filter((asset) => asset.name === file.name)
    if (found.length > 1) throw new Error(`草稿中存在重复附件：${file.name}`)
    const asset = found[0]
    if (!asset) return "missing"
    if (asset.state !== "uploaded" || !asset.digest) return "pending"
    if (asset.size === file.size && asset.digest === file.digest)
      return "verified"
    if (
      file.name === "latest.json" &&
      previousManifest &&
      asset.id === previousManifest.id &&
      asset.digest === previousManifest.digest
    )
      return "replace"
    throw new Error(`草稿附件 ${file.name} 未通过完整性校验，拒绝覆盖。`)
  }

  function upload(file) {
    let lastError
    for (let attempt = 0; attempt < 3; attempt++) {
      const value = poll("正在确认草稿", read, check)
      const state = status(value, file)
      if (state === "verified") {
        log(`远端附件已通过校验，跳过：${file.name}`)
        return
      }
      let removeId = state === "replace" ? previousManifest.id : undefined
      if (state === "pending") {
        // GitHub can leave a zero-byte starter after a 502. Never touch an
        // in-flight upload we found before trying this file ourselves.
        const asset = value.assets.find((item) => item.name === file.name)
        if (
          lastError?.httpStatus !== 502 ||
          asset.state !== "starter" ||
          asset.size !== 0 ||
          asset.digest ||
          !Number.isSafeInteger(asset.id) ||
          asset.id <= 0
        )
          break
        removeId = asset.id
        log(`清理本次上传失败留下的空附件：${file.name}`)
      }
      if (removeId) {
        run(
          "gh",
          ["api", `${endpoint}/assets/${removeId}`, "--method", "DELETE"],
          { capture: true, timeout: 30000 }
        )
      }
      log(`正在上传 ${file.name}（第 ${attempt + 1} 次）。`)
      try {
        run(
          "gh",
          [
            "api",
            `https://uploads.github.com/${url}/assets?name=${encodeURIComponent(file.name)}`,
            "--method",
            "POST",
            "-H",
            "Content-Type: application/octet-stream",
            "--input",
            path.join(output, file.name),
          ],
          { capture: true }
        )
        lastError = undefined
        break
      } catch (error) {
        lastError = error
        log(`${file.name} 上传中断，将核对远端后只补传缺失附件。`)
        sleep(2000 * (attempt + 1))
      }
    }
    poll(
      `${file.name} 完整性校验未完成${lastError ? "：" + lastError.message : ""}`,
      read,
      (value) => check(value) && status(value, file) === "verified"
    )
  }

  // The manifest must never point to an installer that has not been verified.
  for (const file of files) upload(file)
  const complete = (value) =>
    files.every((file) => status(value, file) === "verified")
  poll(
    "五个附件完整性校验未完成",
    read,
    (value) => check(value) && complete(value)
  )
  if (!publish) return
  assertSource()
  try {
    api(url, "PATCH", { draft: false, make_latest: String(!prerelease) })
  } catch {
    log("未收到发布确认，正在按原草稿 ID 核对。")
  }
  poll(
    "未能确认正式发布结果",
    read,
    (value) => check(value, true) && !value.draft && complete(value)
  )
}
