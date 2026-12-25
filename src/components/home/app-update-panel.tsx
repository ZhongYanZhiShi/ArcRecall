"use client"

import { useAppUpdate } from "@/components/update-provider"
import { openUrl } from "@tauri-apps/plugin-opener"
import { toast } from "sonner"
import { Button } from "@/components/ui/button"
import { AppUpdateDetails } from "@/components/app-update-details"
import {
  Card,
  CardHeader,
  CardContent,
  CardTitle,
  CardDescription,
} from "@/components/ui/card"
import {
  Field,
  FieldContent,
  FieldDescription,
  FieldLabel,
} from "@/components/ui/field"
import { Switch } from "@/components/ui/switch"
import { Separator } from "@/components/ui/separator"

const releases = "https://github.com/ZhongYanZhiShi/ArcRecall/releases/latest"

export function AppUpdatePanel() {
  const {
    status,
    desktop,
    loaded,
    savingAutomatic,
    setAutomatic,
    error,
    check,
    busy,
  } = useAppUpdate()
  const disabled = !desktop || !loaded || savingAutomatic
  return (
    <Card size="sm">
      <CardHeader className="border-b border-border/80">
        <CardTitle>应用更新</CardTitle>
        <CardDescription>
          当前版本 {status.currentVersion ? `v${status.currentVersion}` : "—"}
        </CardDescription>
      </CardHeader>
      <CardContent className="flex flex-col gap-4">
        {!desktop ? (
          <p className="text-sm text-muted-foreground">
            更新功能仅在桌面应用中可用。
          </p>
        ) : !loaded && error ? (
          <div className="flex flex-col items-start gap-2">
            <p role="alert" className="text-sm break-all">
              {error}
            </p>
            <Button disabled={busy} onClick={() => void check()}>
              重新尝试
            </Button>
          </div>
        ) : !loaded ? (
          <p role="status">正在读取更新状态…</p>
        ) : !status.configured ? (
          <div className="flex flex-col items-start gap-2">
            <p className="text-sm text-muted-foreground">
              此版本未启用在线更新。请在官网核对版本并下载适用的安装包。
            </p>
            <Button
              variant="outline"
              onClick={() =>
                void openUrl(releases).catch(() =>
                  toast.error("无法打开浏览器，请手动访问", {
                    description: releases,
                  })
                )
              }
            >
              检查更新（前往官网下载）
            </Button>
          </div>
        ) : (
          <AppUpdateDetails />
        )}
        <Separator />
        <Field orientation="horizontal" data-disabled={disabled}>
          <FieldContent>
            <FieldLabel htmlFor="auto-update">自动下载更新</FieldLabel>
            <FieldDescription id="auto-update-description">
              {loaded && !status.configured
                ? "偏好会保存在本机，启用在线更新后生效。"
                : status.phase === "downloading"
                  ? "当前下载会继续。关闭后，后续版本需手动下载。"
                  : "启动时检查更新。开启后每 6 小时检查并自动下载，安装前由你确认。"}
            </FieldDescription>
          </FieldContent>
          <Switch
            id="auto-update"
            aria-describedby="auto-update-description"
            checked={status.autoUpdate}
            disabled={disabled}
            onCheckedChange={(value) => void setAutomatic(value)}
          />
        </Field>
      </CardContent>
    </Card>
  )
}
