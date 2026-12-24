"use client"

import * as React from "react"
import { FolderOpen, X } from "lucide-react"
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
} from "@/components/home/recovery-view-utils"
import { archivePathKey, type QueueSnapshot } from "@/lib/recovery-queue"
import { recoveryQueue } from "@/lib/recovery-queue-session"

const LABELS = {
  waiting: "等待",
  analyzing: "识别中",
  running: "处理中",
  success: "已完成",
  failed: "失败",
  cancelled: "已取消",
}

export function RecoveryQueuePanel({
  queue,
  viewedTaskId,
  disabled,
  onStart,
  onView,
  onOpenOutput,
  knownPassword,
  onPasswordChange,
}: {
  queue: QueueSnapshot
  viewedTaskId?: string
  disabled: boolean
  onStart: () => void
  onView: (id: number) => void
  onOpenOutput: (path: string) => void
  knownPassword: string
  onPasswordChange: (value: string) => void
}) {
  const [selected, setSelected] = React.useState<Set<number>>(new Set())
  const [presetBusy, setPresetBusy] = React.useState(false)
  const [integrityBusy, setIntegrityBusy] = React.useState(false)
  const [duplicatesBusy, setDuplicatesBusy] = React.useState(false)
  const listRef = React.useRef<HTMLOListElement>(null)
  const settled =
    queue.items.length > 0 &&
    !queue.running &&
    queue.items.every((item) => item.state === "success")

  React.useLayoutEffect(() => {
    const list = listRef.current
    if (!settled || !list) return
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
  }, [settled, viewedTaskId])

  if (queue.items.length === 0) return null
  const waiting = queue.items.filter(
    (item) => item.state === "waiting" && !item.blockedReason
  )
  const pending = waiting.length
  const selectedIds = queue.items
    .filter((item) => selected.has(item.id))
    .map((item) => item.id)
  const selectedWaitingIds = waiting
    .filter((item) => selected.has(item.id))
    .map((item) => item.id)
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
  const canRetryStop =
    currentTask?.running && currentTask.phase !== "savingRecord"
  return (
    <section
      aria-label="批次队列"
      data-settled={settled}
      className="mt-3 shrink-0 rounded-2xl border bg-card p-3"
    >
      <div className="flex flex-wrap items-center justify-between gap-2">
        <p className="text-sm font-medium">
          批次队列 · {queue.items.length} 项
        </p>
        <div className="flex flex-wrap gap-2">
          {queue.running ? (
            <>
              <Button
                size="xs"
                variant="outline"
                disabled={queue.stopping}
                onClick={() =>
                  queue.pauseRequested
                    ? recoveryQueue.cancelPause()
                    : recoveryQueue.pauseAfterCurrent()
                }
              >
                {queue.pauseRequested ? "取消暂停安排" : "当前项完成后暂停"}
              </Button>
              <Button
                size="xs"
                variant="outline"
                disabled={queue.cancelling || (queue.stopping && !canRetryStop)}
                aria-busy={queue.cancelling}
                onClick={() => void recoveryQueue.stop()}
              >
                {queue.cancelling
                  ? "正在停止"
                  : queue.stopping && canRetryStop
                    ? "再次请求停止"
                    : queue.stopping
                      ? "正在停止"
                      : "停止批次"}
              </Button>
            </>
          ) : (
            <>
              {failed ? (
                <Button
                  size="xs"
                  variant="outline"
                  disabled={editingDisabled}
                  onClick={() => recoveryQueue.retryFailed()}
                >
                  将失败与取消项重新排队
                </Button>
              ) : null}
              <Button
                size="xs"
                variant="ghost"
                disabled={editingDisabled}
                onClick={() => recoveryQueue.clear()}
              >
                清空队列
              </Button>
              {!settled && (
                <Button
                  size="xs"
                  disabled={editingDisabled || pending === 0}
                  onClick={onStart}
                >
                  {pending > 0
                    ? `${queue.paused ? "继续处理" : "按顺序处理"} ${pending} 项`
                    : "暂无待处理任务"}
                </Button>
              )}
            </>
          )}
        </div>
      </div>
      {!settled && (
        <p className="mt-1 text-xs leading-relaxed text-muted-foreground">
          新任务按当前选项逐项处理，重试项保留原选项；失败后继续，停止会保留等待项。未启用任务记忆时，退出应用后队列清空。
        </p>
      )}
      {queue.pauseRequested || queue.paused ? (
        <p role="status" className="mt-2 text-xs text-primary">
          {queue.pauseRequested
            ? "已安排暂停：当前归档仍会完成处理，随后保留等待项。"
            : "队列已暂停，可调整等待项后继续处理。"}
        </p>
      ) : null}
      {(!settled || selectedIds.length > 0 || integrityBusy) && (
        <div className="mt-3 flex flex-wrap items-center gap-2">
          {!settled && (
            <Button
              size="xs"
              variant="outline"
              disabled={editingDisabled || !pending}
              onClick={() =>
                setSelected(new Set(waiting.map((item) => item.id)))
              }
            >
              选择等待项
            </Button>
          )}
          <Button
            size="xs"
            variant="ghost"
            disabled={editingDisabled || !selectedIds.length}
            onClick={() => setSelected(new Set())}
          >
            清除选择
          </Button>
          <Button
            size="xs"
            variant="outline"
            disabled={editingDisabled || !selectedIds.length}
            onClick={() => {
              recoveryQueue.removeMany(selectedIds)
              setSelected(new Set())
            }}
          >
            移除所选 {selectedIds.length} 项
          </Button>
          {!settled && (
            <QueuePresetApply
              ids={selectedWaitingIds}
              disabled={
                disabled || queue.running || integrityBusy || duplicatesBusy
              }
              onBusyChange={setPresetBusy}
            />
          )}
          <BatchIntegrityCheck
            paths={queue.items
              .filter((item) => selected.has(item.id))
              .map((item) => item.path)}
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
              paths={waiting
                .filter((item) => selected.has(item.id))
                .map((item) => item.path)}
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
      )}
      {!settled && (
        <div className="mt-3 grid items-center gap-2 sm:grid-cols-[auto_1fr]">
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
        </div>
      )}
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
        {queue.items.map((item) => (
          <li
            key={item.id}
            aria-current={
              settled && item.task && item.task.taskId === viewedTaskId
                ? "true"
                : undefined
            }
            className="flex min-w-0 flex-wrap items-center gap-2 rounded-lg bg-muted/30 p-2 text-xs"
          >
            <Checkbox
              aria-label={`选择队列项 ${archiveNameFromPath(item.path)}`}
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
            <div className="min-w-0 flex-1 basis-32">
              {settled && item.task ? (
                <Button
                  variant="ghost"
                  size="sm"
                  className="byte-queue-file max-w-full justify-start px-1"
                  title={item.path}
                  aria-label={`查看详情 ${archiveNameFromPath(item.path)}`}
                  onClick={() => onView(item.id)}
                >
                  <span className="max-w-full truncate">
                    {archiveNameFromPath(item.path)}
                  </span>
                  <span className="byte-queue-stats hidden max-w-full truncate text-xs font-normal text-muted-foreground tabular-nums">
                    {item.task.recursiveEnabled &&
                      `检查 ${formatCount(item.task.scannedFileCount)} 个文件 · `}
                    {formatCompactElapsed(item.task.elapsedMs)}
                  </span>
                </Button>
              ) : (
                <p className="truncate" title={item.path}>
                  {archiveNameFromPath(item.path)}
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
              {item.error ? (
                <p className="mt-1 break-words text-destructive">
                  {item.error}
                </p>
              ) : null}
              {item.blockedReason ? (
                <p className="mt-1 text-destructive">{item.blockedReason}</p>
              ) : null}
            </div>
            <Badge
              variant={
                item.state === "success" &&
                item.task &&
                hasIncompleteRecursiveScan(item.task)
                  ? "warning"
                  : "secondary"
              }
            >
              {item.state === "success" &&
              item.task &&
              hasIncompleteRecursiveScan(item.task)
                ? item.task.skippedScanDirectories?.length
                  ? "待补扫"
                  : "部分完成"
                : LABELS[item.state]}
            </Badge>
            {!settled && item.task ? (
              <Button size="xs" variant="ghost" onClick={() => onView(item.id)}>
                详情
              </Button>
            ) : null}
            {item.task?.rootExtractionCompleted ? (
              <Button
                size={settled ? "icon-sm" : "xs"}
                variant="ghost"
                title="打开输出目录"
                aria-label={
                  settled
                    ? `打开输出目录 ${archiveNameFromPath(item.path)}`
                    : undefined
                }
                onClick={() => onOpenOutput(item.task!.outputDirectory)}
              >
                {settled ? <FolderOpen /> : "打开输出目录"}
              </Button>
            ) : null}
            {!queue.running ? (
              <>
                {item.state === "waiting" && !item.blockedReason ? (
                  <>
                    <Button
                      size="xs"
                      variant="ghost"
                      aria-label={`上移 ${archiveNameFromPath(item.path)}`}
                      disabled={editingDisabled || waiting[0]?.id === item.id}
                      onClick={() => recoveryQueue.moveWaiting(item.id, "up")}
                    >
                      上移
                    </Button>
                    <Button
                      size="xs"
                      variant="ghost"
                      aria-label={`下移 ${archiveNameFromPath(item.path)}`}
                      disabled={
                        editingDisabled || waiting.at(-1)?.id === item.id
                      }
                      onClick={() => recoveryQueue.moveWaiting(item.id, "down")}
                    >
                      下移
                    </Button>
                  </>
                ) : null}
                <Button
                  size={settled ? "icon-sm" : "xs"}
                  variant="ghost"
                  disabled={editingDisabled}
                  title="移除"
                  aria-label={`移除 ${archiveNameFromPath(item.path)}`}
                  onClick={() => recoveryQueue.remove(item.id)}
                >
                  {settled ? <X /> : "移除"}
                </Button>
              </>
            ) : null}
          </li>
        ))}
      </ol>
    </section>
  )
}
