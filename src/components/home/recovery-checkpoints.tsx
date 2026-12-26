"use client"

import * as React from "react"
import { History, RefreshCw, Trash2 } from "lucide-react"
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "@/components/ui/alert-dialog"
import { Button } from "@/components/ui/button"
import {
  Sheet,
  SheetContent,
  SheetDescription,
  SheetHeader,
  SheetTitle,
} from "@/components/ui/sheet"
import {
  listRecoveryCheckpoints,
  deleteRecoveryCheckpoint,
  type RecoveryCheckpoint,
} from "@/lib/recovery"
import { archiveNameFromPath } from "./recovery-view-utils"

export function RecoveryCheckpoints({
  disabled,
  onResume,
}: {
  disabled: boolean
  onResume: (checkpoint: RecoveryCheckpoint) => Promise<void>
}) {
  const [open, setOpen] = React.useState(false)
  const [items, setItems] = React.useState<RecoveryCheckpoint[]>([])
  const [busy, setBusy] = React.useState(false)
  const [error, setError] = React.useState<string | null>(null)
  const [notice, setNotice] = React.useState("")
  const [confirmDelete, setConfirmDelete] = React.useState<string | null>(null)
  const [confirmClear, setConfirmClear] = React.useState(false)
  const active = React.useRef(false)
  const removable = items.filter((item) => !item.busy)
  const runningCount = items.length - removable.length

  async function perform(action: () => Promise<void>) {
    if (active.current) return
    active.current = true
    setBusy(true)
    setError(null)
    setNotice("")
    setConfirmDelete(null)
    try {
      await action()
    } catch (reason) {
      setError(String(reason))
    } finally {
      active.current = false
      setBusy(false)
    }
  }
  const refresh = () =>
    perform(async () => setItems(await listRecoveryCheckpoints()))

  function clearCheckpoints() {
    if (disabled || !removable.length) return
    setConfirmClear(false)
    void perform(async () => {
      // Only remove the confirmed entries. The native delete also locks each
      // checkpoint in case it became active after the drawer was opened.
      const deleted = new Set<string>()
      for (const { id } of removable) {
        try {
          await deleteRecoveryCheckpoint(id)
          deleted.add(id)
        } catch {
          // A locked or inaccessible checkpoint must not block the others.
        }
      }
      const failed = removable.length - deleted.size
      const summary = `已清空 ${deleted.size} 个断点。`
      let warning = failed ? `${failed} 个断点未能删除，请刷新后重试。` : ""
      try {
        setItems(await listRecoveryCheckpoints())
      } catch {
        setItems((current) => current.filter((item) => !deleted.has(item.id)))
        warning += "列表刷新失败，请手动刷新。"
      }
      if (warning) setError(summary + warning)
      else setNotice(summary)
    })
  }

  return (
    <>
      <Button
        variant="outline"
        size="sm"
        disabled={disabled || busy}
        onClick={() => {
          setOpen(true)
          setItems([])
          void refresh()
        }}
      >
        <History data-icon="inline-start" />
        继续密码恢复
      </Button>
      <Sheet
        open={open}
        onOpenChange={(value) => {
          if (!busy) setOpen(value)
        }}
      >
        <SheetContent className="flex flex-col sm:max-w-2xl">
          <SheetHeader className="shrink-0 px-4 pt-5 pr-14 pb-4 sm:pl-6">
            <SheetTitle>可继续的密码恢复</SheetTitle>
            <SheetDescription>
              使用中断时的字典快照，继续前检查归档及全部分卷。已完成的解压不会回滚；输出位置被占用时创建新目录。
            </SheetDescription>
          </SheetHeader>
          <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-4 pb-6 sm:px-6">
            <p className="text-xs text-muted-foreground">
              7-Zip 从已验证的候选之后继续；Hashcat / John
              从最近的引擎检查点继续，未保存的批次会重验。引擎尚未保存检查点时从该引擎开头继续。
              快照与引擎结果仅保留在本机，不包含在备份中，完成后自动清理。
            </p>
            <div className="flex flex-wrap items-center justify-between gap-2 border-b pb-3">
              <span className="text-sm font-medium">
                共 {items.length} 个断点
              </span>
              <div className="flex gap-2">
                <Button
                  variant="outline"
                  size="sm"
                  disabled={busy}
                  onClick={() => void refresh()}
                >
                  <RefreshCw data-icon="inline-start" />
                  刷新断点
                </Button>
                <Button
                  variant="destructive"
                  size="sm"
                  disabled={disabled || busy || !removable.length}
                  onClick={() => {
                    setConfirmDelete(null)
                    setConfirmClear(true)
                  }}
                >
                  <Trash2 data-icon="inline-start" />
                  清空断点
                </Button>
              </div>
            </div>
            {error && (
              <p role="alert" className="text-sm break-all text-destructive">
                {error}
              </p>
            )}
            {notice && (
              <p role="status" className="text-sm text-success">
                {notice}
              </p>
            )}
            {busy && (
              <p role="status" className="text-sm">
                正在处理…
              </p>
            )}
            {!busy && !error && !items.length && (
              <p className="text-sm text-muted-foreground">
                没有可继续的密码恢复任务。
              </p>
            )}
            {items.map((item) => (
              <section
                key={item.id}
                aria-label={
                  archiveNameFromPath(item.archivePath) || "损坏的断点"
                }
                className="space-y-3 rounded-xl border p-4"
              >
                <p className="font-medium break-all">
                  {archiveNameFromPath(item.archivePath) || "损坏的断点"}
                </p>
                <p className="text-xs break-all text-muted-foreground">
                  {item.archivePath}
                </p>
                <p className="text-xs break-all text-muted-foreground">
                  输出：{item.outputDirectory || "未知"}
                </p>
                <p className="text-sm">
                  {item.engine || "准备中"} · 字典{" "}
                  {item.candidateCount.toLocaleString()} 条
                  {item.engine === "7-Zip CPU" &&
                    ` · 已验证 ${item.completedCandidates.toLocaleString()} 条`}
                  {item.busy && " · 正在运行"}
                </p>
                {item.error && (
                  <p className="text-sm text-destructive">{item.error}</p>
                )}
                <div className="flex flex-wrap gap-2">
                  <Button
                    size="sm"
                    disabled={
                      disabled || busy || item.busy || Boolean(item.error)
                    }
                    onClick={() =>
                      void perform(async () => {
                        await onResume(item)
                        setOpen(false)
                      })
                    }
                  >
                    继续恢复
                  </Button>
                  {confirmDelete === item.id ? (
                    <>
                      <Button
                        size="sm"
                        variant="destructive"
                        disabled={busy || item.busy}
                        onClick={() =>
                          void perform(async () => {
                            await deleteRecoveryCheckpoint(item.id)
                            setItems((current) =>
                              current.filter((entry) => entry.id !== item.id)
                            )
                          })
                        }
                      >
                        确认删除断点
                      </Button>
                      <Button
                        size="sm"
                        variant="ghost"
                        disabled={busy}
                        onClick={() => setConfirmDelete(null)}
                      >
                        保留
                      </Button>
                      <p className="basis-full text-xs text-muted-foreground">
                        删除将清除已保存的验密进度和字典快照，原归档不受影响。
                      </p>
                    </>
                  ) : (
                    <Button
                      size="sm"
                      variant="outline"
                      disabled={busy || item.busy}
                      onClick={() => setConfirmDelete(item.id)}
                    >
                      删除断点
                    </Button>
                  )}
                </div>
              </section>
            ))}
          </div>
          <AlertDialog open={confirmClear} onOpenChange={setConfirmClear}>
            <AlertDialogContent>
              <AlertDialogHeader>
                <AlertDialogTitle>
                  清空 {removable.length} 个断点？
                </AlertDialogTitle>
                <AlertDialogDescription>
                  已保存的验密进度和字典快照将被永久删除。原归档、已解压的文件和字典不受影响。
                  {runningCount > 0 &&
                    `将保留 ${runningCount} 个正在运行的任务。`}
                </AlertDialogDescription>
              </AlertDialogHeader>
              <AlertDialogFooter>
                <AlertDialogCancel>取消</AlertDialogCancel>
                <AlertDialogAction
                  variant="destructive"
                  disabled={disabled || busy || !removable.length}
                  onClick={clearCheckpoints}
                >
                  确认清空
                </AlertDialogAction>
              </AlertDialogFooter>
            </AlertDialogContent>
          </AlertDialog>
        </SheetContent>
      </Sheet>
    </>
  )
}
