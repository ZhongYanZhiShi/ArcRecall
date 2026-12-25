"use client"

import * as React from "react"
import { FileSearch } from "lucide-react"
import { Button } from "@/components/ui/button"
import { Input } from "@/components/ui/input"
import { Checkbox } from "@/components/ui/checkbox"
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group"
import { pickOutputDirectory, openOutputDirectory } from "@/lib/recovery"
import { ScrollArea } from "@/components/ui/scroll-area"
import {
  Sheet,
  SheetContent,
  SheetHeader,
  SheetTitle,
  SheetDescription,
} from "@/components/ui/sheet"
import {
  previewArchive,
  queryArchivePreview,
  selectArchivePreviewMatches,
  closeArchivePreview,
  type ArchivePreview,
  type ArchivePreviewQuery,
} from "@/lib/workflows"
import {
  runArchiveAction,
  cancelArchiveAction,
  type ArchiveActionResult,
} from "@/lib/workflows"

export function ArchivePreviewButton({
  path,
  password,
  disabled,
}: {
  path: string
  password: string
  disabled: boolean
}) {
  const [open, setOpen] = React.useState(false)
  const [result, setResult] = React.useState<ArchivePreview | null>(null)
  const [error, setError] = React.useState<string | null>(null)
  const [busy, setBusy] = React.useState(false)
  const [search, setSearch] = React.useState("")
  const [kind, setKind] = React.useState<ArchivePreviewQuery["kind"]>("all")
  const [extension, setExtension] = React.useState("")
  const [applied, setApplied] = React.useState<ArchivePreviewQuery>({
    text: "",
    kind: "all",
    extension: "",
    skip: 0,
  })
  const [page, setPage] = React.useState(0)
  const [selected, setSelected] = React.useState<Set<string>>(new Set())
  const [action, setAction] = React.useState<"check" | "extract" | null>(null)
  const [outcome, setOutcome] = React.useState<ArchiveActionResult | null>(null)
  const [cancelling, setCancelling] = React.useState(false)
  const actionId = React.useRef<string | null>(null)
  const previewId = React.useRef<string | null>(null)
  const working = React.useRef(false)
  async function load() {
    if (working.current) return
    working.current = true
    setOpen(true)
    setBusy(true)
    setError(null)
    setResult(null)
    setSelected(new Set())
    setOutcome(null)
    setSearch("")
    setKind("all")
    setExtension("")
    setPage(0)
    try {
      if (previewId.current) await closeArchivePreview(previewId.current)
      const id = crypto.randomUUID()
      previewId.current = id
      const next = await previewArchive(path, password, id)
      // Activity preserves this archive's state while hidden. Its in-flight
      // request must settle that state too; working prevents overlapping loads.
      setResult(next)
      setApplied({ text: "", kind: "all", extension: "", skip: 0 })
    } catch (reason) {
      setError(String(reason))
    } finally {
      working.current = false
      setBusy(false)
    }
  }
  async function query(nextQuery: ArchivePreviewQuery) {
    if (working.current || !result) return
    working.current = true
    setBusy(true)
    setError(null)
    try {
      const next = await queryArchivePreview(result.sessionId, nextQuery)
      setResult(next)
      setApplied(nextQuery)
      setPage(Math.floor(nextQuery.skip / 100))
    } catch (reason) {
      setError(String(reason))
    } finally {
      working.current = false
      setBusy(false)
    }
  }
  async function selectMatches() {
    if (working.current || !result) return
    working.current = true
    setBusy(true)
    setError(null)
    try {
      const paths = await selectArchivePreviewMatches(result.sessionId, applied)
      const next = new Set([...selected, ...paths])
      if (next.size > 100_000)
        throw new Error("单次最多选择 10 万项，请清空选择或缩小范围。")
      setSelected(next)
    } catch (reason) {
      setError(String(reason))
    } finally {
      working.current = false
      setBusy(false)
    }
  }
  async function execute(kind: "check" | "extract") {
    if (working.current) return
    working.current = true
    setAction(kind)
    setError(null)
    setOutcome(null)
    try {
      const output = kind === "extract" ? await pickOutputDirectory() : null
      if (kind === "extract" && !output) return
      const id = crypto.randomUUID()
      actionId.current = id
      setBusy(true)
      const next = await runArchiveAction(
        id,
        path,
        password,
        kind === "extract" ? [...selected] : null,
        output
      )
      setOutcome(next)
    } catch (reason) {
      setError(String(reason))
    } finally {
      actionId.current = null
      working.current = false
      setAction(null)
      setBusy(false)
      setCancelling(false)
    }
  }
  const matches = result?.entries ?? []
  return (
    <>
      <Button
        size="sm"
        variant="outline"
        disabled={disabled || busy}
        onClick={() => void load()}
      >
        <FileSearch data-icon="inline-start" />
        预览内容
      </Button>
      <Sheet
        open={open}
        onOpenChange={(next) => {
          if (!action) {
            setOpen(next)
            if (!next && previewId.current) {
              void closeArchivePreview(previewId.current).catch((reason) =>
                setError(String(reason))
              )
            }
          }
        }}
      >
        <SheetContent className="flex w-full flex-col sm:max-w-2xl">
          <SheetHeader>
            <SheetTitle>归档内容预览</SheetTitle>
            <SheetDescription>
              搜索覆盖整个归档，选择目录包含其全部子条目。提取到新建文件夹，执行前重新检查目录。使用已知密码，不展开嵌套归档。
            </SheetDescription>
          </SheetHeader>
          <div className="flex min-h-0 flex-1 flex-col gap-3 px-4 pb-4">
            {busy && (
              <p role="status" className="text-sm">
                {action === "check"
                  ? "正在检查整包数据…"
                  : action === "extract"
                    ? "正在提取所选条目…"
                    : "正在读取或查询完整目录…"}
              </p>
            )}
            {error && (
              <p role="alert" className="text-sm text-destructive">
                {error}
              </p>
            )}
            <div className="flex flex-wrap gap-2">
              <Button
                variant="outline"
                disabled={busy || !!action}
                onClick={() => void execute("check")}
              >
                检查完整性
              </Button>
              <Button
                disabled={
                  busy || !!action || !selected.size || !!result?.selectionError
                }
                onClick={() => void execute("extract")}
              >
                提取所选（{selected.size}）
              </Button>
              {action && (
                <Button
                  variant="outline"
                  disabled={!busy || cancelling}
                  onClick={() => {
                    const id = actionId.current
                    if (!id) return
                    setCancelling(true)
                    void cancelArchiveAction(id).catch((e) => {
                      setError(String(e))
                      setCancelling(false)
                    })
                  }}
                >
                  {cancelling ? "正在取消…" : "取消操作"}
                </Button>
              )}
            </div>
            {busy && !action && !result && (
              <Button
                variant="outline"
                disabled={cancelling}
                onClick={() => {
                  if (!previewId.current) return
                  setCancelling(true)
                  void closeArchivePreview(previewId.current)
                    .catch((reason) => setError(String(reason)))
                    .finally(() => setCancelling(false))
                }}
              >
                取消读取
              </Button>
            )}
            {outcome && (
              <div role="status" className="space-y-2 text-sm">
                <p>{outcome.message}</p>
                {outcome.outputDirectory && (
                  <>
                    <p className="break-all">{outcome.outputDirectory}</p>
                    <Button
                      variant="outline"
                      onClick={() =>
                        void openOutputDirectory(
                          outcome.outputDirectory!
                        ).catch((e) => setError(String(e)))
                      }
                    >
                      打开提取目录
                    </Button>
                  </>
                )}
              </div>
            )}
            {result && (
              <>
                <p className="text-sm">
                  {result.totalEntries.toLocaleString()} 项 · 声明大小{" "}
                  {result.totalBytes.toLocaleString()} 字节
                </p>
                {result.selectionError && (
                  <p role="alert" className="text-sm text-destructive">
                    {result.selectionError}
                  </p>
                )}
                <Input
                  disabled={busy || !!action}
                  aria-label="搜索归档内容"
                  placeholder="按路径搜索"
                  value={search}
                  onChange={(event) => {
                    setSearch(event.target.value)
                  }}
                  onKeyDown={(event) => {
                    if (event.key === "Enter")
                      void query({
                        text: search,
                        kind,
                        extension: kind === "directories" ? "" : extension,
                        skip: 0,
                      })
                  }}
                />
                <div className="flex flex-wrap items-center gap-2">
                  <ToggleGroup
                    aria-label="条目类型"
                    value={[kind]}
                    disabled={busy || !!action}
                    onValueChange={(value) => {
                      if (value[0])
                        setKind(value[0] as ArchivePreviewQuery["kind"])
                    }}
                  >
                    <ToggleGroupItem value="all">全部</ToggleGroupItem>
                    <ToggleGroupItem value="files">文件</ToggleGroupItem>
                    <ToggleGroupItem value="directories">目录</ToggleGroupItem>
                  </ToggleGroup>
                  <Input
                    className="w-36"
                    aria-label="按扩展名筛选"
                    placeholder="扩展名，如 txt"
                    value={extension}
                    disabled={busy || !!action || kind === "directories"}
                    onChange={(event) => setExtension(event.target.value)}
                  />
                  <Button
                    variant="outline"
                    disabled={busy || !!action}
                    onClick={() =>
                      void query({
                        text: search,
                        kind,
                        extension: kind === "directories" ? "" : extension,
                        skip: 0,
                      })
                    }
                  >
                    搜索全部条目
                  </Button>
                </div>
                <p className="text-xs text-muted-foreground">
                  当前查询匹配 {result.matchedCount.toLocaleString()}{" "}
                  项；选择会跨页保留。修改筛选后点击“搜索全部条目”。
                </p>
                <div className="flex gap-2">
                  <Button
                    variant="outline"
                    size="sm"
                    disabled={
                      busy ||
                      !!action ||
                      !!result.selectionError ||
                      result.matchedCount === 0
                    }
                    onClick={() => void selectMatches()}
                  >
                    选择筛选结果
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    disabled={busy || !!action || !selected.size}
                    onClick={() => setSelected(new Set())}
                  >
                    清空选择
                  </Button>
                </div>
                <ScrollArea className="min-h-0 flex-1">
                  <ul className="space-y-2">
                    {matches.map((entry, index) => (
                      <li key={index} className="rounded-lg border p-3 text-sm">
                        <div className="flex items-start gap-3">
                          <Checkbox
                            aria-label={`选择 ${entry.path}`}
                            checked={selected.has(entry.path)}
                            disabled={
                              busy ||
                              !!action ||
                              !!result.selectionError ||
                              entry.link
                            }
                            onCheckedChange={(checked) =>
                              setSelected((previous) => {
                                const next = new Set(previous)
                                if (checked) next.add(entry.path)
                                else next.delete(entry.path)
                                return next
                              })
                            }
                          />
                          <p className="break-all">
                            {entry.directory ? "目录" : "文件"} · {entry.path}
                          </p>
                        </div>
                        <p className="text-xs text-muted-foreground">
                          {entry.size.toLocaleString()} 字节
                          {entry.encrypted ? " · 已加密" : ""}
                        </p>
                      </li>
                    ))}
                  </ul>
                  {matches.length === 0 && (
                    <p className="text-sm">没有匹配的条目。</p>
                  )}
                </ScrollArea>
                <div className="flex items-center gap-2">
                  <Button
                    variant="outline"
                    disabled={busy || !!action || page === 0}
                    onClick={() =>
                      void query({ ...applied, skip: (page - 1) * 100 })
                    }
                  >
                    上一页
                  </Button>
                  <span className="text-sm">
                    {page + 1} /{" "}
                    {Math.max(1, Math.ceil(result.matchedCount / 100))}
                  </span>
                  <Button
                    variant="outline"
                    disabled={
                      busy ||
                      !!action ||
                      (page + 1) * 100 >= result.matchedCount
                    }
                    onClick={() =>
                      void query({ ...applied, skip: (page + 1) * 100 })
                    }
                  >
                    下一页
                  </Button>
                </div>
              </>
            )}
            <Button
              variant="outline"
              disabled={busy || !!action}
              onClick={() => void load()}
            >
              重新读取
            </Button>
          </div>
        </SheetContent>
      </Sheet>
    </>
  )
}
