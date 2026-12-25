"use client"
import { ArchiveDiagnostics } from "./archive-diagnostics"
import { RecoveryCheckpoints } from "./recovery-checkpoints"

import { getCurrentWebview } from "@tauri-apps/api/webview"
import * as React from "react"
import { toast } from "sonner"

import {
  ExtractPageView,
  type OutputMode,
} from "@/components/home/extract-page-view"
import { countDictionary } from "@/lib/dictionary"
import { isDesktopRuntime } from "@/lib/runtime"
import {
  analyzeArchive,
  cancelRecovery,
  getRecoveryCapabilities,
  getRecoveryStatus,
  openOutputDirectory,
  pickArchivePath,
  pickArchivePaths,
  createRepairedArchiveCopy,
  pickOutputDirectory,
  startRecovery,
  type ArchiveAnalysis,
  type RecoveryCapabilities,
  type RecoveryComputeMode,
  type RecoveryTaskStatus,
  type RecoveryCheckpoint,
} from "@/lib/recovery"
import { archivePathKey, uniqueArchivePaths } from "@/lib/recovery-queue"
import {
  enqueueArchiveFiles,
  recoveryQueue,
  recoveryQueueJournal,
} from "@/lib/recovery-queue-session"
import { listGroup } from "@/lib/workflows"
import { DictionaryGroupSelect } from "./dictionary-group-select"
import { ProcessingPresets } from "./processing-presets"
import { FolderScanImport } from "./folder-scan-import"
import type { ProcessingOptions } from "@/lib/planning"
import { QueueMemoryPanel } from "@/components/home/queue-memory-panel"
import { RecoveryQueuePanel } from "@/components/home/recovery-queue-panel"
import { createRecoveryTaskSubscription } from "@/lib/recovery-task-attachment"
import { copySensitiveText } from "@/lib/sensitive-clipboard"
import { getSettings, updateSettings } from "@/lib/settings"
import {
  recoveryStreamActivity,
  type ByteStreamActivity,
} from "@/lib/byte-stream-motion"
import { useDesktopTask } from "@/hooks/use-desktop-task"

export function ExtractPage({
  dataRevision = 0,
  onOpenEngineSettings,
  onStreamActivityChange,
}: {
  dataRevision?: number
  onOpenEngineSettings: () => void
  onStreamActivityChange?: (activity: ByteStreamActivity) => void
}) {
  const queue = React.useSyncExternalStore(
    recoveryQueue.subscribe,
    recoveryQueue.getSnapshot,
    recoveryQueue.getSnapshot
  )
  const journal = React.useSyncExternalStore(
    recoveryQueueJournal.subscribe,
    recoveryQueueJournal.getSnapshot,
    recoveryQueueJournal.getSnapshot
  )
  React.useEffect(() => {
    void recoveryQueueJournal.initialize()
  }, [])
  const [repairedCopyPath, setRepairedCopyPath] = React.useState<string | null>(
    null
  )
  const [outputMode, setOutputMode] = React.useState<OutputMode>("sibling")
  const [outputDir, setOutputDir] = React.useState<string | null>(null)
  const [openWhenDone, setOpenWhenDone] = React.useState(true)
  const [dictionaryGroup, setDictionaryGroup] = React.useState<string | null>(
    null
  )
  const [recursive, setRecursive] = React.useState(true)
  const [maxDepth, setMaxDepth] = React.useState(5)
  const [computeMode, setComputeMode] =
    React.useState<RecoveryComputeMode>("gpuPreferred")
  const [computeModeBusy, setComputeModeBusy] = React.useState(false)
  const [capabilities, setCapabilities] =
    React.useState<RecoveryCapabilities | null>(null)
  const [capabilityError, setCapabilityError] = React.useState<string | null>(
    null
  )
  const [dragOver, setDragOver] = React.useState(false)
  const [optionsOpen, setOptionsOpen] = React.useState(false)
  const [analysis, setAnalysis] = React.useState<ArchiveAnalysis | null>(null)
  const [knownPassword, setKnownPassword] = React.useState("")
  const [showKnownPassword, setShowKnownPassword] = React.useState(false)
  const [passwordTaskId, setPasswordTaskId] = React.useState<string | null>(
    null
  )
  const [selectedQueueItemId, setSelectedQueueItemId] = React.useState<
    number | null
  >(null)
  const [detailsTaskId, setDetailsTaskId] = React.useState<string | null>(null)
  const [passwordCopied, setPasswordCopied] = React.useState(false)
  const [reattachedTaskId, setReattachedTaskId] = React.useState<string | null>(
    null
  )
  const [dictionaryCount, setDictionaryCount] = React.useState<number | null>(
    null
  )
  const [diagnosticPath, setDiagnosticPath] = React.useState<string | null>(
    null
  )
  const [analyzingPath, setAnalyzingPath] = React.useState<string | null>(null)
  const [busy, setBusy] = React.useState(false)
  const [error, setError] = React.useState<string | null>(null)
  const refreshDictionaryCount = React.useCallback(() => {
    void (
      dictionaryGroup
        ? listGroup(dictionaryGroup, { searchText: "", skip: 0, take: 1 }).then(
            (result) => result.matchedCount
          )
        : countDictionary()
    )
      .then(setDictionaryCount)
      .catch(() => setDictionaryCount(isDesktopRuntime() ? null : 0))
  }, [dictionaryGroup])
  const {
    task: activeTask,
    setTask,
    running,
    runningRef,
  } = useDesktopTask<RecoveryTaskStatus>({
    enabled: isDesktopRuntime() && !queue.running,
    getStatus: getRecoveryStatus,
    initialPollDelayMs: 350,
    pollIntervalMs: 700,
    onError: (reason) => setError(toErrorMessage(reason)),
    onReattach: (latest) => {
      setComputeMode(latest.computeMode ?? "gpuPreferred")
      setReattachedTaskId(latest.taskId)
    },
    onSettled: refreshDictionaryCount,
  })
  const streamActivity = recoveryStreamActivity(activeTask, queue.running)
  React.useEffect(() => {
    onStreamActivityChange?.(streamActivity)
    return () => onStreamActivityChange?.("idle")
  }, [streamActivity, onStreamActivityChange])
  // A batch can move to the next file while the user is reading the previous log.
  const selectedTask = queue.items.find((item) =>
    detailsTaskId === null
      ? item.id === selectedQueueItemId
      : item.task?.taskId === detailsTaskId
  )?.task
  const task = selectedTask ?? activeTask
  const previewKey = !task && analysis && archivePathKey(analysis.archivePath)
  const queuedPreview = previewKey
    ? queue.items.find(
        (item) =>
          item.state === "waiting" &&
          !item.blockedReason &&
          archivePathKey(item.path) === previewKey
      )
    : undefined
  const detailsOpen = Boolean(task && detailsTaskId === task.taskId)
  const showRecoveredPassword = Boolean(task && passwordTaskId === task.taskId)
  const setShowRecoveredPassword: React.Dispatch<
    React.SetStateAction<boolean>
  > = (update) => {
    setPasswordTaskId((previous) => {
      const visible =
        typeof update === "function"
          ? update(previous === task?.taskId)
          : update
      return visible ? (task?.taskId ?? null) : null
    })
  }
  const openedTasks = React.useRef(new Set<string>())
  const autoOpenTasks = React.useRef(new Set<string>())
  const analysisRequestId = React.useRef(0)
  const operationBusy = React.useRef(false)
  const isInputLocked = React.useCallback(
    () =>
      operationBusy.current ||
      !recoveryQueueJournal.getSnapshot().ready ||
      runningRef.current ||
      recoveryQueue.getSnapshot().running,
    [runningRef]
  )
  const queuePanelRef = React.useRef<HTMLElement>(null)
  const taskResultRef = React.useRef<HTMLDivElement>(null)
  const revealedTaskId = React.useRef<string | null>(null)

  React.useEffect(refreshDictionaryCount, [
    refreshDictionaryCount,
    dataRevision,
  ])

  React.useEffect(() => {
    let disposed = false
    void getSettings()
      .then((settings) => {
        if (!disposed) {
          setComputeMode(settings.recovery?.computeMode ?? "gpuPreferred")
          setMaxDepth(settings.recovery?.extractionLimits?.maxDepth ?? 5)
        }
      })
      .catch(() => undefined)
    void getRecoveryCapabilities()
      .then((next) => {
        if (!disposed) {
          setCapabilities(next)
          setCapabilityError(null)
        }
      })
      .catch((reason) => {
        if (!disposed) {
          setCapabilityError(toErrorMessage(reason))
        }
      })
    return () => {
      disposed = true
    }
  }, [dataRevision])

  const selectArchivePath = React.useCallback(
    async (path: string) => {
      const normalizedPath = normalizeArchivePath(path)
      if (!normalizedPath) {
        return
      }
      if (isInputLocked()) {
        return
      }
      operationBusy.current = true
      const requestId = ++analysisRequestId.current
      setDragOver(false)
      setDiagnosticPath(normalizedPath)
      setAnalyzingPath(normalizedPath)
      setBusy(true)
      setError(null)
      setRepairedCopyPath(null)
      setSelectedQueueItemId(null)
      setTask(null)
      setReattachedTaskId(null)
      setAnalysis(null)
      setKnownPassword("")
      setShowKnownPassword(false)
      setPasswordTaskId(null)
      setPasswordCopied(false)
      try {
        const next = await analyzeArchive(normalizedPath)
        if (requestId !== analysisRequestId.current) {
          return
        }
        setAnalysis(next)
      } catch (reason) {
        if (requestId !== analysisRequestId.current) {
          return
        }
        setAnalysis(null)
        setError(toErrorMessage(reason))
      } finally {
        if (requestId === analysisRequestId.current) {
          operationBusy.current = false
          setAnalyzingPath(null)
          setBusy(false)
        }
      }
    },
    [isInputLocked, setTask]
  )

  const addBatch = React.useCallback(
    async (paths: readonly string[]) => {
      if (!paths.length || isInputLocked()) return
      operationBusy.current = true
      setBusy(true)
      try {
        const { added, merged, skipped, repaired, incomplete } =
          await enqueueArchiveFiles(paths)
        if (!added && !skipped && !repaired) return
        if (incomplete) {
          toast.warning(`${incomplete} 个归档缺卷，请查看队列中的文件名`, {
            id: "extract-action",
          })
        } else if (repaired) {
          toast.success(`${repaired} 个归档已补齐分卷`, {
            id: "extract-action",
            description: added ? `另加入 ${added} 个任务` : "已更新原有等待项",
          })
        } else if (!added) {
          toast.info("所选归档已在队列中", { id: "extract-action" })
        } else {
          const message =
            merged && added === 1 && !skipped
              ? `${merged + 1} 个分卷已合并为 1 个任务`
              : `已加入 ${added} 个任务${merged ? "，同组分卷已合并" : ""}`
          toast.success(message, {
            id: "extract-action",
            description: skipped
              ? `已跳过队列中已有的 ${skipped} 个归档`
              : undefined,
          })
        }
        queuePanelRef.current?.scrollIntoView({ block: "nearest" })
      } catch (reason) {
        notifyExtractError(reason)
      } finally {
        operationBusy.current = false
        setBusy(false)
      }
    },
    [isInputLocked]
  )

  React.useEffect(() => {
    if (!isDesktopRuntime()) {
      return
    }
    let disposed = false
    let unlisten: (() => void) | undefined
    void getCurrentWebview()
      .onDragDropEvent((event) => {
        if (disposed) {
          return
        }
        if (isInputLocked()) {
          setDragOver(false)
          return
        }
        if (event.payload.type === "over") {
          setDragOver(true)
        } else if (event.payload.type === "drop") {
          setDragOver(false)
          const paths = uniqueArchivePaths(event.payload.paths)
          if (paths.length > 1) {
            void addBatch(paths)
          } else if (paths[0]) {
            void selectArchivePath(paths[0])
          }
        } else {
          setDragOver(false)
        }
      })
      .then((stop) => {
        if (disposed) {
          stop()
        } else {
          unlisten = stop
        }
      })
      .catch((reason) => {
        if (!disposed) notifyExtractError(reason)
      })
    return () => {
      disposed = true
      unlisten?.()
    }
  }, [addBatch, isInputLocked, selectArchivePath])

  React.useEffect(() => {
    const handlePaste = (event: ClipboardEvent) => {
      if (isEditablePasteTarget(event.target)) {
        return
      }
      const paths = uniqueArchivePaths(
        (event.clipboardData?.getData("text/plain") ?? "").split(/\r?\n/)
      )
      if (
        paths.length > 1 &&
        paths.every(looksLikeAbsolutePath) &&
        isDesktopRuntime()
      ) {
        event.preventDefault()
        void addBatch(paths)
        return
      }
      const path = paths[0] ?? ""
      if (path && looksLikeAbsolutePath(path) && isDesktopRuntime()) {
        event.preventDefault()
        void selectArchivePath(path)
      }
    }
    window.addEventListener("paste", handlePaste)
    return () => window.removeEventListener("paste", handlePaste)
  }, [addBatch, selectArchivePath])

  React.useEffect(() => {
    if (!task?.completed || revealedTaskId.current === task.taskId) {
      return
    }
    revealedTaskId.current = task.taskId
    // The details sheet owns focus until the user returns to the queue.
    if (detailsOpen) return
    const frame = requestAnimationFrame(() => {
      const result = taskResultRef.current
      if (!result) {
        return
      }
      result.focus({ preventScroll: true })
      const reduceMotion = window.matchMedia(
        "(prefers-reduced-motion: reduce)"
      ).matches
      result.scrollIntoView({
        block: "nearest",
        behavior: reduceMotion ? "auto" : "smooth",
      })
    })
    return () => cancelAnimationFrame(frame)
  }, [task?.completed, task?.taskId, detailsOpen])

  React.useEffect(() => {
    if (
      !openWhenDone ||
      !task?.completed ||
      !task.success ||
      !autoOpenTasks.current.has(task.taskId) ||
      openedTasks.current.has(task.taskId)
    ) {
      return
    }
    openedTasks.current.add(task.taskId)
    void openOutputDirectory(task.outputDirectory).catch((reason) =>
      notifyExtractError(reason)
    )
  }, [openWhenDone, task])

  React.useEffect(() => {
    const receive = (event: Event) => {
      if (isInputLocked()) return
      const { path, accept } = (
        event as CustomEvent<{ path: string; accept: () => Promise<void> }>
      ).detail
      void accept()
        .then(() => selectArchivePath(path))
        .catch(notifyExtractError)
    }
    window.addEventListener("arcrecall-shell-open", receive)
    return () => window.removeEventListener("arcrecall-shell-open", receive)
  }, [isInputLocked, selectArchivePath])

  const handlePickArchive = React.useCallback(async () => {
    if (isInputLocked()) return
    const version = analysisRequestId.current
    setError(null)
    try {
      const path = await pickArchivePath()
      if (isInputLocked() || version !== analysisRequestId.current) return
      if (path) {
        await selectArchivePath(path)
      }
    } catch (reason) {
      if (!isInputLocked() && version === analysisRequestId.current) {
        notifyExtractError(reason)
      }
    }
  }, [isInputLocked, selectArchivePath])

  const handlePickOutputDir = React.useCallback(async () => {
    if (isInputLocked()) return
    const version = analysisRequestId.current
    setError(null)
    try {
      const path = await pickOutputDirectory()
      if (isInputLocked() || version !== analysisRequestId.current) return
      if (path) {
        setOutputDir(path)
        setOutputMode("custom")
      }
    } catch (reason) {
      if (!isInputLocked() && version === analysisRequestId.current) {
        notifyExtractError(reason)
      }
    }
  }, [isInputLocked])

  const startAnalyzedArchive = React.useCallback(
    async (archive: ArchiveAnalysis, retry = false) => {
      if (isInputLocked()) {
        return
      }
      if (outputMode === "custom" && !outputDir) {
        setError("请先选择自定义输出目录。")
        setOptionsOpen(true)
        return
      }
      operationBusy.current = true
      analysisRequestId.current += 1
      setBusy(true)
      setDragOver(false)
      setError(null)
      try {
        if (recoveryQueueJournal.getSnapshot().enabled) {
          const [itemId] = recoveryQueue.enqueue([archive.archivePath], {
            exactOutputDirectory:
              outputMode === "custom"
                ? outputDir
                : archive.suggestedOutputDirectory,
            knownPassword: knownPassword || null,
            recursive,
            computeMode,
            dictionaryGroup,
          })
          if (itemId === undefined)
            throw new Error("无法加入任务队列，请重新选择归档。")
          setAnalysis(null)
          setSelectedQueueItemId(itemId)
          await recoveryQueue.start({ openWhenDone }, itemId)
          return
        }
        const started = await startRecovery({
          archivePath: archive.archivePath,
          outputDirectory:
            outputMode === "custom"
              ? outputDir
              : archive.suggestedOutputDirectory,
          knownPassword: knownPassword || null,
          avoidOutputCollision: retry || outputMode === "sibling",
          recursive,
          computeMode,
          dictionaryGroup,
        })
        autoOpenTasks.current.add(started.taskId)
        setSelectedQueueItemId(null)
        setPasswordTaskId(null)
        setPasswordCopied(false)
        setReattachedTaskId(null)
        setTask(started)
      } catch (reason) {
        setError(toErrorMessage(reason))
      } finally {
        operationBusy.current = false
        setBusy(false)
      }
    },
    [
      computeMode,
      dictionaryGroup,
      knownPassword,
      openWhenDone,
      isInputLocked,
      outputDir,
      outputMode,
      recursive,
      setTask,
    ]
  )

  const handleStart = React.useCallback(async () => {
    if (analysis) await startAnalyzedArchive(analysis)
  }, [analysis, startAnalyzedArchive])

  const handleVolumeRetry = React.useCallback(
    async (path: string) => {
      if (isInputLocked()) throw new Error("请等待当前操作完成后重试。")
      operationBusy.current = true
      setBusy(true)
      let next: ArchiveAnalysis
      try {
        next = await analyzeArchive(path)
        setAnalysis(next)
        setDiagnosticPath(next.archivePath)
      } finally {
        operationBusy.current = false
        setBusy(false)
      }
      await startAnalyzedArchive(next, true)
    },
    [isInputLocked, startAnalyzedArchive]
  )

  const handleComputeModeChange = React.useCallback(
    async (nextMode: RecoveryComputeMode) => {
      if (isInputLocked() || computeModeBusy || nextMode === computeMode) {
        return
      }
      const previousMode = computeMode
      setComputeMode(nextMode)
      setComputeModeBusy(true)
      setError(null)
      try {
        const saved = await updateSettings({
          kind: "recoveryComputeMode",
          value: nextMode,
        })
        setComputeMode(saved.recovery?.computeMode ?? nextMode)
      } catch (reason) {
        setComputeMode(previousMode)
        notifyExtractError(`无法保存解密方式：${toErrorMessage(reason)}`)
      } finally {
        setComputeModeBusy(false)
      }
    },
    [computeMode, computeModeBusy, isInputLocked]
  )

  const cancelRequest = React.useRef<string | null>(null)
  const [cancellingTaskId, setCancellingTaskId] = React.useState<string | null>(
    null
  )
  const handleCancel = React.useCallback(async () => {
    if (
      !activeTask?.running ||
      activeTask.phase === "savingRecord" ||
      cancelRequest.current === activeTask.taskId
    ) {
      return
    }
    const taskId = activeTask.taskId
    cancelRequest.current = taskId
    setCancellingTaskId(taskId)
    try {
      if (!(await cancelRecovery(taskId))) {
        if (cancelRequest.current === taskId) cancelRequest.current = null
        setCancellingTaskId((current) => (current === taskId ? null : current))
        return
      }
      setTask((current) =>
        current?.taskId === taskId &&
        current.running &&
        current.phase !== "savingRecord"
          ? { ...current, message: "正在停止外部引擎…" }
          : current
      )
    } catch (reason) {
      if (cancelRequest.current === taskId) cancelRequest.current = null
      setCancellingTaskId((current) => (current === taskId ? null : current))
      notifyExtractError(reason)
    }
  }, [setTask, activeTask])

  const handleCopyPassword = React.useCallback(async () => {
    if (!task?.recoveredPassword) {
      return
    }
    try {
      await copySensitiveText(task.recoveredPassword)
      setPasswordCopied(true)
      toast.success("密码已复制", { id: "extract-action" })
    } catch (reason) {
      notifyExtractError(reason)
    }
  }, [task])

  React.useEffect(() => {
    if (!passwordCopied) {
      return
    }
    const timeout = setTimeout(() => setPasswordCopied(false), 1600)
    return () => clearTimeout(timeout)
  }, [passwordCopied])

  const handleOpenDirectory = React.useCallback((path: string) => {
    void openOutputDirectory(path).catch((reason) => notifyExtractError(reason))
  }, [])

  const handleRescan = React.useCallback(async () => {
    if (!task || task.taskId !== activeTask?.taskId || isInputLocked()) return
    operationBusy.current = true
    analysisRequestId.current += 1
    setBusy(true)
    setError(null)
    try {
      const started = await startRecovery({
        archivePath: task.archivePath,
        rescanTaskId: task.taskId,
      })
      setSelectedQueueItemId(null)
      setPasswordTaskId(null)
      setPasswordCopied(false)
      setReattachedTaskId(null)
      setTask(started)
    } catch (reason) {
      setError(toErrorMessage(reason))
    } finally {
      operationBusy.current = false
      setBusy(false)
    }
  }, [task, activeTask?.taskId, isInputLocked, setTask])

  const handleOpenOutput = React.useCallback(() => {
    if (!task) {
      return
    }
    void openOutputDirectory(task.outputDirectory).catch((reason) =>
      notifyExtractError(reason)
    )
  }, [task])

  const handleResumeCheckpoint = async (checkpoint: RecoveryCheckpoint) => {
    if (isInputLocked()) throw new Error("请等待当前任务结束。")
    operationBusy.current = true
    analysisRequestId.current += 1
    setBusy(true)
    setError(null)
    try {
      const started = await startRecovery({
        archivePath: checkpoint.archivePath,
        checkpointId: checkpoint.id,
      })
      setAnalysis(null)
      setSelectedQueueItemId(null)
      setPasswordTaskId(null)
      setPasswordCopied(false)
      setReattachedTaskId(null)
      setTask(started)
    } finally {
      operationBusy.current = false
      setBusy(false)
    }
  }

  const [subscribeToQueueTask] = React.useState(() =>
    createRecoveryTaskSubscription(recoveryQueue, (latest) => {
      setTask(latest)
      setReattachedTaskId(latest.taskId)
    })
  )
  React.useEffect(subscribeToQueueTask, [subscribeToQueueTask])

  const handlePickBatch = async () => {
    if (isInputLocked()) return
    try {
      await addBatch(await pickArchivePaths())
    } catch (reason) {
      notifyExtractError(reason)
    }
  }
  const handleStartBatch = () => {
    if (isInputLocked()) return
    if (outputMode === "custom" && !outputDir) {
      setError("请先选择自定义输出目录。")
      setOptionsOpen(true)
      return
    }
    setAnalysis(null)
    setSelectedQueueItemId(null)
    setPasswordTaskId(null)
    setPasswordCopied(false)
    void recoveryQueue.start({
      outputDirectory: outputMode === "custom" ? outputDir : null,
      recursive,
      computeMode,
      dictionaryGroup,
      knownPassword: knownPassword || null,
      openWhenDone,
    })
  }
  const handleRepairCopy = async () => {
    if (!analysis || isInputLocked()) return
    operationBusy.current = true
    setBusy(true)
    setError(null)
    setRepairedCopyPath(null)
    try {
      const destination = await createRepairedArchiveCopy(analysis.archivePath)
      setRepairedCopyPath(destination)
      toast.success("独立副本已创建", { id: "extract-action" })
    } catch (reason) {
      notifyExtractError(reason)
    } finally {
      operationBusy.current = false
      setBusy(false)
    }
  }

  const processingOptions: ProcessingOptions = {
    outputDirectory: outputMode === "custom" ? (outputDir ?? "") : null,
    recursive,
    computeMode,
    dictionaryGroup,
    openWhenDone,
  }
  const planningDisabled =
    busy || running || queue.running || !journal.ready || computeModeBusy
  const cancelling = Boolean(
    activeTask?.running && cancellingTaskId === activeTask.taskId
  )
  return (
    <ExtractPageView
      queueRunning={queue.running}
      archiveQueued={Boolean(queuedPreview)}
      detailsOpen={detailsOpen}
      onDetailsOpenChange={(open) =>
        setDetailsTaskId(open && task ? task.taskId : null)
      }
      checkpointTool={
        <RecoveryCheckpoints
          disabled={planningDisabled}
          onResume={handleResumeCheckpoint}
        />
      }
      workflowTools={
        <>
          <ProcessingPresets
            value={processingOptions}
            disabled={planningDisabled}
            onApply={(preset) => {
              if (isInputLocked()) return
              setOutputMode(preset.outputDirectory ? "custom" : "sibling")
              setOutputDir(preset.outputDirectory)
              setRecursive(preset.recursive)
              setComputeMode(preset.computeMode)
              setDictionaryGroup(preset.dictionaryGroup)
              setOpenWhenDone(preset.openWhenDone)
            }}
          />
          <FolderScanImport
            options={processingOptions}
            disabled={planningDisabled}
          />
        </>
      }
      outputMode={outputMode}
      setOutputMode={setOutputMode}
      outputDir={outputDir}
      setOutputDir={setOutputDir}
      openWhenDone={openWhenDone}
      setOpenWhenDone={setOpenWhenDone}
      recursive={recursive}
      maxDepth={maxDepth}
      setRecursive={setRecursive}
      computeMode={computeMode}
      computeModeBusy={computeModeBusy}
      capabilities={capabilities}
      capabilityError={capabilityError}
      dragOver={dragOver}
      setDragOver={setDragOver}
      optionsOpen={optionsOpen}
      setOptionsOpen={setOptionsOpen}
      analysis={analysis}
      selectedArchivePath={diagnosticPath}
      knownPassword={knownPassword}
      setKnownPassword={setKnownPassword}
      showKnownPassword={showKnownPassword}
      setShowKnownPassword={setShowKnownPassword}
      showRecoveredPassword={showRecoveredPassword}
      setShowRecoveredPassword={setShowRecoveredPassword}
      passwordCopied={passwordCopied}
      task={task}
      reattachedTaskId={selectedTask?.taskId ?? reattachedTaskId}
      dictionaryCount={dictionaryCount}
      analyzingPath={analyzingPath}
      busy={busy || queue.running || !journal.ready}
      error={error}
      diagnostics={
        analysis?.archivePath || diagnosticPath || task?.archivePath ? (
          <ArchiveDiagnostics
            key={`${analysis?.archivePath || diagnosticPath || task?.archivePath}:${outputDir}`}
            path={analysis?.archivePath || diagnosticPath || task!.archivePath}
            output={
              outputMode === "custom"
                ? (outputDir ?? undefined)
                : analysis?.suggestedOutputDirectory
            }
            password={knownPassword}
            disabled={busy || running || queue.running}
            onRetry={handleVolumeRetry}
          />
        ) : null
      }
      running={running}
      taskResultRef={taskResultRef}
      handlePickArchive={handlePickArchive}
      handlePickBatch={handlePickBatch}
      handleRepairCopy={handleRepairCopy}
      repairedCopyPath={repairedCopyPath}
      dictionarySettings={
        <DictionaryGroupSelect
          value={dictionaryGroup}
          onChange={setDictionaryGroup}
          disabled={busy || running || queue.running}
        />
      }
      queueMemorySettings={
        <QueueMemoryPanel disabled={busy || running || queue.running} />
      }
      queueContent={
        <>
          <RecoveryQueuePanel
            ref={queuePanelRef}
            queue={queue}
            memoryEnabled={journal.enabled}
            viewedTaskId={task?.taskId}
            previewedItemId={queuedPreview?.id}
            knownPassword={knownPassword}
            onPasswordChange={setKnownPassword}
            disabled={busy || !journal.ready || (running && !queue.running)}
            onStart={handleStartBatch}
            cancellingTask={cancelling}
            onCancelTask={handleCancel}
            onView={(id, mode) => {
              const item = queue.items.find((candidate) => candidate.id === id)
              if (item?.task) {
                setAnalysis(null)
                setSelectedQueueItemId(
                  queue.running && id === queue.currentItemId ? null : id
                )
                setPasswordTaskId(null)
                setPasswordCopied(false)
                setDetailsTaskId(mode === "details" ? item.task.taskId : null)
                if (mode === "details") return
                requestAnimationFrame(() => {
                  taskResultRef.current?.focus({ preventScroll: true })
                  taskResultRef.current?.scrollIntoView({ block: "nearest" })
                })
              }
            }}
            onOpenOutput={handleOpenDirectory}
          />
        </>
      }
      handlePickOutputDir={handlePickOutputDir}
      handleComputeModeChange={handleComputeModeChange}
      handleStart={handleStart}
      savingRecord={activeTask?.phase === "savingRecord"}
      handleCancel={handleCancel}
      cancelling={cancelling}
      handleCopyPassword={handleCopyPassword}
      onOpenOutput={handleOpenOutput}
      onOpenDirectory={handleOpenDirectory}
      onRetryArchives={
        !busy && !running && !queue.running && journal.ready && task
          ? (paths) => {
              if (isInputLocked()) return
              const allowed = new Set([
                ...(!task.rootExtractionCompleted ? [task.archivePath] : []),
                ...(task.skippedArchivePaths ?? []),
                ...(task.pendingArchivePaths ?? []),
              ])
              try {
                recoveryQueue.enqueue(
                  paths.filter((path) => allowed.has(path)),
                  {
                    recursive: task.recursiveEnabled,
                    computeMode: task.computeMode,
                    dictionaryGroup: task.dictionaryGroup,
                    knownPassword:
                      task.recoveredPassword ?? (knownPassword || null),
                  }
                )
                toast.info("所选归档已加入队列", {
                  description: "确认密码后按顺序处理，将保留原任务选项。",
                  id: "extract-action",
                  duration: 4_000,
                })
              } catch (reason) {
                notifyExtractError(reason)
              }
            }
          : undefined
      }
      onRescan={
        !busy &&
        !running &&
        !queue.running &&
        task?.taskId === activeTask?.taskId
          ? handleRescan
          : undefined
      }
      onOpenEngineSettings={onOpenEngineSettings}
    />
  )
}

function normalizeArchivePath(value: string): string {
  return value.trim().replace(/^"(.*)"$/, "$1")
}

function notifyExtractError(reason: unknown) {
  toast.error(toErrorMessage(reason), { id: "extract-action", duration: 6_000 })
}

function looksLikeAbsolutePath(value: string): boolean {
  return /^(?:[a-zA-Z]:[\\/]|\\\\|\/)/.test(value)
}

function isEditablePasteTarget(target: EventTarget | null): boolean {
  if (!(target instanceof Element)) {
    return false
  }
  return Boolean(
    target.closest(
      'input, textarea, [role="textbox"], [contenteditable=""], [contenteditable="true"]'
    )
  )
}

function toErrorMessage(reason: unknown): string {
  if (reason instanceof Error && reason.message.trim()) {
    return reason.message
  }
  if (typeof reason === "string" && reason.trim()) {
    return reason
  }
  return "操作未完成。请检查所选文件和应用设置后重试。"
}
