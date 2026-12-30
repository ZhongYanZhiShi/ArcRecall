"use client"

import * as React from "react"
import {
  ArrowDown,
  ArrowUp,
  ChevronRight,
  FolderOpen,
  ListChecks,
  Pause,
  Play,
  RotateCcw,
  Square,
  X,
} from "lucide-react"
import { Button } from "@/components/ui/button"
import { Badge } from "@/components/ui/badge"
import { Input } from "@/components/ui/input"
import { Label } from "@/components/ui/label"
import { Checkbox } from "@/components/ui/checkbox"
import { QueuePresetApply } from "@/components/home/queue-preset-apply"
import { BatchIntegrityCheck } from "@/components/home/batch-integrity-check"
import { ArchiveDuplicates } from "@/components/home/archive-duplicates"
import {
  archiveNameFromPath,
  formatCompactElapsed,
  formatCount,
  hasIncompleteRecursiveScan,
  pathForDisplay,
} from "@/components/home/recovery-view-utils"
import {
  archivePathKey,
  type QueueItem,
  type QueueSnapshot,
} from "@/lib/recovery-queue"
import { recoveryQueue } from "@/lib/recovery-queue-session"

const LABELS = {
  waiting: "等待",
  analyzing: "识别中",
  running: "处理中",
  success: "已完成",
  failed: "失败",
  cancelled: "已取消",
}

function QueueStateBadge({ item }: { item: QueueItem }) {
  if (item.volumeWarning) return <Badge variant="warning">缺卷</Badge>
  if (
    item.state === "success" &&
    item.task &&
    hasIncompleteRecursiveScan(item.task)
  ) {
    return (
      <Badge variant="warning">
        {item.task.skippedScanDirectories?.length ? "待补扫" : "部分完成"}
      </Badge>
    )
  }
  return (
    <Badge
      variant={
        item.state === "failed" || item.blockedReason
          ? "destructive"
          : "secondary"
      }
    >
      {LABELS[item.state]}
    </Badge>
  )
}

// Distinct directories may legitimately contribute identically named archives.
function queueFileLabels(items: QueueSnapshot["items"]) {
  const counts = new Map<string, number>()
  const names = items.map(({ path }) => archiveNameFromPath(path))
  for (const name of names) {
    const key = name.toLowerCase()
    counts.set(key, (counts.get(key) ?? 0) + 1)
  }
  return names.map((name, index) => {
    const path = pathForDisplay(items[index].path)
    const repeated = (counts.get(name.toLowerCase()) ?? 0) > 1
    return {
      name,
      label: repeated ? path : name,
      directory: repeated ? path.slice(0, -name.length) : null,
    }
  })
}

export function RecoveryQueuePanel({
  ref,
  queue,
  memoryEnabled,
  viewedTaskId,
  previewedItemId,
  disabled,
  onStart,
  onCancelTask,
  cancellingTask,
  onView,
  onOpenOutput,
  knownPassword,
  onPasswordChange,
}: {
  ref?: React.Ref<HTMLElement>
  queue: QueueSnapshot
  memoryEnabled: boolean
  viewedTaskId?: string
  previewedItemId?: number
  disabled: boolean
  onStart: () => void
  onCancelTask: () => void
  cancellingTask: boolean
  onView: (id: number, mode: "result" | "details") => void
  onOpenOutput: (path: string) => void
  knownPassword: string
  onPasswordChange: (value: string) => void
}) {
  const [selected, setSelected] = React.useState<Set<number>>(new Set())
  const [presetBusy, setPresetBusy] = React.useState(false)
  const [integrityBusy, setIntegrityBusy] = React.useState(false)
  const [duplicatesBusy, setDuplicatesBusy] = React.useState(false)
  const listRef = React.useRef<HTMLOListElement>(null)
  const hasItems = queue.items.length > 0
  const settled =
    hasItems &&
    !queue.running &&
    queue.items.every((item) => item.state === "success")

  React.useLayoutEffect(() => {
    const list = listRef.current
    if (!list) return
    // Keep the active row visible without moving the surrounding workbench.
    const reveal = (row: Element | null) => {
      if (!row) return
      const bounds = list.getBoundingClientRect()
      const { top, bottom } = row.getBoundingClientRect()
      if (top < bounds.top) list.scrollTop += top - bounds.top
      else if (bottom > bounds.bottom) list.scrollTop += bottom - bounds.bottom
    }
    const current = list.querySelector('[aria-current="true"]')
    reveal(current)
    let height = list.clientHeight
    const observer = new ResizeObserver(() => {
      if (list.clientHeight < height) {
        reveal(list.querySelector("li:focus-within") ?? current)
      }
      height = list.clientHeight
    })
    observer.observe(list)
    return () => observer.disconnect()
  }, [settled, viewedTaskId, previewedItemId, hasItems])

  const files = React.useMemo(() => queueFileLabels(queue.items), [queue.items])
  if (!hasItems) return null
  const waiting = queue.items.filter(
    (item) => item.state === "waiting" && !item.blockedReason
  )
  const pending = waiting.length
  const selectedItems = queue.items.filter((item) => selected.has(item.id))
  const selectedCount = selectedItems.length
  const selectedWaiting = waiting.filter((item) => selected.has(item.id))
  const editingDisabled =
    disabled || queue.running || presetBusy || integrityBusy || duplicatesBusy
  const failed = queue.items.some(
    (item) =>
      !item.blockedReason &&
      (item.state === "failed" || item.state === "cancelled")
  )
  const currentTask = queue.items.find(
    (item) => item.id === queue.currentItemId
  )?.task
  const canCancelTask =
    currentTask?.running && currentTask.phase !== "savingRecord"
  const hasNext = pending > 0 && queue.onlyItemId === undefined
  const stopping = queue.stopping && (queue.cancelling || !canCancelTask)
  const savingLast = !hasNext && currentTask?.phase === "savingRecord"
  const showCancelCurrent =
    queue.running &&
    hasNext &&
    canCancelTask &&
    !queue.stopping &&
    !queue.pauseRequested
  const clearSelection = () => {
    setSelected(new Set())
    listRef.current?.focus({ preventScroll: true })
  }
  return (
    <section
      ref={ref}
      aria-label="批次队列"
      data-settled={settled}
      className="mt-3 shrink-0 rounded-2xl border bg-card p-3"
    >
      <div className="byte-queue-header flex flex-wrap items-center justify-between gap-2">
        {queue.running ? (
          <span className="text-xs text-muted-foreground tabular-nums">
            队列 {queue.items.length}
          </span>
        ) : (
          <p className="font-semibold">批次队列 · {queue.items.length} 项</p>
        )}
        <div className="flex flex-wrap items-center gap-1">
          {queue.running ? (
            <>
              {hasNext && !queue.stopping && (
                <Button
                  size="sm"
                  variant="outline"
                  onClick={() =>
                    queue.pauseRequested
                      ? recoveryQueue.cancelPause()
                      : recoveryQueue.pauseAfterCurrent()
                  }
                >
                  {queue.pauseRequested ? (
                    <Play data-icon="inline-start" />
                  ) : (
                    <Pause data-icon="inline-start" />
                  )}
                  {queue.pauseRequested ? "取消暂停安排" : "当前项完成后暂停"}
                </Button>
              )}
              <Button
                size="sm"
                variant="destructive"
                className="border-destructive/55 bg-clip-border"
                title={hasNext ? "停止批次，保留等待项" : undefined}
                disabled={cancellingTask || stopping || savingLast}
                aria-busy={stopping}
                onClick={() => void recoveryQueue.stop()}
              >
                <Square data-icon="inline-start" />
                {stopping
                  ? "正在停止…"
                  : queue.stopping
                    ? "再次请求停止"
                    : hasNext
                      ? "停止批次"
                      : savingLast
                        ? "正在保存…"
                        : "取消任务"}
              </Button>
            </>
          ) : (
            <>
              {pending > 0 && selectedWaiting.length < pending && (
                <Button
                  size="xs"
                  variant="ghost"
                  disabled={editingDisabled}
                  onClick={() => {
                    setSelected(new Set(waiting.map((item) => item.id)))
                    listRef.current?.focus({ preventScroll: true })
                  }}
                >
                  <ListChecks data-icon="inline-start" />
                  选择等待项
                </Button>
              )}
              {!selectedCount && (
                <Button
                  size="xs"
                  variant="ghost"
                  disabled={editingDisabled}
                  onClick={() => recoveryQueue.clear()}
                >
                  清空队列
                </Button>
              )}
            </>
          )}
        </div>
      </div>
      {queue.pauseRequested || queue.paused ? (
        <p role="status" className="mt-2 text-xs text-primary">
          {queue.pauseRequested
            ? "已安排暂停：当前归档仍会完成处理，随后保留等待项。"
            : "队列已暂停，可调整等待项后继续处理。"}
        </p>
      ) : null}
      <div
        role="group"
        aria-label="所选任务操作"
        hidden={queue.running || !selectedCount}
        className="byte-queue-selection mt-2 flex flex-wrap items-center gap-1"
      >
        {!settled && (
          <span
            role="status"
            className="mr-auto px-1 text-xs text-primary tabular-nums"
          >
            已选 {selectedCount} 项
          </span>
        )}
        <Button
          size="xs"
          variant="ghost"
          disabled={editingDisabled || !selectedCount}
          onClick={clearSelection}
        >
          清除选择
        </Button>
        <Button
          size="xs"
          variant="ghost"
          className="text-destructive hover:text-destructive"
          disabled={editingDisabled || !selectedCount}
          onClick={() => {
            recoveryQueue.removeMany(selectedItems.map((item) => item.id))
            clearSelection()
          }}
        >
          移除所选 {selectedCount} 项
        </Button>
        <div
          className={
            settled ? "contents" : "flex w-full flex-wrap items-center gap-1"
          }
        >
          {selectedWaiting.length > 0 && (
            <QueuePresetApply
              ids={selectedWaiting.map((item) => item.id)}
              disabled={
                disabled || queue.running || integrityBusy || duplicatesBusy
              }
              onBusyChange={setPresetBusy}
            />
          )}
          <BatchIntegrityCheck
            compact={!settled}
            paths={selectedItems.map((item) => item.path)}
            disabled={disabled || queue.running || presetBusy || duplicatesBusy}
            onBusyChange={setIntegrityBusy}
            onSelectPassed={(paths) =>
              setSelected(
                new Set(
                  queue.items
                    .filter((item) =>
                      paths.some(
                        (path) =>
                          archivePathKey(path) === archivePathKey(item.path)
                      )
                    )
                    .map((item) => item.id)
                )
              )
            }
          />
          {!settled && (
            <ArchiveDuplicates
              compact
              paths={selectedWaiting.map((item) => item.path)}
              disabled={
                disabled || queue.running || presetBusy || integrityBusy
              }
              onBusyChange={setDuplicatesBusy}
              onRemove={(path) =>
                recoveryQueue.removeMany(
                  waiting
                    .filter(
                      (item) =>
                        archivePathKey(item.path) === archivePathKey(path)
                    )
                    .map((item) => item.id)
                )
              }
            />
          )}
        </div>
      </div>
      {queue.error ? (
        <p role="alert" className="mt-2 text-xs text-destructive">
          {queue.error}
        </p>
      ) : null}
      <ol
        ref={listRef}
        aria-label="批次任务"
        tabIndex={0}
        className="mt-2 max-h-52 space-y-1 overflow-y-auto p-1"
      >
        {queue.items.map((item, index) => (
          <li
            key={item.id}
            aria-current={
              item.id === previewedItemId ||
              (item.task && item.task.taskId === viewedTaskId)
                ? "true"
                : undefined
            }
            className="flex min-w-0 flex-wrap items-center gap-2 rounded-lg bg-muted/30 p-2 text-xs"
          >
            {queue.running ? (
              <span aria-hidden className="font-mono text-muted-foreground">
                {String(index + 1).padStart(2, "0")}
              </span>
            ) : (
              <Checkbox
                aria-label={`选择队列项 ${files[index].label}`}
                checked={selected.has(item.id)}
                disabled={editingDisabled}
                onCheckedChange={(checked) =>
                  setSelected((current) => {
                    const next = new Set(current)
                    if (checked) next.add(item.id)
                    else next.delete(item.id)
                    return next
                  })
                }
              />
            )}
            <div className="min-w-0 flex-1">
              {settled && item.task ? (
                <Button
                  variant="ghost"
                  size="sm"
                  className="byte-queue-file max-w-full justify-start px-1"
                  title={item.path}
                  aria-label={`查看详情 ${files[index].label}`}
                  onClick={() => onView(item.id, "result")}
                >
                  <span className="max-w-full truncate">
                    {files[index].name}
                  </span>
                  <span className="byte-queue-stats hidden max-w-full truncate text-xs font-normal text-muted-foreground tabular-nums">
                    {item.volumeCount && `共 ${item.volumeCount} 卷 · `}
                    {item.task.recursiveEnabled &&
                      `检查 ${formatCount(item.task.scannedFileCount)} 个文件 · `}
                    {formatCompactElapsed(item.task.elapsedMs)}
                  </span>
                </Button>
              ) : (
                <p
                  className="flex items-center gap-2 text-sm"
                  id={`queue-file-${item.id}`}
                  title={item.path}
                >
                  <span className="truncate">{files[index].name}</span>
                  {item.volumeCount && item.volumeCount > 1 ? (
                    <span className="shrink-0 text-xs text-muted-foreground tabular-nums">
                      共 {item.volumeCount} 卷
                    </span>
                  ) : null}
                </p>
              )}
              {files[index].directory && (
                <p
                  dir="rtl"
                  className="mt-0.5 truncate text-left text-xs text-muted-foreground"
                  title={files[index].directory}
                >
                  <bdi dir="ltr">{files[index].directory}</bdi>
                </p>
              )}
              {!settled && item.options?.computeMode ? (
                <p className="mt-1 text-muted-foreground">
                  {item.options.computeMode === "cpuOnly"
                    ? "仅 CPU"
                    : "GPU 优先"}
                  {item.options.recursive === undefined
                    ? ""
                    : item.options.recursive
                      ? " · 递归扫描"
                      : " · 不递归"}
                </p>
              ) : null}
              {item.task?.success && item.task.saveWarning ? (
                <p className="mt-1 break-words text-warning-foreground">
                  {item.task.saveWarning}
                </p>
              ) : null}
              {item.volumeWarning && (
                <p className="mt-1 wrap-anywhere text-warning-foreground">
                  {item.volumeWarning}
                </p>
              )}
              {item.error ? (
                <p className="mt-1 wrap-anywhere text-destructive">
                  {item.error}
                </p>
              ) : null}
              {item.blockedReason ? (
                <p className="mt-1 text-destructive">{item.blockedReason}</p>
              ) : null}
            </div>
            <QueueStateBadge item={item} />
            {!settled && item.task ? (
              <Button
                size="sm"
                variant="ghost"
                className="gap-0 px-2 text-xs text-primary"
                aria-haspopup="dialog"
                aria-describedby={`queue-file-${item.id}`}
                onClick={() => onView(item.id, "details")}
              >
                详情
                <ChevronRight className="size-3.5" />
              </Button>
            ) : null}
            {showCancelCurrent && item.id === queue.currentItemId && (
              <Button
                size="sm"
                variant="ghost"
                className="byte-queue-cancel px-2 text-xs text-destructive hover:text-destructive"
                title="取消当前项后继续下一项"
                disabled={cancellingTask}
                aria-busy={cancellingTask}
                onClick={onCancelTask}
              >
                {cancellingTask ? "正在停止…" : "取消当前项"}
              </Button>
            )}
            {item.task?.rootExtractionCompleted ? (
              <Button
                size="icon-sm"
                variant="ghost"
                title="打开输出目录"
                aria-label={`打开输出目录 ${files[index].label}`}
                onClick={() => onOpenOutput(item.task!.outputDirectory)}
              >
                <FolderOpen />
              </Button>
            ) : null}
            {!queue.running ? (
              <>
                {pending > 1 &&
                item.state === "waiting" &&
                !item.blockedReason ? (
                  <>
                    <Button
                      size="icon-sm"
                      title="上移"
                      variant="ghost"
                      aria-label={`上移 ${files[index].label}`}
                      disabled={editingDisabled || waiting[0]?.id === item.id}
                      onClick={() => recoveryQueue.moveWaiting(item.id, "up")}
                    >
                      <ArrowUp />
                    </Button>
                    <Button
                      size="icon-sm"
                      title="下移"
                      variant="ghost"
                      aria-label={`下移 ${files[index].label}`}
                      disabled={
                        editingDisabled || waiting.at(-1)?.id === item.id
                      }
                      onClick={() => recoveryQueue.moveWaiting(item.id, "down")}
                    >
                      <ArrowDown />
                    </Button>
                  </>
                ) : null}
                <Button
                  size="icon-sm"
                  variant="ghost"
                  disabled={editingDisabled}
                  title="移除"
                  aria-label={`移除 ${files[index].label}`}
                  onClick={() => recoveryQueue.remove(item.id)}
                >
                  <X />
                </Button>
              </>
            ) : null}
          </li>
        ))}
      </ol>
      {!settled && !queue.running && (
        <div className="byte-queue-footer mt-4 grid shrink-0 gap-2">
          {(pending > 0 || failed) && (
            <>
              <Label htmlFor="batch-known-password" className="text-xs">
                本批次优先密码（可选）
              </Label>
              <Input
                id="batch-known-password"
                type="password"
                autoComplete="off"
                value={knownPassword}
                onChange={(event) => onPasswordChange(event.target.value)}
                disabled={editingDisabled}
                placeholder="留空使用历史密码和字典"
              />
            </>
          )}
          <div className="flex flex-wrap items-center justify-between gap-2">
            {failed && (
              <Button
                size="sm"
                variant="outline"
                aria-label="将失败与取消项重新排队"
                disabled={editingDisabled}
                onClick={() => recoveryQueue.retryFailed()}
              >
                <RotateCcw data-icon="inline-start" />
                重新排队
              </Button>
            )}
            {pending > 0 ? (
              <Button
                size="sm"
                className="flex-1"
                disabled={editingDisabled}
                onClick={onStart}
              >
                <Play data-icon="inline-start" />
                {queue.paused ? "继续处理" : "按顺序处理"} {pending} 项
              </Button>
            ) : (
              <span className="text-xs text-muted-foreground">
                暂无待处理任务
              </span>
            )}
          </div>
          <p className="text-xs leading-relaxed text-muted-foreground">
            {pending > 0 &&
              (selectedCount
                ? "勾选仅用于管理，开始后仍会处理全部等待项。"
                : "新任务使用当前选项，失败后继续下一项。")}
            {failed && "失败和取消项重新排队时保留原选项。"}
            {!memoryEnabled && "退出应用会清空队列。"}
          </p>
        </div>
      )}
    </section>
  )
}
