import { NodeSelectionList } from "./NodeSelectionList"
import { ExternalAuthorization, ExternalAuthorizedSummary } from "@/components/admin/ExternalProxies"
import { useAdminResources } from "@/components/AdminResources"
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react"
import { ChevronDown, ChevronRight } from "lucide-react"
import { toast } from "sonner"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Switch } from "@/components/ui/switch"
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table"
import { Skeleton } from "@/components/ui/skeleton"
import { TooltipProvider } from "@/components/ui/tooltip"
import { AdminConfirmDialog as ConfirmDialog } from "@/components/AdminShared"
import { api, type Node } from "@/lib/api"
import { displayProxyName } from "@/lib/proxy-name"
import { ProxyAddressTypeBadge, ProxyProtocolBadge, TooltipText } from "@/components/ProxyBadges"
import { subscriptionSearchMatches } from "@/lib/subscription"
import { listUserAuthorizations, type Proxy, type SyncReport, type User, type UserProxyAuthorization } from "@/lib/resources"
import { useNotifySync, useAllProxies } from "./shared"

function SubscriptionForm({ user, proxies, nodes, accesses, ready, loading, error, onRetry, onClose, onSaved }: {
  ready: boolean
  loading: boolean
  error: string
  onRetry: () => void
  user: User
  proxies: Proxy[]
  nodes: Node[]
  accesses: UserProxyAuthorization[]
  onClose: () => void
  onSaved: () => void
}) {
  const tabId = useId()
  const [tab, setTab] = useState<"proxy" | "external">("proxy")
  const [externalState, setExternalState] = useState({ dirty: false, saving: false, count: 0 })
  const [externalSaveButtonContainer, setExternalSaveButtonContainer] = useState<HTMLDivElement | null>(null)
  const [confirmClose, setConfirmClose] = useState(false)
  const [proxyBaseline, setProxyBaseline] = useState(JSON.stringify({ ids: accesses.filter(item => item.access.enabled).map(item => item.proxy.id).sort((a,b) => a-b), auto: user.auto_authorize_new_proxies }))
  const notifySync = useNotifySync()
  const [autoAuthorizeNewProxies, setAutoAuthorizeNewProxies] = useState(user.auto_authorize_new_proxies)
  const [selectedIds, setSelectedIds] = useState<Set<number>>(() => new Set(accesses.filter((item) => item.access.enabled).map((item) => item.proxy.id)))
  const [saving, setSaving] = useState(false)
  const savingRef = useRef(false)
  const [savedOrder, setSavedOrder] = useState<string[]>([])
  useEffect(() => { void api<{ ids: string[] }>("/proxy-list/order").then(r => setSavedOrder(r.ids)).catch(e => toast.error(e.message)) }, [])
  const ranks = new Map(savedOrder.map((id, index) => [id, index]))
  const entries = [
    ...proxies.map(p => ({ key: `proxy:${p.id}`, id: p.id, name: displayProxyName(p, nodes.find(n => n.id === p.node_id)), server: nodes.find(n => n.id === p.node_id)?.name, enabled: p.enabled, address: p.address, port: p.port, protocol: p.protocol })),
  ].sort((a,b) => (ranks.get(a.key) ?? Number.MAX_SAFE_INTEGER) - (ranks.get(b.key) ?? Number.MAX_SAFE_INTEGER))
  const selectedProxies = proxies.filter((proxy) => selectedIds.has(proxy.id))
  const proxySignature = JSON.stringify({ ids: [...selectedIds].sort((a,b) => a-b), auto: autoAuthorizeNewProxies })
  function close() {
    if (saving || externalState.saving) return
    if (proxySignature !== proxyBaseline || externalState.dirty) setConfirmClose(true)
    else onClose()
  }

  async function save(event: React.FormEvent) {
    event.preventDefault()
    if (!ready || savingRef.current || tab === "external") return
    savingRef.current = true
    setSaving(true)
    try {
      const result = await api<{ sync: SyncReport }>(`/users/${user.id}/proxies`, { method: "PUT", body: JSON.stringify({
        scope: tab, items: tab === "proxy" ? selectedProxies.map(proxy => ({ proxy_id: proxy.id, enabled: true })) : [],
        auto_authorize_new_proxies: autoAuthorizeNewProxies,
      }) })
      notifySync("订阅已更新", result.sync)
      if (tab === "proxy") setProxyBaseline(proxySignature)
      onSaved()
    } catch (error) {
      toast.error(`订阅授权未能保存：${(error as Error).message}`)
    } finally {
      savingRef.current = false
      setSaving(false)
    }
  }

  return (
    <>
    <Dialog open onOpenChange={(open) => !open && close()}>
      <DialogContent onOpenAutoFocus={(event) => event.preventDefault()} className="flex h-[min(42rem,85dvh)] w-full max-w-[calc(100%-2rem)] flex-col gap-0 overflow-hidden p-0 sm:max-w-3xl">
        <form className="flex min-h-0 flex-1 flex-col" onSubmit={save}>
          <DialogHeader className="shrink-0 px-4 pt-5 pb-3 sm:px-6">
            <DialogTitle className="pr-6 [overflow-wrap:anywhere]">{`订阅入口：${user.username}`}</DialogTitle>
            <DialogDescription>勾选需要授权的节点；取消全部勾选并保存可清空授权。</DialogDescription>
          </DialogHeader>
          <div role="tablist" aria-label="订阅入口类型" className="flex shrink-0 gap-2 px-4 pb-3 sm:px-6">
            {(["proxy", "external"] as const).map(value => (
              <Button key={value} type="button" role="tab" id={`${tabId}-${value}`} aria-controls={`${tabId}-panel-${value}`}
                tabIndex={tab === value ? 0 : -1} aria-selected={tab === value} disabled={saving || externalState.saving}
                variant={tab === value ? "default" : "outline"}
                onKeyDown={event => {
                  if (!["ArrowLeft", "ArrowRight", "Home", "End"].includes(event.key)) return
                  event.preventDefault()
                  const next = event.key === "Home" ? "proxy" : event.key === "End" ? "external" : value === "proxy" ? "external" : "proxy"
                  setTab(next)
                  document.getElementById(`${tabId}-${next}`)?.focus()
                }} onClick={() => setTab(value)}>
                {value === "proxy" ? `内部节点（${selectedIds.size}）` : `外部节点（${externalState.count}）`}
              </Button>
            ))}
          </div>
          <div role="tabpanel" id={`${tabId}-panel-proxy`} aria-labelledby={`${tabId}-proxy`} className={tab === "proxy" ? "flex min-h-0 flex-1 flex-col" : "hidden"}>
            <NodeSelectionList entries={entries} selected={selectedIds} onChange={setSelectedIds} disabled={!ready || saving}
              loading={loading} error={error} onRetry={onRetry} options={
                <label className="flex shrink-0 items-center justify-between gap-3 rounded-md border px-3 py-2">
                  <span className="min-w-0 text-sm font-medium">自动授权新增代理</span>
                  <Switch checked={autoAuthorizeNewProxies} disabled={!ready || saving} onCheckedChange={setAutoAuthorizeNewProxies} />
                </label>
              } />
          </div>
          <div role="tabpanel" id={`${tabId}-panel-external`} aria-labelledby={`${tabId}-external`} className={tab === "external" ? "flex min-h-0 flex-1 flex-col" : "hidden"}>
            <ExternalAuthorization userId={user.id} onState={setExternalState} saveButtonContainer={externalSaveButtonContainer} />
          </div>
          <DialogFooter className="shrink-0 flex-row flex-wrap items-center gap-2 border-t px-4 py-3 sm:px-6">
            <span className="mr-auto text-sm text-muted-foreground">已选 {tab === "proxy" ? selectedProxies.length : externalState.count} 个</span>
            <Button type="button" variant="ghost" disabled={saving || externalState.saving} onClick={close}>关闭</Button>
            {tab === "external"
              ? <div ref={setExternalSaveButtonContainer} className="contents" />
              : <Button type="submit" disabled={saving || !ready}>{saving ? "保存中..." : "保存内部授权"}</Button>}
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
    {confirmClose && <ConfirmDialog title="放弃未保存的授权修改？" description="已保存的授权不受影响。" confirmLabel="放弃修改" busy={false} onClose={() => setConfirmClose(false)} onConfirm={onClose} />}
    </>
  )
}

function SubscriptionProxyRows({ accesses, proxies, nodes }: { accesses: UserProxyAuthorization[]; proxies: Proxy[]; nodes: Node[] }) {
  const proxyById = new Map(proxies.map((proxy) => [proxy.id, proxy]))
  const nodeById = new Map(nodes.map((node) => [node.id, node]))
  const nodeOrder = new Map(nodes.map((node, index) => [node.id, index]))
  const ordered = accesses.slice().sort((a, b) => (nodeOrder.get(a.proxy.node_id) ?? Number.MAX_SAFE_INTEGER) - (nodeOrder.get(b.proxy.node_id) ?? Number.MAX_SAFE_INTEGER) || a.proxy.id - b.proxy.id)
  return (
    <Table className="table-auto min-w-max">
      <TableHeader className="bg-muted/30"><TableRow>
        <TableHead className="px-3">节点</TableHead>
        <TableHead className="px-3">名称</TableHead>
        <TableHead className="px-3">协议</TableHead>
        <TableHead className="px-3">地址</TableHead>
        <TableHead className="px-3">端口</TableHead>
        <TableHead className="w-28 max-w-28 px-3">SNI</TableHead>
      </TableRow></TableHeader>
      <TableBody>
        {ordered.map((access) => {
          const proxy = proxyById.get(access.proxy.id)
          const node = nodeById.get(access.proxy.node_id)
          const reality = proxy?.config.reality
          return <TableRow key={access.proxy.id} className="h-12">
            <TableCell className="px-3">
              <div>
                <div className="flex w-max flex-nowrap items-center gap-2 whitespace-nowrap font-medium">
                  <span>{node?.name ?? `节点 ${access.proxy.node_id}`}</span>
                  {node?.country && <Badge variant="outline" title={node.country_pin ? "手动指定" : undefined} className="font-normal text-muted-foreground">{node.country}</Badge>}
                </div>
                {node?.group && <div className="text-xs text-muted-foreground">{node.group}</div>}
              </div>
            </TableCell>
            <TableCell className="px-3 font-medium">{displayProxyName(access.proxy, node)}</TableCell>
            <TableCell className="px-3"><ProxyProtocolBadge protocol={access.proxy.protocol} /></TableCell>
            <TableCell className="max-w-64 px-3"><div className="flex min-w-0 items-center gap-2"><ProxyAddressTypeBadge addressType={access.proxy.address_type} /><span className="max-w-48 truncate text-sm" title={access.proxy.address}>{access.proxy.address}</span></div></TableCell>
            <TableCell className="tnum px-3 text-sm">{access.proxy.port}</TableCell>
            <TableCell className="w-28 max-w-28 px-3"><TooltipText text={reality?.server_name ?? "—"} className="w-24 max-w-24 text-sm" /></TableCell>
          </TableRow>
        })}
        {!ordered.length && <TableRow><TableCell colSpan={6} className="py-5 text-center text-sm text-muted-foreground">该用户还没有托管入口授权</TableCell></TableRow>}
      </TableBody>
    </Table>
  )
}

export function useUserSubscriptions(nodes: Node[], search: string, users: User[] | null, query: string) {
  const { items: proxies, error: proxyError, loading: proxiesLoading, reload: reloadProxies } = useAllProxies()
  const requestedId = new URLSearchParams(search).get("user_id")
  const requestedUserId = requestedId && /^\d+$/.test(requestedId) ? Number(requestedId) : null
  const resources = useAdminResources()
  const usersRevision = resources.authorizationRevision
  const [accessCache, setAccessCache] = useState<Map<number, UserProxyAuthorization[]>>(() => new Map())
  const accessCacheRef = useRef(accessCache)
  const accessGeneration = useRef(0)
  const editOpening = useRef(false)
  const accessRequests = useRef(new Map<number, Promise<UserProxyAuthorization[]>>())
  const [accessLoading, setAccessLoading] = useState<Set<number>>(() => new Set())
  const [accessErrors, setAccessErrors] = useState<Record<number, string>>({})
  const [expandedUsers, setExpandedUsers] = useState<Set<number>>(() => requestedUserId === null ? new Set() : new Set([requestedUserId]))
  const [editing, setEditing] = useState<{ user: User; accesses: UserProxyAuthorization[] } | null>(null)
  const needle = query.trim().toLocaleLowerCase()
  const proxyById = useMemo(() => new Map((proxies ?? []).map((proxy) => [proxy.id, proxy])), [proxies])
  const nodeById = useMemo(() => new Map(nodes.map((node) => [node.id, node])), [nodes])
  function matches(user: User) {
    if (!needle || user.username.toLocaleLowerCase().includes(needle)) return true
    const accesses = accessCache.get(user.id)
    return accesses ? subscriptionSearchMatches(user.username, accesses, proxyById, nodeById, needle) : false
  }
  const matchingAccessesPending = Boolean(needle && users?.some((user) => !accessCache.has(user.id) && !accessErrors[user.id]))

  const loadAccesses = useCallback((userId: number): Promise<UserProxyAuthorization[]> => {
    const cached = accessCacheRef.current.get(userId)
    if (cached) return Promise.resolve(cached)
    const pending = accessRequests.current.get(userId)
    if (pending) return pending
    setAccessLoading((current) => new Set(current).add(userId))
    setAccessErrors((current) => { const next = { ...current }; delete next[userId]; return next })
    const generation = accessGeneration.current
    const request = listUserAuthorizations(userId).then((items) => {
      if (generation !== accessGeneration.current) return items
      const next = new Map(accessCacheRef.current)
      next.set(userId, items)
      accessCacheRef.current = next
      setAccessCache(next)
      return items
    }).catch((error: Error) => {
      if (generation !== accessGeneration.current) throw error
      setAccessErrors((current) => ({ ...current, [userId]: error.message }))
      throw error
    }).finally(() => {
      if (generation !== accessGeneration.current) return
      accessRequests.current.delete(userId)
      setAccessLoading((current) => { const next = new Set(current); next.delete(userId); return next })
    })
    accessRequests.current.set(userId, request)
    return request
  }, [])

  useEffect(() => {
    const requests = accessRequests.current
    accessGeneration.current += 1
    requests.clear()
    // Synchronize the page-local authorization cache with shared invalidations.
    // eslint-disable-next-line react/set-state-in-effect
    setAccessLoading(new Set())
    accessCacheRef.current = new Map()
    setAccessCache(new Map())
    setAccessErrors({})
    return () => {
      accessGeneration.current += 1
      requests.clear()
    }
  }, [usersRevision])

  useEffect(() => {
    if (!users) return
    for (const id of expandedUsers) {
      if (users.some((user) => user.id === id)) void loadAccesses(id).catch(() => {})
    }
  }, [users, expandedUsers, usersRevision, loadAccesses])

  const userKey = (users ?? []).map((user) => user.id).join(",")
  useEffect(() => {
    if (!needle || !userKey) return
    let active = true
    const ids = userKey.split(",").map(Number)
    void (async () => {
      for (let index = 0; index < ids.length && active; index += 8) {
        await Promise.all(ids.slice(index, index + 8).map((id) => loadAccesses(id).catch(() => [])))
      }
    })()
    return () => { active = false }
  }, [needle, userKey, usersRevision, loadAccesses])

  async function toggleExpanded(user: User) {
    const isOpen = expandedUsers.has(user.id)
    setExpandedUsers((current) => { const next = new Set(current); if (isOpen) next.delete(user.id); else next.add(user.id); return next })
    if (!isOpen) void loadAccesses(user.id).catch(() => {})
  }

  async function openEdit(user: User) {
    if (editOpening.current || proxiesLoading || proxyError || proxies === null) return
    editOpening.current = true
    try {
      const generation = accessGeneration.current
      const accesses = await loadAccesses(user.id)
      if (generation === accessGeneration.current) setEditing({ user, accesses })
    } catch (error) {
      toast.error(`加载 ${user.username} 的授权失败：${(error as Error).message}`)
    } finally {
      editOpening.current = false
    }
  }

  function actions(user: User) {
    const expanded = expandedUsers.has(user.id)
    return <div className="flex items-center gap-1 whitespace-nowrap">
      <Button type="button" variant="ghost" size="icon" className="size-8" aria-expanded={expanded} aria-label={`${expanded ? "收起" : "展开"}${user.username}的订阅授权`} onClick={() => void toggleExpanded(user)}>
        {expanded ? <ChevronDown /> : <ChevronRight />}
      </Button>
      <Button type="button" variant="link" className="h-auto px-1" disabled={accessLoading.has(user.id) || proxiesLoading} aria-label={`编辑 ${user.username} 的订阅授权`} onClick={() => proxyError ? reloadProxies() : void openEdit(user)}>
        {proxyError ? "重试加载代理" : `${user.proxy_count} 个托管入口`}
      </Button>
    </div>
  }

  function details(user: User) {
    if (!expandedUsers.has(user.id)) return null
    const accesses = accessCache.get(user.id)
    const error = accessErrors[user.id]
    return <div className="space-y-2 p-3">
      {error ? <div role="alert" className="text-sm text-destructive">加载授权节点失败：{error}<Button variant="link" onClick={() => void loadAccesses(user.id).catch(() => {})}>重试</Button></div>
        : proxyError ? <div role="alert" className="text-sm text-destructive">加载代理失败：{proxyError}<Button variant="link" onClick={reloadProxies}>重试</Button></div>
        : accessLoading.has(user.id) || proxiesLoading || !accesses ? <Skeleton className="h-9 w-full" />
        : <TooltipProvider><SubscriptionProxyRows accesses={accesses} proxies={proxies ?? []} nodes={nodes} /></TooltipProvider>}
      <ExternalAuthorizedSummary userId={user.id} />
    </div>
  }

  const editor = editing && users?.some(user => user.id === editing.user.id) && <SubscriptionForm
    key={editing.user.id} user={editing.user} proxies={proxies ?? []} nodes={nodes} accesses={editing.accesses}
    ready={!proxiesLoading && !proxyError && proxies !== null} loading={proxiesLoading} error={proxyError || ""} onRetry={reloadProxies} onClose={() => setEditing(null)}
    onSaved={() => { resources.invalidateAuthorizations(); void resources.users.refresh(true) }}
  />

  return { actions, details, editor, matches, matchingAccessesPending, expandedUsers }
}
