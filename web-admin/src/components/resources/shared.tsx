import { useAdminResources, useSharedProxies } from "@/components/AdminResources"
import { useCallback } from "react"
import { toast } from "sonner"
import { Label } from "@/components/ui/label"
import { resolveSync, type SyncReport } from "@/lib/resources"

function notifySync(message: string, sync: SyncReport | undefined, signal: AbortSignal) {
  if (!sync) {
    toast.success(message)
    return
  }
  const queued = sync.queued.length
  const offline = sync.needs_sync.filter((item) => item.reason === "offline").length
  const otherFailures = sync.needs_sync.length - offline
  if (queued) toast.success(`${message}；已向 ${queued} 个节点下发配置，正在等待 Agent 应用`)
  else if (sync.pending?.length) toast.success(`${message}；${sync.pending.length} 个节点等待同步`)
  else if (!sync.needs_sync.length) toast.success(message)
  if (offline) toast.warning(`${offline} 个节点当前离线，将在 Agent 重连时自动同步`)
  if (otherFailures) toast.error(`${otherFailures} 个节点未能排队同步，请检查节点配置或命令队列`)

  if (queued) {
    void resolveSync(sync, signal).then((result) => {
      if (result.failed.length) {
        toast.error(`有 ${result.failed.length} 个节点应用配置失败：${result.failed.map((item) => `${item.node_id}（${item.message}）`).join("、")}`)
      }
      if (result.pending.length) {
        toast.warning(`${result.pending.length} 个节点仍未返回应用结果；可在节点重连后自动同步`)
      }
      if (result.succeeded.length) {
        toast.success(`配置已在 ${result.succeeded.length} 个节点应用`)
      }
    }).catch((error) => { if (!signal.aborted) toast.error(`查询配置同步结果失败：${(error as Error).message}`) })
  }
}

export function useNotifySync() {
  const { syncSignal } = useAdminResources()
  return (message: string, sync?: SyncReport) => notifySync(message, sync, syncSignal())
}

export type Go = (to: string) => void

export function copyText(value: string) {
  if (!navigator.clipboard) return toast.error("无法访问剪贴板")
  navigator.clipboard.writeText(value).then(
    () => toast.success("已复制"),
    () => toast.error("复制失败"),
  )
}

export function Field({ label, hint, children, className = "" }: {
  label: string
  hint?: string
  children: React.ReactNode
  className?: string
}) {
  return (
    <div className={`space-y-2 ${className}`}>
      <Label className="text-sm font-medium">{label}</Label>
      {children}
      {hint && <p className="text-xs leading-relaxed text-muted-foreground">{hint}</p>}
    </div>
  )
}

export function useAllProxies() {
  const result = useSharedProxies()
  const { proxies, users, invalidateAuthorizations } = useAdminResources()
  const reload = useCallback(() => {
    invalidateAuthorizations()
    void proxies.refresh(true)
    void users.refresh(true)
  }, [proxies, users, invalidateAuthorizations])
  return { ...result, reload }
}
