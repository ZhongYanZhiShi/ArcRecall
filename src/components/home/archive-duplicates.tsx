"use client"

import * as React from "react"
import { CopyCheck } from "lucide-react"
import { Button } from "@/components/ui/button"
import { ScrollArea } from "@/components/ui/scroll-area"
import {
  Sheet,
  SheetContent,
  SheetHeader,
  SheetTitle,
  SheetDescription,
} from "@/components/ui/sheet"
import {
  checkArchiveDuplicates,
  cancelDuplicateCheck,
  type ArchiveDuplicateReport,
} from "@/lib/archive-duplicates"
import { openOutputDirectory } from "@/lib/recovery"

export function ArchiveDuplicates({
  paths,
  compact = false,
  disabled,
  onBusyChange,
  onRemove,
}: {
  paths: string[]
  compact?: boolean
  disabled: boolean
  onBusyChange?: (busy: boolean) => void
  onRemove?: (path: string) => void
}) {
  const [open, setOpen] = React.useState(false)
  const [busy, setBusy] = React.useState(false)
  const [result, setResult] = React.useState<ArchiveDuplicateReport | null>(
    null
  )
  const [error, setError] = React.useState<string | null>(null)
  const [removed, setRemoved] = React.useState<Set<string>>(new Set())
  const [cancelling, setCancelling] = React.useState(false)
  const active = React.useRef<string | null>(null)
  async function run() {
    if (active.current || disabled || !paths.length) return
    const id = crypto.randomUUID()
    active.current = id
    const snapshot = [...paths]
    setOpen(true)
    setBusy(true)
    setResult(null)
    setRemoved(new Set())
    setError(null)
    onBusyChange?.(true)
    try {
      setResult(await checkArchiveDuplicates(id, snapshot))
    } catch (reason) {
      setError(String(reason))
    } finally {
      active.current = null
      setBusy(false)
      setCancelling(false)
      onBusyChange?.(false)
    }
  }
  return (
    <>
      <Button
        variant={compact ? "ghost" : "outline"}
        size={compact ? "xs" : "sm"}
        hidden={compact && !paths.length}
        aria-label="检查重复归档"
        disabled={disabled || busy || !paths.length}
        onClick={() => void run()}
      >
        {!compact && <CopyCheck data-icon="inline-start" />}
        {compact ? "检查重复" : "检查重复归档"}
      </Button>
      <Sheet
        open={open}
        onOpenChange={(next) => {
          if (!busy) setOpen(next)
        }}
      >
        <SheetContent className="flex w-full flex-col sm:max-w-2xl">
          <SheetHeader>
            <SheetTitle>重复归档检查</SheetTitle>
            <SheetDescription>
              读取归档及其全部分卷，按内容比较本批文件和成功解压历史。检查不解压、不修改文件，也不会自动跳过任务。
            </SheetDescription>
          </SheetHeader>
          <div className="flex min-h-0 flex-1 flex-col gap-3 px-4 pb-4">
            {busy && (
              <p role="status">正在读取文件内容，大文件可能需要较长时间…</p>
            )}
            {error && (
              <p role="alert" className="text-sm text-destructive">
                {error}
              </p>
            )}
            {busy && (
              <Button
                variant="outline"
                disabled={cancelling}
                onClick={() => {
                  if (!active.current) return
                  setCancelling(true)
                  void cancelDuplicateCheck(active.current).catch((reason) => {
                    setError(String(reason))
                    setCancelling(false)
                  })
                }}
              >
                {cancelling ? "正在取消…" : "取消检查"}
              </Button>
            )}
            {result && (
              <>
                <p role="status" className="text-sm">
                  {result.cancelled
                    ? "检查已取消，以下为已检查结果。"
                    : `已检查 ${result.items.length} 项。`}
                  历史仅代表对应归档曾成功解压，输出目录存在不保证内容未被修改。
                </p>
                <ScrollArea className="min-h-0 flex-1">
                  <ul className="space-y-3 p-1">
                    {result.items.map((item, index) => (
                      <li
                        key={index}
                        className="space-y-2 rounded-lg border p-3 text-sm"
                      >
                        <p className="font-medium break-all">{item.path}</p>
                        {item.error && (
                          <p className="text-destructive">
                            未能完整检查：{item.error}
                          </p>
                        )}
                        {item.sameAs && (
                          <p className="break-all">
                            与本批归档内容相同：{item.sameAs}
                          </p>
                        )}
                        {item.previous && (
                          <>
                            <p>
                              曾于{" "}
                              {new Date(
                                item.previous.verifiedAtMs
                              ).toLocaleString()}{" "}
                              解压此归档。
                            </p>
                            <p className="break-all">
                              历史输出：
                              {item.previous.outputDirectory ||
                                "旧记录没有输出位置"}
                            </p>
                            {item.outputAvailable ? (
                              <Button
                                size="sm"
                                variant="outline"
                                onClick={() =>
                                  void openOutputDirectory(
                                    item.previous!.outputDirectory!
                                  ).catch((reason) => setError(String(reason)))
                                }
                              >
                                打开历史输出
                              </Button>
                            ) : (
                              <p className="text-muted-foreground">
                                历史输出目录已不存在或无法访问，可重新处理。
                              </p>
                            )}
                          </>
                        )}
                        {!item.error && !item.sameAs && !item.previous && (
                          <p className="text-muted-foreground">
                            本次检查未发现相同内容或成功历史。
                          </p>
                        )}
                        {onRemove &&
                          (item.sameAs || item.previous) &&
                          !item.error && (
                            <Button
                              size="sm"
                              variant="outline"
                              disabled={disabled || removed.has(item.path)}
                              onClick={() => {
                                onRemove(item.path)
                                setRemoved(
                                  (current) => new Set([...current, item.path])
                                )
                              }}
                            >
                              {removed.has(item.path)
                                ? "已从队列移除"
                                : "从队列移除此项"}
                            </Button>
                          )}
                      </li>
                    ))}
                  </ul>
                </ScrollArea>
              </>
            )}
            {!busy && (
              <div className="flex flex-wrap gap-2">
                <Button onClick={() => setOpen(false)}>
                  返回，保留待处理任务
                </Button>
                <Button
                  variant="outline"
                  disabled={disabled}
                  onClick={() => void run()}
                >
                  重新检查
                </Button>
              </div>
            )}
          </div>
        </SheetContent>
      </Sheet>
    </>
  )
}
