"use client"

import * as React from "react"
import { Button } from "@/components/ui/button"
import { isDesktopRuntime } from "@/lib/runtime"
import { recoveryQueueJournal } from "@/lib/recovery-queue-session"

export function QueueMemoryPanel({ disabled }: { disabled: boolean }) {
  const journal = React.useSyncExternalStore(
    recoveryQueueJournal.subscribe,
    recoveryQueueJournal.getSnapshot,
    recoveryQueueJournal.getSnapshot
  )
  return (
    <section
      aria-label="任务记忆"
      className="mt-3 rounded-xl border bg-card p-3 text-xs"
    >
      <label className="flex items-center gap-2 font-medium">
        <input
          type="checkbox"
          checked={journal.enabled}
          disabled={
            disabled ||
            !journal.ready ||
            journal.saving ||
            journal.failure === "load" ||
            !isDesktopRuntime()
          }
          onChange={(event) => {
            void recoveryQueueJournal
              .setEnabled(event.target.checked)
              .catch(() => {})
          }}
        />
        记住任务队列
        {journal.saving ? (
          <span className="font-normal text-muted-foreground">正在保存…</span>
        ) : null}
      </label>
      <p className="byte-memory-help mt-1 leading-relaxed text-muted-foreground">
        队列只保存路径、选项和状态。重启后需手动重跑未完成项，按需重新输入密码。关闭后清除本机保存的队列。
      </p>
      {journal.restored > 0 ? (
        <p className="mt-1">
          已找回 {journal.restored}{" "}
          项；需要时请重新输入密码。缺失或发生变化的文件需移除后重新添加。
        </p>
      ) : null}
      {journal.error ? (
        <div role="alert" className="mt-2 space-y-2 text-destructive">
          <p>队列记忆读写失败：{journal.error}</p>
          <Button
            size="xs"
            variant="outline"
            disabled={disabled || !journal.ready || journal.saving}
            onClick={() => void recoveryQueueJournal.retry().catch(() => {})}
          >
            {journal.failure === "load"
              ? "重新读取"
              : journal.failure === "disable"
                ? "重试关闭"
                : "重试保存"}
          </Button>
          <Button
            size="xs"
            variant="outline"
            disabled={disabled || !journal.ready || journal.saving}
            onClick={() => {
              void recoveryQueueJournal.setEnabled(false).catch(() => {})
            }}
          >
            关闭并清除队列记忆
          </Button>
        </div>
      ) : null}
    </section>
  )
}
