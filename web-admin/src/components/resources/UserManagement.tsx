import { normalizeUserUuid } from "@/lib/user-uuid"
import { useAdminResources, useSharedUsers } from "@/components/AdminResources"
import { Fragment, useEffect, useRef, useState } from "react"
import { Copy, Pencil, Plus, RefreshCw, Trash2 } from "lucide-react"
import { toast } from "sonner"
import { TrafficUsage } from "@/components/TrafficUsage"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Card } from "@/components/ui/card"
import { Dialog, DialogContent, DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Input } from "@/components/ui/input"
import { Switch } from "@/components/ui/switch"
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table"
import { Skeleton } from "@/components/ui/skeleton"
import { Tooltip, TooltipContent, TooltipTrigger } from "@/components/ui/tooltip"
import { AdminConfirmDialog as ConfirmDialog, AdminSearchInput, StatusFilter } from "@/components/AdminShared"
import { bytes } from "@/lib/format"
import { parseResetDay, parseUserLimits } from "@/lib/user-limits"
import { createUser, deleteUser, getProxyUserTraffic, listProxyUserTraffic, resetUserUuid, resetProxyUserTraffic, updateUser, type User, type UserDraft, type ProxyTrafficSummary } from "@/lib/resources"
import { useNotifySync, copyText, Field } from "./shared"
import { useUserSubscriptions } from "./SubscriptionManagement"
import type { Node } from "@/lib/api"

function localDate(timestamp: number | null): string {
  if (timestamp === null) return ""
  // expires_at is an exclusive boundary; subtract one second to show the last
  // calendar date on which the account remains usable.
  const date = new Date(timestamp * 1000 - 1000)
  const year = date.getFullYear()
  const month = String(date.getMonth() + 1).padStart(2, "0")
  const day = String(date.getDate()).padStart(2, "0")
  return `${year}-${month}-${day}`
}

function localExpiryBoundary(date: string): number | null {
  if (!date) return null
  const [year, month, day] = date.split("-").map(Number)
  return Math.floor(new Date(year, month - 1, day + 1, 0, 0, 0).getTime() / 1000)
}

function displayDate(timestamp: number | null): string {
  if (timestamp === null) return "永久有效"
  const date = new Date(timestamp * 1000 - 1000)
  return `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2, "0")}-${String(date.getDate()).padStart(2, "0")}`
}

function expired(user: User): boolean {
  return user.expires_at !== null && user.expires_at * 1000 <= Date.now()
}

function UserForm({ user, onClose, onSaved }: {
  user: User | null
  onClose: () => void
  onSaved: () => void
}) {
  const notifySync = useNotifySync()
  const [username, setUsername] = useState(user?.username ?? "")
  const [password, setPassword] = useState("")
  const [trafficLimit, setTrafficLimit] = useState(user?.traffic_limit ? String(user.traffic_limit / 1024 ** 3) : "")
  const [deviceLimit, setDeviceLimit] = useState(user?.device_limit ? String(user.device_limit) : "")
  const [resetDay, setResetDay] = useState(user?.traffic_reset_day ? String(user.traffic_reset_day) : "")
  const [expires, setExpires] = useState(localDate(user?.expires_at ?? null))
  const [saving, setSaving] = useState(false)
  const [confirmUuid, setConfirmUuid] = useState(false)
  const uuidBusy = useRef(false)
  const [resettingUuid, setResettingUuid] = useState(false)
  const [uuid, setUuid] = useState(user?.uuid ?? "")
  const savedUuid = useRef(user?.uuid ?? "")

  async function save(event: React.FormEvent) {
    event.preventDefault()
    if (saving || uuidBusy.current) return
    if (!username.trim()) return toast.error("请填写用户名")
    if (!user && !password) return toast.error("请设置用户登录密码")
    let nextUuid: string | undefined
    let day: number
    let limits: ReturnType<typeof parseUserLimits>
    try {
      if (user) nextUuid = normalizeUserUuid(uuid)
      limits = parseUserLimits(trafficLimit, deviceLimit)
      day = parseResetDay(resetDay)
    } catch (error) {
      return toast.error((error as Error).message)
    }
    const uuidChanged = nextUuid !== undefined && nextUuid !== savedUuid.current.toLowerCase()
    if (uuidChanged && !window.confirm("修改 UUID 后，旧 UUID 在节点同步后失效，客户端需要更新订阅。确认保存？")) return
    const draft: UserDraft = {
      ...(uuidChanged ? { uuid: nextUuid } : {}),
      username: username.trim(),
      ...(password ? { password } : {}),
      enabled: user?.enabled ?? true,
      expires_at: localExpiryBoundary(expires),
      ...limits,
      traffic_reset_day: day,
    }
    setSaving(true)
    try {
      const saved = user ? await updateUser(user.id, draft) : await createUser(draft)
      notifySync(user ? "用户信息已更新" : "用户已创建", saved.sync)
      onClose()
      onSaved()
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setSaving(false)
    }
  }

  async function resetUuid() {
    if (!user || uuidBusy.current) return
    uuidBusy.current = true
    setResettingUuid(true)
    try {
      const result = await resetUserUuid(user.id)
      savedUuid.current = result.uuid
      setUuid(result.uuid)
      setConfirmUuid(false)
      onSaved()
      notifySync("UUID 已重置", result.sync)
    } catch (error) {
      toast.error(error instanceof Error ? error.message : "UUID 重置失败")
    } finally {
      uuidBusy.current = false
      setResettingUuid(false)
    }
  }

  return (
    <>
    <Dialog open onOpenChange={(open) => !open && !saving && !uuidBusy.current && onClose()}>
      <DialogContent onOpenAutoFocus={(e) => e.preventDefault()} className="flex max-h-[85vh] w-full max-w-[calc(100%-2rem)] flex-col gap-0 overflow-hidden p-0 sm:max-w-2xl">
        <form className="flex min-h-0 flex-1 flex-col" onSubmit={save}>
          <DialogHeader className="shrink-0 px-6 pt-6 pb-4">
            <DialogTitle className="pr-6 [overflow-wrap:anywhere]">{user ? `编辑用户：${user.username}` : "新建用户"}</DialogTitle>
            <DialogDescription>{user ? "修改用户信息、限额和有效期限。" : "创建代理用户，并设置限额和有效期限。"}</DialogDescription>
          </DialogHeader>
          <div className="grid min-h-0 flex-1 grid-cols-1 gap-5 overflow-y-auto px-6 pb-5 sm:grid-cols-2">
          <Field label="用户名 *">
            <Input autoFocus={!user} required maxLength={128} placeholder="如：client_01" value={username} readOnly={user?.username === "admin"} onChange={(e) => setUsername(e.target.value)} />
            {user?.username === "admin" && <p className="text-xs text-muted-foreground">默认用户名称固定为 admin。</p>}
          </Field>

          <Field label={user ? "重置登录密码（可选）" : "登录密码 *"} hint={user ? "留空则保持当前密码不变。" : "用户使用用户名和密码登录用户中心。"}>
            <Input
              type="password"
              autoComplete="new-password"
              required={!user}
              maxLength={1024}
              placeholder={user ? "留空保持不变" : "设置用户登录密码"}
              value={password}
              onChange={(event) => setPassword(event.target.value)}
            />
          </Field>

          <Field label="流量限额（GiB）" hint="留空或填写 0 表示不限。">
            <Input type="number" min="0" step="any" aria-label="流量限额（GiB）" placeholder="不限" value={trafficLimit} onChange={(e) => setTrafficLimit(e.target.value)} />
          </Field>

          <Field label="设备数" hint="留空或填写 0 表示不限。">
            <Input type="number" min="0" step="1" aria-label="设备数" placeholder="不限" value={deviceLimit} onChange={(e) => setDeviceLimit(e.target.value)} />
          </Field>

          <Field label="流量重置日" hint="输入 1–31，留空不自动重置；短月份取月末，下次重置日生效。">
            <Input type="number" min="1" max="31" step="1" aria-label="流量重置日" placeholder="不自动重置" value={resetDay} onChange={(e) => setResetDay(e.target.value)} />
          </Field>

          <Field label="有效期限" hint="留空则永久有效。">
            <Input type="date" aria-label="有效期限" value={expires} onChange={(e) => setExpires(e.target.value)} />
            {expires && <p className="text-xs text-muted-foreground">所选日期当天结束时到期，按当前浏览器时区计算。</p>}
          </Field>

          {user && (
            <Field className="sm:col-span-2" label="UUID" hint="UUID 用于 VLESS 认证；手动修改随保存生效，客户端需更新订阅。">
              <div className="flex flex-wrap items-center gap-3 rounded-md border bg-muted/30 px-3 py-2">
                <Input aria-label="UUID" required disabled={saving || resettingUuid} className="min-w-0 flex-1 font-mono text-sm" value={uuid} onChange={(event) => setUuid(event.target.value)} autoComplete="off" spellCheck={false} />
                <div className="flex flex-wrap items-center gap-2">
                  <Button type="button" variant="ghost" size="icon" className="size-7" title="复制 UUID" aria-label="复制 UUID" disabled={!uuid} onClick={() => copyText(uuid)}><Copy className="size-3.5" /></Button>
                  <Button type="button" variant="ghost" size="icon" className="size-7" title="重置 UUID" aria-label="重置 UUID" disabled={resettingUuid || saving} onClick={() => setConfirmUuid(true)}><RefreshCw className="size-3.5" /></Button>
                </div>
              </div>
            </Field>
          )}

          {!user && (
            <p className="rounded-lg border bg-muted/30 px-4 py-3 text-sm text-muted-foreground sm:col-span-2">创建用户后，可在「订阅」中为用户配置代理授权。</p>
          )}

          </div>
          <DialogFooter className="shrink-0 border-t px-6 py-4">
            <Button type="button" variant="ghost" disabled={saving || resettingUuid} onClick={onClose}>取消</Button>
            <Button type="submit" disabled={saving || resettingUuid}>{user ? "保存修改" : "确认创建"}</Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
    {confirmUuid && <ConfirmDialog title="确认重置 UUID？" description="原 UUID 将失效，使用该用户的客户端需要更新订阅后重新连接。" confirmLabel="重置 UUID" busy={resettingUuid} onClose={() => { if (!uuidBusy.current) setConfirmUuid(false) }} onConfirm={() => void resetUuid()} />}
    </>
  )
}

function UserTrafficDialog({ user, onClose, onChanged }: { user: User; onClose: () => void; onChanged: () => void }) {
  const [items, setItems] = useState<ProxyTrafficSummary[] | null>(null)
  const [error, setError] = useState("")
  const [revision, setRevision] = useState(0)
  const [confirmReset, setConfirmReset] = useState(false)
  const [resetting, setResetting] = useState(false)

  useEffect(() => {
    let active = true
    getProxyUserTraffic(user.id).then((next) => {
      if (active) { setItems(next); setError("") }
    }).catch((e: Error) => {
      if (active) { setItems(null); setError(e.message) }
    })
    return () => { active = false }
  }, [user.id, revision])

  async function reset() {
    setResetting(true)
    try {
      await resetProxyUserTraffic(user.id)
      toast.success(`已清空用户「${user.username}」在所有节点的业务流量。`)
      setConfirmReset(false)
      setRevision((value) => value + 1)
      onChanged()
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setResetting(false)
    }
  }

  return (
    <Dialog open onOpenChange={(open) => !open && onClose()}>
      <DialogContent className="max-h-[85vh] overflow-y-auto sm:max-w-2xl">
        <DialogHeader>
          <DialogTitle>业务流量：{user.username}</DialogTitle>
          <DialogDescription>按主机节点汇总。清零会保留 Core counter baseline。</DialogDescription>
        </DialogHeader>
        <div className="space-y-3">
          {error && <p role="alert" className="text-sm text-destructive">读取流量失败：{error}</p>}
          <Card className="overflow-x-auto p-0">
            <Table>
              <TableHeader className="bg-muted/50"><TableRow>
                <TableHead>节点</TableHead><TableHead>上行</TableHead><TableHead>下行</TableHead><TableHead>最近采集</TableHead>
              </TableRow></TableHeader>
              <TableBody>
                {items?.map((item) => <TableRow key={item.node_id}>
                  <TableCell>{item.node_name}</TableCell>
                  <TableCell className="tnum">{bytes(item.uplink_bytes)}</TableCell>
                  <TableCell className="tnum">{bytes(item.downlink_bytes)}</TableCell>
                  <TableCell className="text-sm text-muted-foreground">{item.last_seen_at ? new Date(item.last_seen_at * 1000).toLocaleString() : "—"}</TableCell>
                </TableRow>)}
                {items?.length === 0 && <TableRow><TableCell colSpan={4} className="py-6 text-center text-sm text-muted-foreground">尚无已采集的流量</TableCell></TableRow>}
                {items === null && !error && <TableRow><TableCell colSpan={4} className="p-4"><Skeleton className="h-9 w-full" /></TableCell></TableRow>}
              </TableBody>
            </Table>
          </Card>
        </div>
        <DialogFooter className="border-t pt-4">
          <Button variant="ghost" onClick={onClose}>关闭</Button>
          <Button variant="destructive" onClick={() => setConfirmReset(true)}>清空该用户流量</Button>
        </DialogFooter>
      </DialogContent>
      {confirmReset && <ConfirmDialog
        title={`清空用户「${user.username}」的业务流量？`}
        description="会清空该用户在所有节点的累计量，但保留 Core counter baseline，下一次新增流量会从零累计。"
        confirmLabel="清空流量"
        busy={resetting}
        onClose={() => setConfirmReset(false)}
        onConfirm={() => void reset()}
      />}
    </Dialog>
  )
}

function UsersPage({ nodes, search }: { nodes: Node[]; search: string }) {
  const notifySync = useNotifySync()
  const { items, error, loading, reload: refreshUsers } = useSharedUsers()
  const resources = useAdminResources()
  const [trafficResult, setTrafficResult] = useState<{ revision: number; items: Awaited<ReturnType<typeof listProxyUserTraffic>> | null; error: string } | null>(null)
  const [query, setQuery] = useState("")
  const [status, setStatus] = useState("all")
  const [creating, setCreating] = useState(false)
  const [editing, setEditing] = useState<User | null>(null)
  const [deleting, setDeleting] = useState<User | null>(null)
  const [removing, setRemoving] = useState(false)
  const [updatingUserId, setUpdatingUserId] = useState<number | null>(null)
  const [trafficRevision, setTrafficRevision] = useState(0)
  const [trafficUser, setTrafficUser] = useState<User | null>(null)

  useEffect(() => {
    let active = true
    const load = () => listProxyUserTraffic().then((items) => {
      if (active) setTrafficResult({ revision: trafficRevision, items, error: "" })
    }).catch((e: Error) => {
      if (active) setTrafficResult({ revision: trafficRevision, items: null, error: e.message })
    })
    void load()
    const timer = window.setInterval(() => void load(), 5_000)
    return () => { active = false; window.clearInterval(timer) }
  }, [trafficRevision])

  const trafficItems = trafficResult?.revision === trafficRevision ? trafficResult.items : null
  const trafficError = trafficResult?.revision === trafficRevision ? trafficResult.error : ""
  const trafficByUser = new Map((trafficItems ?? []).map((item) => [item.user_id, item]))
  const subscriptions = useUserSubscriptions(nodes, search, items, query)
  const visible = (items ?? []).filter((user) => {
    const matchesText = subscriptions.matches(user)
    const matchesStatus = status === "all"
      || (status === "enabled" && user.enabled)
      || (status === "disabled" && !user.enabled)
      || (status === "expired" && expired(user))
    return matchesText && matchesStatus
  })

  async function remove() {
    if (!deleting) return
    setRemoving(true)
    try {
      const result = await deleteUser(deleting.id)
      notifySync("用户及其授权已删除", result.sync)
      setDeleting(null)
      reload()
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setRemoving(false)
    }
  }

  async function setUserEnabled(user: User, enabled: boolean) {
    setUpdatingUserId(user.id)
    try {
      const result = await updateUser(user.id, { username: user.username, enabled, expires_at: user.expires_at })
      notifySync("用户状态已更新", result.sync)
      reload()
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setUpdatingUserId(null)
    }
  }

  function reload() {
    resources.invalidateAuthorizations()
    void resources.users.refresh(true)
    setTrafficRevision((value) => value + 1)
  }

  return (
    <div className="space-y-4">
      <div className="flex flex-wrap items-center justify-end gap-2">
        <div className="mr-auto flex w-full flex-wrap items-center gap-2 sm:w-auto">
          <AdminSearchInput value={query} onChange={setQuery} placeholder="搜索用户、节点或代理" />
          <StatusFilter value={status} onChange={setStatus} labels={[["all", "全部状态"], ["enabled", "已启用"], ["disabled", "已停用"], ["expired", "已过期"]]} />
        </div>
        <Button onClick={() => setCreating(true)}><Plus /> 新增用户</Button>
      </div>
      {trafficError && <p role="alert" className="text-sm text-destructive">业务流量读取失败：{trafficError}</p>}
      <Card className="overflow-x-auto p-0">
        <Table>
          <TableHeader className="bg-muted/50"><TableRow>
            <TableHead className="w-[7%] px-4">ID</TableHead>
            <TableHead className="w-[19%] px-4">用户名</TableHead>
            <TableHead className="w-[26%] min-w-68 px-4">流量使用情况</TableHead>
            <TableHead className="w-[12%] px-4">设备</TableHead>
            <TableHead className="w-[14%] px-4">到期时间</TableHead>
            <TableHead className="w-[14%] px-4">账户状态</TableHead>
            <TableHead className="px-4">订阅授权</TableHead>
            <TableHead className="text-right">操作</TableHead>
          </TableRow></TableHeader>
          <TableBody>
            {visible.map((user) => (
              <Fragment key={user.id}>
                <TableRow className="h-14">
                  <TableCell className="tnum px-4 text-sm text-muted-foreground">{user.id}</TableCell>
                  <TableCell className="px-4">
                    <div className="flex flex-wrap items-center gap-2">
                      <span className="font-semibold">{user.username}</span>
                      <Badge variant={user.username === "admin" ? "default" : "secondary"} className="font-normal">
                        {user.username === "admin" ? "管理员" : "普通用户"}
                      </Badge>
                    </div>
                  </TableCell>
                  <TableCell className="min-w-68 px-4 py-2">
                    <TrafficUsage used={(trafficByUser.get(user.id)?.uplink_bytes ?? 0) + (trafficByUser.get(user.id)?.downlink_bytes ?? 0)} limit={user.traffic_limit} />
                  </TableCell>
                  <TableCell className="tnum px-4 text-sm" title="暂未统计在线设备数">— / {user.device_limit || "不限"}</TableCell>
                  <TableCell className="tnum px-4 text-sm">{displayDate(user.expires_at)}</TableCell>
                  <TableCell className="px-4">
                    <div className="flex flex-wrap items-center gap-2">
                      <Switch
                        checked={user.enabled}
                        disabled={updatingUserId !== null}
                        onCheckedChange={(enabled) => setUserEnabled(user, enabled)}
                        aria-label={`${user.enabled ? "停用" : "启用"}用户 ${user.username}`}
                      />
                      <span className={`text-sm font-medium ${user.enabled ? "text-green-600 dark:text-green-400" : "text-muted-foreground"}`}>{user.enabled ? "启用" : "停用"}</span>
                      {expired(user) && <Badge variant="destructive" className="font-normal">已过期</Badge>}
                    </div>
                  </TableCell>
                  <TableCell className="px-4">{subscriptions.actions(user)}</TableCell>
                  <TableCell className="whitespace-nowrap text-right">
                    <div className="flex items-center justify-end gap-1">
                      <Tooltip><TooltipTrigger asChild><Button type="button" variant="ghost" size="icon" className="size-8" aria-label={`重置用户 ${user.username} 的流量`} onClick={() => setTrafficUser(user)}><RefreshCw /></Button></TooltipTrigger><TooltipContent>重置流量</TooltipContent></Tooltip>
                      <Button type="button" variant="ghost" size="icon" className="size-8" title="编辑用户" aria-label={`编辑用户 ${user.username}`} onClick={() => setEditing(user)}><Pencil /></Button>
                      <Button type="button" variant="ghost" size="icon" disabled={user.username === "admin"} title={user.username === "admin" ? "管理员不可删除" : "删除用户"} aria-label={user.username === "admin" ? "管理员不可删除" : `删除用户 ${user.username}`} className="size-8 text-destructive hover:text-destructive" onClick={() => setDeleting(user)}><Trash2 /></Button>
                    </div>
                  </TableCell>
                </TableRow>
                {subscriptions.expandedUsers.has(user.id) && <TableRow className="bg-muted/20"><TableCell colSpan={8} className="p-0">{subscriptions.details(user)}</TableCell></TableRow>}
              </Fragment>
            ))}
            {!loading && !error && !visible.length && <TableRow><TableCell colSpan={8} className="py-10 text-center text-sm text-muted-foreground">{subscriptions.matchingAccessesPending ? "正在搜索授权节点…" : items?.length ? "没有匹配的用户或节点" : "还没有用户，右上角新增"}</TableCell></TableRow>}
            {loading && <TableRow><TableCell colSpan={8} className="p-4"><Skeleton className="h-10 w-full" /></TableCell></TableRow>}
            {error && <TableRow><TableCell colSpan={8} className="py-8 text-center text-sm text-destructive">
              <div role="alert">加载用户失败：{error}</div>
              <Button variant="outline" size="sm" className="mt-3" onClick={refreshUsers}>重试</Button>
            </TableCell></TableRow>}
          </TableBody>
        </Table>
      </Card>
      {subscriptions.editor}
      {creating && <UserForm user={null} onClose={() => setCreating(false)} onSaved={reload} />}
      {editing && <UserForm user={editing} onClose={() => setEditing(null)} onSaved={reload} />}
      {trafficUser && <UserTrafficDialog user={trafficUser} onClose={() => setTrafficUser(null)} onChanged={() => setTrafficRevision((value) => value + 1)} />}
      {deleting && <ConfirmDialog
        title={`删除用户「${deleting.username}」？`}
        description={`此用户的 ${deleting.proxy_count} 条代理授权也会删除，并自动同步相关节点。`}
        confirmLabel="删除用户"
        busy={removing}
        onClose={() => setDeleting(null)}
        onConfirm={remove}
      />}
    </div>
  )
}

export function UsersResourcePage({ nodes, search }: { nodes: Node[]; search: string }) {
  return <UsersPage key={search} nodes={nodes} search={search} />
}
