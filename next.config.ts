import type { NextConfig } from "next"

const nextConfig: NextConfig = {
  ...(process.env.NODE_ENV === "production" ? { output: "export" } : {}),
  // Windows desktop builds run PostCSS inside Node to avoid a loopback handshake.
  ...(process.platform === "win32"
    ? { experimental: { turbopackPluginRuntimeStrategy: "workerThreads" } }
    : {}),
  images: {
    unoptimized: true,
  },
}

export default nextConfig
