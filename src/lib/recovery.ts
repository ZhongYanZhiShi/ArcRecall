import { notifyTaskCompletion } from "./task-notification"
import { invoke } from "@tauri-apps/api/core"

import { createAsyncRefreshCache } from "@/lib/async-refresh-cache"
import { isDesktopRuntime } from "@/lib/runtime"
import { openRememberingDirectory } from "@/lib/file-dialog"

export type ArchiveFormat =
  | "sevenZip"
  | "zip"
  | "rar3"
  | "rar5"
  | "tar"
  | "gzip"
  | "xz"
export type RecoveryComputeMode = "gpuPreferred" | "cpuOnly"
export type RecoveryComputeDevice = "gpu" | "cpu"
export type RecoveryFailureKind =
  | "invalidArchive"
  | "unsupportedFormat"
  | "missingTool"
  | "notFound"
  | "io"
  | "process"
  | "other"

export type RecoveryMethodCapability = {
  id: string
  label: string
  device: RecoveryComputeDevice
  supported: boolean
  available: boolean
  optional: boolean
  message: string
}

export type RecoveryCapabilities = {
  gpuAvailable: boolean
  cpuAvailable: boolean
  methods: RecoveryMethodCapability[]
}

export type RecoveryPhase =
  | "preparing"
  | "verifying"
  | "converting"
  | "hashcat"
  | "john"
  | "internal"
  | "extracting"
  | "recursive"
  | "savingRecord"
  | "completed"
  | "exhausted"
  | "cancelled"
  | "failed"

export type ArchiveAnalysis = {
  archivePath: string
  fileName: string
  format: ArchiveFormat
  formatLabel: string
  fileSize: number
  volumeCount: number
  suggestedOutputDirectory: string
}

export type RecoveryTaskEvent = {
  sequence: number
  elapsedMs: number
  phase: RecoveryPhase
  engine: string | null
  message: string
  archivePath: string | null
  recursiveDepth: number
  attemptedCount: number | null
  totalCount: number | null
  scannedFileCount: number | null
}

export type ArchiveTreeNode = {
  path: string
  parent: string | null
  output: string | null
  state: "success" | "skipped" | "failed" | "pending"
  message: string
}

export type RecoveryTaskStatus = {
  archiveTree?: ArchiveTreeNode[]
  dictionaryGroup?: string | null
  taskId: string
  phase: RecoveryPhase
  running: boolean
  completed: boolean
  success: boolean
  cancelled: boolean
  failureKind: RecoveryFailureKind | null
  failurePhase: RecoveryPhase | null
  dictionaryProgress?: {
    currentIndex: number | null
    candidate: string | null
    percent: number | null
    batch: boolean
  } | null
  hashcatProgress?: {
    completed: number
    total: number
    hashesPerSecond: number
    remainingSeconds: number | null
    temperatureCelsius: number | null
  } | null
  gpuStarted: boolean
  archivePath: string
  archiveFormat: ArchiveFormat
  archiveFormatLabel: string
  engine: string | null
  message: string
  saveWarning?: string
  candidateCount: number
  attemptedCount: number
  startedAtMs: number
  elapsedMs: number
  recoveredPassword: string | null
  outputDirectory: string
  computeMode: RecoveryComputeMode
  recursiveEnabled: boolean
  recursiveMaxDepth?: number
  recursiveDepth: number
  currentArchivePath: string | null
  currentArchiveFormatLabel?: string | null
  nestedArchiveCount: number
  extractedNestedArchiveCount: number
  skippedNestedArchiveCount: number
  scannedFileCount: number
  rootExtractionCompleted: boolean
  depthLimitReached: boolean
  countLimitReached: boolean
  completedArchivePaths?: string[]
  skippedArchivePaths?: string[]
  pendingArchivePaths?: string[]
  scanInterrupted?: boolean
  budgetLimitReached?: boolean
  skippedScanDirectories?: string[]
  contentDirectories?: string[]
  timings?: {
    operation:
      | "fingerprint"
      | "preflight"
      | "verification"
      | "extraction"
      | "scan"
    durationMs: number
  }[]
  events: RecoveryTaskEvent[]
}

export type RecoveryStartRequest = {
  checkpointId?: string
  dictionaryGroup?: string | null
  queueEntryId?: number
  rescanTaskId?: string
  archivePath: string
  outputDirectory?: string | null
  knownPassword?: string | null
  avoidOutputCollision?: boolean
  recursive?: boolean
  computeMode?: RecoveryComputeMode
}

export type RecoveryCheckpoint = {
  id: string
  archivePath: string
  outputDirectory: string
  createdAtMs: number
  candidateCount: number
  completedCandidates: number
  computeMode: RecoveryComputeMode
  recursive: boolean
  engine: string | null
  busy: boolean
  error: string | null
}

export async function listRecoveryCheckpoints(): Promise<RecoveryCheckpoint[]> {
  requireDesktopRuntime()
  return invoke("recovery_checkpoints")
}

export async function deleteRecoveryCheckpoint(id: string): Promise<void> {
  requireDesktopRuntime()
  return invoke("recovery_checkpoint_delete", { id })
}

function requireDesktopRuntime(): void {
  if (!isDesktopRuntime()) {
    throw new Error("归档恢复需要在 ArcRecall 桌面版中运行。")
  }
}

export async function pickArchivePath(): Promise<string | null> {
  requireDesktopRuntime()
  const selected = await openRememberingDirectory("extract-source", {
    multiple: false,
    directory: false,
    title: "选择待分析文件",
    filters: [
      {
        name: "所有文件（按内容识别）",
        extensions: ["*"],
      },
    ],
  })
  return typeof selected === "string" ? selected : null
}

export async function pickOutputDirectory(): Promise<string | null> {
  requireDesktopRuntime()
  const selected = await openRememberingDirectory("extract-output", {
    multiple: false,
    directory: true,
    title: "选择输出目录",
  })
  return typeof selected === "string" ? selected : null
}

export async function analyzeArchive(path: string): Promise<ArchiveAnalysis> {
  requireDesktopRuntime()
  return invoke<ArchiveAnalysis>("archive_analyze", { path })
}

async function probeRecoveryCapabilities(): Promise<RecoveryCapabilities> {
  if (!isDesktopRuntime()) {
    return {
      gpuAvailable: false,
      cpuAvailable: false,
      methods: [
        {
          id: "hashcatGpu",
          label: "Hashcat GPU",
          device: "gpu",
          supported: true,
          available: false,
          optional: false,
          message: "浏览器预览不包含桌面计算设备。",
        },
        {
          id: "hashcatCpu",
          label: "Hashcat CPU",
          device: "cpu",
          supported: true,
          available: false,
          optional: true,
          message: "浏览器预览不包含桌面计算设备。",
        },
        {
          id: "johnCpu",
          label: "John CPU",
          device: "cpu",
          supported: true,
          available: false,
          optional: false,
          message: "浏览器预览不包含桌面引擎。",
        },
        {
          id: "sevenZipCpu",
          label: "7-Zip CPU",
          device: "cpu",
          supported: true,
          available: false,
          optional: false,
          message: "浏览器预览不包含桌面引擎。",
        },
      ],
    }
  }
  return invoke<RecoveryCapabilities>("recovery_capabilities")
}

const recoveryCapabilities = createAsyncRefreshCache(probeRecoveryCapabilities)

export function getRecoveryCapabilities(): Promise<RecoveryCapabilities> {
  return recoveryCapabilities.get()
}

export function refreshRecoveryCapabilities(): Promise<RecoveryCapabilities> {
  return recoveryCapabilities.refresh()
}

export async function startRecovery(
  request: RecoveryStartRequest
): Promise<RecoveryTaskStatus> {
  requireDesktopRuntime()
  return invoke<RecoveryTaskStatus>("recovery_start", { request })
}

export async function getRecoveryStatus(
  taskId?: string
): Promise<RecoveryTaskStatus | null> {
  requireDesktopRuntime()
  const status = await invoke<RecoveryTaskStatus | null>("recovery_status", {
    taskId: taskId ?? null,
  })
  if (taskId && status) notifyTaskCompletion(status)
  return status
}

export async function cancelRecovery(taskId: string): Promise<boolean> {
  requireDesktopRuntime()
  return invoke<boolean>("recovery_cancel", { taskId })
}

export async function openOutputDirectory(path: string): Promise<void> {
  requireDesktopRuntime()
  await invoke("open_output_directory", { path })
}

export async function createRepairedArchiveCopy(path: string): Promise<string> {
  requireDesktopRuntime()
  return invoke<string>("archive_repair_copy", { path })
}

export async function pickArchivePaths(): Promise<string[]> {
  requireDesktopRuntime()
  const selected = await openRememberingDirectory("extract-source", {
    multiple: true,
    directory: false,
    title: "选择批次归档",
    filters: [{ name: "所有文件（按内容识别）", extensions: ["*"] }],
  })
  return Array.isArray(selected)
    ? selected
    : typeof selected === "string"
      ? [selected]
      : []
}
