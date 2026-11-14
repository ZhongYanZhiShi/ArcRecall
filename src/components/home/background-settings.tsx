"use client"

import * as React from "react"
import { Button } from "@/components/ui/button"
import { Label } from "@/components/ui/label"
import { Switch } from "@/components/ui/switch"
import {
  Card,
  CardHeader,
  CardTitle,
  CardDescription,
  CardContent,
} from "@/components/ui/card"
import { ToggleGroup, ToggleGroupItem } from "@/components/ui/toggle-group"
import {
  getSettings,
  updateSettings,
  getBackgroundStatus,
  type BackgroundSettings as Preferences,
  type BackgroundStatus,
} from "@/lib/settings"

export function BackgroundSettings({
  onBusyChange,
}: {
  onBusyChange?: (busy: boolean) => void
}) {
  const [preferences, setPreferences] = React.useState<Preferences | null>(null)
  const [status, setStatus] = React.useState<BackgroundStatus | null>(null)
  const [error, setError] = React.useState<string | null>(null)
  const [busy, setBusy] = React.useState(false)
  const [revision, setRevision] = React.useState(0)
  const operation = React.useRef(false)
  const preferencesVersion = React.useRef(0)
  const switchId = React.useId()
  React.useEffect(() => {
    let active = true
    const version = preferencesVersion.current
    let timer: ReturnType<typeof setTimeout> | undefined
    const poll = async () => {
      try {
        const next = await getBackgroundStatus()
        if (active) setStatus(next)
      } catch (reason) {
        if (active) setError(String(reason))
      }
      if (active) timer = setTimeout(() => void poll(), 1000)
    }
    void getSettings()
      .then((settings) => {
        if (active && preferencesVersion.current === version)
          setPreferences(
            settings.background ?? { lowLoad: false, preventSleep: false }
          )
      })
      .catch((reason) => {
        if (active) setError(String(reason))
      })
    void poll()
    return () => {
      active = false
      clearTimeout(timer)
    }
  }, [revision])
  React.useEffect(() => {
    onBusyChange?.(busy)
  }, [busy, onBusyChange])
  async function save(next: Preferences) {
    if (operation.current || !preferences || !status?.supported) return
    operation.current = true
    preferencesVersion.current += 1
    setBusy(true)
    setError(null)
    try {
      const settings = await updateSettings({ kind: "background", value: next })
      setPreferences(settings.background ?? next)
    } catch (reason) {
      setError(String(reason))
    } finally {
      operation.current = false
      setBusy(false)
    }
  }
  const disabled = busy || !preferences || !status?.supported
  return (
    <Card size="sm">
      <CardHeader>
        <CardTitle>后台任务</CardTitle>
        <CardDescription>
          修改后自动保存，低负载模式对随后启动的引擎进程生效。
        </CardDescription>
      </CardHeader>
      <CardContent className="space-y-4">
        <ToggleGroup
          aria-label="后台运行模式"
          variant="outline"
          value={[preferences?.lowLoad ? "low" : "standard"]}
          disabled={disabled}
          onValueChange={(value) => {
            if (value[0] && preferences)
              void save({ ...preferences, lowLoad: value[0] === "low" })
          }}
        >
          <ToggleGroupItem value="standard">标准</ToggleGroupItem>
          <ToggleGroupItem value="low">低负载</ToggleGroupItem>
        </ToggleGroup>
        <p className="text-sm text-muted-foreground">
          低负载会降低外部引擎优先级，每个引擎进程组最多使用 25% CPU
          配额，并降低 GPU 验密工作负载；处理时间可能延长。
        </p>
        <div className="flex items-center justify-between gap-4">
          <Label htmlFor={switchId}>任务运行时阻止自动休眠</Label>
          <Switch
            id={switchId}
            checked={preferences?.preventSleep ?? false}
            disabled={disabled}
            onCheckedChange={(checked) => {
              if (preferences)
                void save({ ...preferences, preventSleep: checked })
            }}
          />
        </div>
        <p className="text-sm text-muted-foreground">
          任务结束或关闭此选项后释放请求；屏幕仍可熄灭。手动睡眠、合盖及系统电源策略仍由
          Windows 决定。
        </p>
        <p role="status" className="text-sm">
          {busy
            ? "正在保存后台设置…"
            : !preferences || !status
              ? "正在读取后台设置…"
              : !status.supported
                ? "当前平台暂不支持这些选项。"
                : status.sleepRequestActive
                  ? `防休眠请求已启用 · ${status.activeTasks} 项任务正在运行`
                  : preferences.preventSleep
                    ? "任务空闲，未占用防休眠请求"
                    : "防休眠已关闭"}
        </p>
        {error && (
          <div className="space-y-2">
            <p role="alert" className="text-sm text-destructive">
              {error}
            </p>
            <Button
              variant="outline"
              disabled={busy}
              onClick={() => {
                setError(null)
                setRevision((value) => value + 1)
              }}
            >
              重新读取后台设置
            </Button>
          </div>
        )}
      </CardContent>
    </Card>
  )
}
