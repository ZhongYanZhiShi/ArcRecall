import { spawnSync } from "node:child_process"

// This probe never sends credentials and never follows redirects.
function probeDirectUpload() {
  const result = spawnSync(
    "curl.exe",
    [
      "--disable",
      "--noproxy",
      "*",
      "--head",
      "--silent",
      "--output",
      "NUL",
      "--write-out",
      "%{http_code}",
      "--connect-timeout",
      "5",
      "--max-time",
      "10",
      "https://uploads.github.com/",
    ],
    { encoding: "utf8", windowsHide: true, timeout: 12_000 }
  )
  return (
    !result.error &&
    result.status === 0 &&
    /^(2\d\d|3\d\d)$/.test(result.stdout.trim())
  )
}

export function uploadOptions(
  env,
  probe = probeDirectUpload,
  log = console.log
) {
  const mode = env.ARC_RELEASE_UPLOAD_ROUTE || "auto"
  if (!["auto", "direct", "proxy"].includes(mode))
    throw new Error("ARC_RELEASE_UPLOAD_ROUTE 必须是 auto、direct 或 proxy。")
  const seconds = Number(env.ARC_RELEASE_UPLOAD_TIMEOUT_SECONDS || 600)
  if (!Number.isInteger(seconds) || seconds < 60 || seconds > 7200)
    throw new Error("ARC_RELEASE_UPLOAD_TIMEOUT_SECONDS 必须是 60–7200 秒。")
  const direct = mode !== "proxy" && probe()
  if (mode === "direct" && !direct)
    throw new Error(
      "GitHub 上传直连探测失败；可设置 ARC_RELEASE_UPLOAD_ROUTE=proxy 使用现有网络配置。"
    )
  log(
    `GitHub 附件上传：${direct ? "直连 uploads.github.com" : "沿用现有代理配置"}，单次超时 ${seconds} 秒。`
  )
  if (!direct) return { timeout: seconds * 1000 }
  const bypass = [
    ...new Set(
      [
        ...(env.NO_PROXY || "").split(","),
        ...(env.no_proxy || "").split(","),
        "uploads.github.com",
      ]
        .map((entry) => entry.trim())
        .filter(Boolean)
    ),
  ].join(",")
  return {
    timeout: seconds * 1000,
    env: { NO_PROXY: bypass, no_proxy: bypass },
  }
}
