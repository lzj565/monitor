import { ExternalImportDialog, ExternalProxyRow, useExternalProxies } from "@/components/admin/ExternalProxies"
import { SnellForm } from "@/components/admin/Snell"
import { ProxyAddressField, defaultAddressType, nodeAddress } from "@/components/ProxyAddressField"
import { Hysteria2Form } from "@/components/admin/Hysteria2"
import { useEffect, useState } from "react"
import { AlertTriangle, ArrowRight, ChevronDown, ChevronUp, Copy, Eye, EyeOff, Pencil, Plus, RefreshCw, Settings2, Trash2, Upload } from "lucide-react"
import { toast } from "sonner"
import { ProxyDialog } from "@/components/ProxyDialog"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Card } from "@/components/ui/card"
import { DialogDescription, DialogFooter, DialogHeader, DialogTitle } from "@/components/ui/dialog"
import { Input } from "@/components/ui/input"
import { Select, SelectContent, SelectItem, SelectTrigger, SelectValue } from "@/components/ui/select"
import { Switch } from "@/components/ui/switch"
import { Table, TableBody, TableCell, TableHead, TableHeader, TableRow } from "@/components/ui/table"
import { Skeleton } from "@/components/ui/skeleton"
import { AdminConfirmDialog as ConfirmDialog, AdminSearchInput, StatusFilter } from "@/components/AdminShared"
import { DragHandle, useDragOrder } from "@/components/DragOrder"
import { api, type Node } from "@/lib/api"
import { matchesExternalProxy, proxyListItems, proxyTypeFilter } from "@/lib/proxy-list"
import { proxyDraft } from "@/lib/proxy-draft"
import { countryFlag, displayProxyName } from "@/lib/proxy-name"
import { ProxyNamePrefix } from "@/components/ProxyNamePrefix"
import { ProxyAddressTypeBadge, ProxyProtocolBadge, TooltipText } from "@/components/ProxyBadges"
import { generateRealityKeyPair, generateShortId, realityKeyPairMatches } from "@/lib/reality"
import { formatSni, parseDestination, parseSni } from "@/lib/sni"
import { createProxy, deleteProxy, updateProxy, type Flow, type Proxy, type ProxyDraft } from "@/lib/resources"
import { useNotifySync, copyText, Field, useAllProxies, type Go } from "./shared"

function realityReady(reality: Proxy["config"]["reality"]): boolean {
  return Boolean(
    reality?.server_name.trim()
    && Number.isInteger(reality.server_port) && reality.server_port > 0 && reality.server_port <= 65535
    && /^[0-9a-fA-F]{1,8}$/.test(reality.short_id)
    && /^[A-Za-z0-9_-]{43}$/.test(reality.private_key)
    && /^[A-Za-z0-9_-]{43}$/.test(reality.public_key)
    && realityKeyPairMatches(reality.private_key, reality.public_key),
  )
}

function ProxyForm({ proxy, nodes, onClose, onSaved, onBack, embedded, onBusyChange }: {
  proxy: Proxy | null
  nodes: Node[]
  onClose: () => void
  onSaved: () => void
  onBack?: () => void
  embedded?: boolean
  onBusyChange?: (busy: boolean) => void
}) {
  const notifySync = useNotifySync()
  const initialReality = proxy?.config.reality
  const [creationPair] = useState(() => proxy ? null : generateRealityKeyPair())
  const initialNodeId = proxy?.node_id ?? nodes[0]?.id ?? 0
  const initialNode = nodes.find((node) => node.id === initialNodeId)
  const [nodeId, setNodeId] = useState(initialNodeId)
  const [name, setName] = useState(proxy?.name ?? "")
  const [includeNodeName, setIncludeNodeName] = useState(proxy?.include_node_name ?? true)
  const [addressType, setAddressType] = useState<ProxyDraft["address_type"]>(proxy?.address_type ?? defaultAddressType(initialNode))
  const [customAddress, setCustomAddress] = useState(proxy?.address_type === "domain" ? proxy.address : "")
  const [port, setPort] = useState(String(proxy?.port ?? "24060"))
  const [flow, setFlow] = useState<Flow>(proxy?.flow || "xtls-rprx-vision")
  const [sni, setSni] = useState(initialReality?.server_name ?? "www.amd.com")
  const [destination, setDestination] = useState(initialReality ? formatSni(initialReality.server || initialReality.server_name, initialReality.server_port) : "www.amd.com:443")
  const [privateKey, setPrivateKey] = useState(initialReality?.private_key ?? creationPair?.privateKey ?? "")
  const [publicKey, setPublicKey] = useState(initialReality?.public_key ?? creationPair?.publicKey ?? "")
  const [shortId, setShortId] = useState(() => initialReality?.short_id ?? (proxy ? "" : generateShortId()))
  const [showPrivateKey, setShowPrivateKey] = useState(false)
  const [advanced, setAdvanced] = useState(() => Boolean(proxy && !realityReady(proxy.config.reality)))
  const [confirmKeyPair, setConfirmKeyPair] = useState(false)
  const [saving, setSaving] = useState(false)
  const selectedNode = nodes.find((node) => node.id === nodeId)
  const address = addressType === "domain"
    ? customAddress
    : nodeAddress(selectedNode, addressType) || (proxy?.address_type === addressType ? proxy.address : "")
  const currentReality = {
    enabled: true,
    server_name: initialReality?.server_name ?? "",
    server: initialReality?.server ?? initialReality?.server_name ?? "",
    server_port: initialReality?.server_port ?? 443,
    private_key: privateKey.trim(),
    public_key: publicKey.trim(),
    short_id: shortId.trim(),
  }
  let parsedSni: ReturnType<typeof parseSni> | null = null
  try {
    parsedSni = parseSni(sni)
  } catch {
    // Validation is reported on submit so the user can finish editing the field.
  }
  let parsedDestination: ReturnType<typeof parseDestination> | null = null
  try { parsedDestination = parseDestination(destination) } catch { /* Report on submit. */ }
  const completeReality = Boolean(parsedSni && parsedDestination && realityKeyPairMatches(privateKey.trim(), publicKey.trim())
    && /^[0-9a-fA-F]{1,8}$/.test(shortId.trim()))

  function changeNode(value: string) {
    const nextNodeId = Number(value)
    const nextNode = nodes.find((node) => node.id === nextNodeId)
    setNodeId(nextNodeId)
    if (addressType !== "domain" && !nodeAddress(nextNode, addressType)) {
      setAddressType(defaultAddressType(nextNode))
    }
  }

  function regeneratePair() {
    const pair = generateRealityKeyPair()
    setPrivateKey(pair.privateKey)
    setPublicKey(pair.publicKey)
    setConfirmKeyPair(false)
  }

  function requestPairRegeneration() {
    if (proxy) setConfirmKeyPair(true)
    else regeneratePair()
  }

  async function save(event: React.FormEvent) {
    event.preventDefault()
    if (!name.trim()) return toast.error("请填写代理名称")
    if (!nodeId) return toast.error("请先添加节点")
    const numericPort = Number(port)
    if (!Number.isInteger(numericPort) || numericPort < 1 || numericPort > 65535) return toast.error("监听端口必须在 1 到 65535 之间")
    let parsedSniValue: ReturnType<typeof parseSni>
    let parsedDestinationValue: ReturnType<typeof parseDestination>
    try {
      parsedSniValue = parseSni(sni)
    } catch (error) {
      setAdvanced(true)
      return toast.error((error as Error).message)
    }
    try { parsedDestinationValue = parseDestination(destination) } catch (error) {
      setAdvanced(true)
      return toast.error((error as Error).message.replace("SNI", "DEST"))
    }
    if (!/^[0-9a-fA-F]{1,8}$/.test(shortId.trim())) return toast.error("Short ID 必须为 1 到 8 位十六进制字符")
    if (!realityKeyPairMatches(privateKey.trim(), publicKey.trim())) {
      setAdvanced(true)
      return toast.error("Private Key 与 Public Key 不匹配，请修正或重新生成密钥对")
    }
    if (!address.trim()) return toast.error("请填写连接地址")

    const draft: ProxyDraft = {
      name: name.trim(),
      include_node_name: includeNodeName,
      protocol: "vless",
      address_type: addressType,
      address: address.trim(),
      port: numericPort,
      enabled: proxy?.enabled ?? true,
      flow,
      config: {
        reality: { ...currentReality, ...parsedSniValue, ...parsedDestinationValue },
      },
    }

    setSaving(true); onBusyChange?.(true)
    try {
      const saved = proxy
        ? await updateProxy(proxy.id, draft, nodeId)
        : await createProxy(nodeId, draft)
      notifySync(proxy ? "代理配置已更新" : "代理已创建", saved.sync)
      onClose()
      onSaved()
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setSaving(false); onBusyChange?.(false)
    }
  }

  const form = (
        <form className="flex min-h-0 flex-1 flex-col" onSubmit={save}>
          <DialogHeader className="shrink-0 px-6 pt-5 pb-3">
            <DialogTitle className="pr-6 [overflow-wrap:anywhere]">{proxy ? `编辑代理：${displayProxyName(proxy, initialNode)}` : "新增 VLESS Reality 代理"}</DialogTitle>
            <DialogDescription>配置服务器上的 VLESS Reality 代理。</DialogDescription>
          </DialogHeader>
          <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-6 pb-4">
            <div className="grid grid-cols-1 gap-3">
              <Field label="代理名称 *">
                <Input autoFocus={!proxy} required maxLength={128} value={name} onChange={(event) => setName(event.target.value)} placeholder="Reality" />
              </Field>

            </div>

            <ProxyNamePrefix name={name} node={selectedNode} includeNodeName={includeNodeName} setIncludeNodeName={setIncludeNodeName} />

            <div className="grid grid-cols-1 gap-3">
              <Field label="所属节点 *">
                <Select value={String(nodeId || "")} onValueChange={changeNode} disabled={!nodes.length}>
                  <SelectTrigger className="w-full"><SelectValue placeholder="选择节点" /></SelectTrigger>
                  <SelectContent position="popper">
                    {nodes.map((node) => <SelectItem key={node.id} value={String(node.id)}>
                      {countryFlag(node.country) && <span aria-hidden="true">{countryFlag(node.country)}</span>}{node.name}
                    </SelectItem>)}
                  </SelectContent>
                </Select>
              </Field>
              <Field label="端口 *">
                <div className="flex gap-2"><Input required type="number" min="1" max="65535" step="1" value={port} onChange={(event) => setPort(event.target.value)} /><Button type="button" variant="outline" onClick={() => setPort(String(20000 + Math.floor(Math.random() * 45536)))}>随机</Button></div>
              </Field>
            </div>

            <ProxyAddressField selectedNode={selectedNode} addressType={addressType} address={address} changeAddressType={setAddressType} setCustomAddress={setCustomAddress} />

            <Card className="gap-0 overflow-hidden p-0">
              <button type="button" aria-expanded={advanced} className="flex w-full items-center gap-3 px-4 py-2.5 text-left hover:bg-muted/40" onClick={() => setAdvanced((open) => !open)}>
                <Settings2 className="size-4 shrink-0 text-muted-foreground" />
                <span className="min-w-0 flex-1">
                  <span className="block text-sm font-medium">高级配置</span>
                  <span className={`block text-xs ${completeReality ? "text-muted-foreground" : "text-amber-700 dark:text-amber-400"}`}>
                    {completeReality ? (proxy ? "SNI / DEST / Reality 密钥 · 配置完整" : "SNI / DEST / Reality 密钥 · 已自动生成") : "Reality 配置未完成"}
                  </span>
                </span>
                {!completeReality && <Badge variant="outline" className="border-amber-500/40 text-amber-700 dark:text-amber-400"><AlertTriangle /> 检查配置</Badge>}
                {advanced ? <ChevronUp className="size-4 shrink-0" /> : <ChevronDown className="size-4 shrink-0" />}
              </button>
              {advanced && (
                <div className="space-y-3 border-t p-4">
                  <h3 className="text-sm font-medium">Reality 伪装与 x25519 密钥</h3>
                  <div className="grid grid-cols-1 gap-3">
                  <Field label="SNI *"><Input required value={sni} onChange={(event) => setSni(event.target.value)} placeholder="www.amd.com" /></Field>
                  <Field label="DEST *"><Input required value={destination} onChange={(event) => setDestination(event.target.value)} placeholder="www.amd.com:443" /></Field>
                  </div>
                  <Field label="Public Key *">
                    <div className="flex gap-2"><Input className="min-w-0 flex-1 font-mono" required autoComplete="off" pattern="[A-Za-z0-9_-]{43}" value={publicKey} onChange={(event) => setPublicKey(event.target.value)} /><Button className="shrink-0" type="button" variant="outline" onClick={requestPairRegeneration}><RefreshCw /> 重新生成</Button><Button className="shrink-0" type="button" variant="outline" size="icon" title="复制公钥" aria-label="复制公钥" onClick={() => copyText(publicKey)}><Copy /></Button></div>
                  </Field>
                  <Field label="Private Key *">
                    <div className="flex gap-2"><Input className="min-w-0 flex-1 font-mono" required autoComplete="off" pattern="[A-Za-z0-9_-]{43}" type={showPrivateKey ? "text" : "password"} value={privateKey} onChange={(event) => setPrivateKey(event.target.value)} /><Button className="shrink-0" type="button" variant="outline" size="icon" title={showPrivateKey ? "隐藏私钥" : "显示私钥"} aria-label={showPrivateKey ? "隐藏私钥" : "显示私钥"} onClick={() => setShowPrivateKey((shown) => !shown)}>{showPrivateKey ? <EyeOff /> : <Eye />}</Button><Button className="shrink-0" type="button" variant="outline" size="icon" title="复制私钥" aria-label="复制私钥" onClick={() => copyText(privateKey)}><Copy /></Button></div>
                  </Field>
                  <Field label="Flow" hint="此代理下的用户共用该 Flow；客户端订阅和节点配置会同步使用。">
                    <Select value={flow} onValueChange={(value) => setFlow(value as Flow)}>
                      <SelectTrigger className="w-full"><SelectValue /></SelectTrigger>
                      <SelectContent position="popper"><SelectItem value="xtls-rprx-vision">xtls-rprx-vision</SelectItem></SelectContent>
                    </Select>
                  </Field>
                  <Field label="Short ID *">
                    <div className="flex gap-2">
                      <Input className="min-w-0 flex-1" required maxLength={8} pattern="[0-9a-fA-F]{1,8}" value={shortId} onChange={(event) => setShortId(event.target.value)} placeholder="abcdef12" />
                      <Button className="shrink-0" type="button" variant="outline" onClick={() => setShortId(generateShortId())}><RefreshCw /> 重新生成</Button>
                    </div>
                  </Field>
                </div>
              )}
            </Card>
          </div>
          <DialogFooter className="shrink-0 border-t px-6 py-3">
            {onBack && <Button type="button" variant="outline" disabled={saving} onClick={onBack}>返回选择类型</Button>}
            <Button type="button" variant="ghost" disabled={saving} onClick={onClose}>取消</Button>
            <Button type="submit" disabled={saving || (!proxy && !nodes.length)}>{proxy ? "保存修改" : "创建代理"}</Button>
          </DialogFooter>
        </form>
  )
  const content = <>{form}      {confirmKeyPair && <ConfirmDialog
        title="重新生成 Reality 密钥？"
        description="重新生成后，原有客户端使用的 Public Key 将失效，需要重新获取订阅或更新客户端配置。"
        confirmLabel="确认重新生成"
        onClose={() => setConfirmKeyPair(false)}
        onConfirm={regeneratePair}
      />}</>
  return embedded ? content : <ProxyDialog busy={saving} onClose={onClose}>{content}</ProxyDialog>
}

function ProxyPage({ nodes, search, go }: { nodes: Node[]; site: string; refusal: string; search: string; go: Go }) {
  const notifySync = useNotifySync()
  const { items, error, loading, reload } = useAllProxies()
  const external = useExternalProxies()
  const [importing, setImporting] = useState(false)
  const typeFilter = proxyTypeFilter(search)
  const [creationType, setCreationType] = useState<"vless" | "hysteria2" | "snell" | null>(null)
  const [query, setQuery] = useState("")
  const [nodeFilter, setNodeFilter] = useState("all")
  const [statusFilter, setStatusFilter] = useState("all")
  const [creating, setCreating] = useState(false)
  const [creationBusy, setCreationBusy] = useState(false)
  const [editing, setEditing] = useState<Proxy | null>(null)
  const [deleting, setDeleting] = useState<Proxy | null>(null)
  const [removing, setRemoving] = useState(false)
  const [updatingProxyId, setUpdatingProxyId] = useState<number | null>(null)
  const [savedOrder, setSavedOrder] = useState<string[] | null>(null)
  const [orderError, setOrderError] = useState("")
  const [orderRevision, setOrderRevision] = useState(0)
  const mixedItems = proxyListItems(items ?? [], nodes, { query: "", node: "all", status: "all", type: "all" }).map((item) => ({ ...item, id: item.key }))
  const liveKeys = mixedItems.map((item) => item.id).sort().join(",")
  useEffect(() => {
    const controller = new AbortController()
    const load = () => api<{ ids: string[] }>("/proxy-list/order", { signal: controller.signal }).then((result) => { setSavedOrder(result.ids); setOrderError("") }).catch((e: Error) => { if (!controller.signal.aborted) setOrderError(e.message) })
    void load()
    const timer = setInterval(() => { if (!document.hidden) void load() }, 5000)
    return () => { controller.abort(); clearInterval(timer) }
  }, [liveKeys, orderRevision])
  const ranks = new Map(savedOrder?.map((id, rank) => [id, rank]))
  mixedItems.sort((a, b) => (ranks.get(a.id) ?? Number.MAX_SAFE_INTEGER) - (ranks.get(b.id) ?? Number.MAX_SAFE_INTEGER))
  const reloadOrder = () => { setOrderRevision((revision) => revision + 1); reload() }
  const drag = useDragOrder(mixedItems, "proxy-list", reloadOrder)
  const nodeById = new Map(nodes.map((node) => [node.id, node]))
  const visibleKeys = new Set(proxyListItems(items ?? [], nodes, { query, node: nodeFilter, status: statusFilter, type: typeFilter }).map((item) => item.key))
  const visible = drag.order.filter((item) => visibleKeys.has(item.key))
  const searching = query.trim() !== "" || nodeFilter !== "all" || statusFilter !== "all" || typeFilter !== "all"
  const orderReady = savedOrder !== null && !orderError && !loading && !error && [...savedOrder].sort().join(",") === liveKeys
  const dragDisabled = searching || !orderReady
  const showInternal = typeFilter !== "external"
  const showExternal = typeFilter === "external" || (nodeFilter === "all" && typeFilter === "all")
  const visibleExternal = external.items.filter(proxy => matchesExternalProxy(proxy, { query, node: typeFilter === "external" ? "all" : nodeFilter, status: statusFilter, type: typeFilter }))
  const changeTypeFilter = (type: string) => {
    const params = new URLSearchParams(search)
    if (type === "all") params.delete("type"); else params.set("type", type)
    if (type === "external") setNodeFilter("all")
    go(`/admin/proxies${params.size ? `?${params}` : ""}`)
  }
  async function remove() {
    if (!deleting) return
    setRemoving(true)
    try {
      const result = await deleteProxy(deleting.id)
      notifySync("代理及其授权已删除", result.sync)
      setDeleting(null)
      reload()
    } catch (e) {
      toast.error((e as Error).message)
    } finally {
      setRemoving(false)
    }
  }

  async function setProxyEnabled(proxy: Proxy, enabled: boolean) {
    setUpdatingProxyId(proxy.id)
    try {
      const result = await updateProxy(proxy.id, proxyDraft(proxy, enabled))
      notifySync(enabled ? "代理已启用" : "代理已停用", result.sync)
      reload()
    } catch (error) {
      toast.error((error as Error).message)
    } finally {
      setUpdatingProxyId(null)
    }
  }

  return (
    <div className="space-y-4">
      <div className="flex min-w-0 flex-wrap items-center gap-2 xl:flex-nowrap" aria-label="代理筛选与操作">
        <Select value={typeFilter} onValueChange={changeTypeFilter}><SelectTrigger className="w-28 shrink-0" aria-label="按代理类型筛选"><SelectValue /></SelectTrigger><SelectContent position="popper"><SelectItem value="all">全部类型</SelectItem><SelectItem value="snell">Snell</SelectItem><SelectItem value="hysteria2">HY2</SelectItem><SelectItem value="vless">VLESS Reality</SelectItem><SelectItem value="external">外部代理</SelectItem></SelectContent></Select>
        <AdminSearchInput className="min-w-40 flex-1 basis-40" value={query} onChange={setQuery} placeholder="搜索代理名称、地址或节点" />
        <Select value={typeFilter === "external" ? "all" : nodeFilter} onValueChange={setNodeFilter} disabled={typeFilter === "external"}>
          <SelectTrigger className="w-28 shrink-0" aria-label="按节点筛选"><SelectValue /></SelectTrigger>
          <SelectContent position="popper">
            <SelectItem value="all">全部节点</SelectItem>
            {nodes.map((node) => <SelectItem key={node.id} value={String(node.id)}>{node.name}</SelectItem>)}
          </SelectContent>
        </Select>
        <StatusFilter value={statusFilter} onChange={setStatusFilter} labels={[["all", "全部状态"], ["enabled", "已启用"], ["disabled", "已停用"]]} />
        <div className="ml-auto flex flex-wrap items-center gap-2">
          <Button variant="outline" onClick={() => setImporting(true)}><Upload /> 导入外部代理</Button>
          <Button disabled={!nodes.length} onClick={() => { setCreationType(null); setCreating(true) }}><Plus /> 新增代理</Button>
        </div>
      </div>

      {showInternal && orderError && <p role="alert" className="text-sm text-destructive">读取排序失败：{orderError}<Button variant="link" onClick={() => setOrderRevision((v) => v + 1)}>重试</Button></p>}
      <Card className="overflow-x-auto p-0">
        <Table className="table-auto min-w-max">
          <TableHeader className="bg-muted/50">
            <TableRow>
              <TableHead className="w-10 px-2" aria-label="排序" />
              <TableHead className="px-3">节点</TableHead>
              <TableHead className="px-3">名称</TableHead>
              <TableHead className="px-3">类型</TableHead>
              <TableHead className="px-3">地址</TableHead>
              <TableHead className="px-3">端口</TableHead>
              <TableHead className="w-28 max-w-28 px-3">目标 / SNI</TableHead>
              <TableHead className="px-3 text-center">状态</TableHead>
              <TableHead className="px-3 text-right">操作</TableHead>
            </TableRow>
          </TableHeader>
          <TableBody>
            {visible.map((item) => {
              const proxy = item.proxy
              const node = nodeById.get(proxy.node_id)
              const proxyName = displayProxyName(proxy, node)
              const target = proxy.protocol === "hysteria2"
                ? proxy.config.hysteria2?.server_name?.trim() || "—"
                : proxy.config.reality?.server_name ?? "TCP"
              return (
                <TableRow key={item.key} {...drag.row(item.id)} className="h-14">
                  <TableCell className="px-2">
                    <DragHandle {...drag.handle(item.id)} name={proxyName} disabled={dragDisabled} title={searching ? "清空搜索和筛选后可拖动排序" : undefined} />
                  </TableCell>
                  <TableCell className="px-3">
                    <div className="flex items-center gap-2">
                      <span aria-hidden="true" title={node?.online ? "在线" : "离线"} className={`size-2 shrink-0 rounded-full ${node?.online ? "bg-emerald-500" : "bg-muted-foreground/40"}`} />
                      <div>
                        <div className="font-medium">{node?.name ?? `节点 ${proxy.node_id}`}</div>
                        {node?.group && <div className="text-xs text-muted-foreground">{node.group}</div>}
                      </div>
                      {node?.country && <Badge variant="outline" title={node.country_pin ? "手动指定" : undefined} className="shrink-0 font-normal text-muted-foreground">{node.country}</Badge>}
                    </div>
                  </TableCell>
                  <TableCell className="px-3 font-medium">
                    <span className="min-w-0">{proxyName}</span>
                  </TableCell>
                  <TableCell className="px-3">
                    <ProxyProtocolBadge protocol={proxy.protocol} />
                  </TableCell>
                  <TableCell className="max-w-64 px-3">
                    <div className="flex min-w-0 items-center gap-2">
                      <ProxyAddressTypeBadge addressType={proxy.address_type} />
                      <span className="max-w-48 truncate text-sm" title={proxy.address}>{proxy.address}</span>
                    </div>
                  </TableCell>
                  <TableCell className="tnum px-3 text-sm">{proxy.port}</TableCell>
                  <TableCell className="w-28 max-w-28 px-3">
                    <TooltipText text={target} className="w-24 max-w-24 text-sm" />
                  </TableCell>
                  <TableCell className="px-3 text-center">
                    <Switch checked={proxy.enabled} disabled={updatingProxyId !== null} onCheckedChange={(enabled) => setProxyEnabled(proxy, enabled)} aria-label={`${proxy.enabled ? "停用" : "启用"}代理 ${proxyName}`} />
                  </TableCell>
                  <TableCell className="whitespace-nowrap px-3 text-right">
                    <div className="flex items-center justify-end gap-1">
                      <Button variant="ghost" size="icon" className="max-md:size-8" title="编辑代理" aria-label="编辑代理" onClick={() => setEditing(proxy)}><Pencil /></Button>
                      <Button variant="ghost" size="icon" className="max-md:size-8 text-destructive hover:text-destructive" title="删除代理" aria-label="删除代理" onClick={() => setDeleting(proxy)}><Trash2 /></Button>
                    </div>
                  </TableCell>
                </TableRow>
              )
            })}
            {showInternal && loading && <TableRow><TableCell colSpan={9} className="p-4"><Skeleton className="h-10 w-full" /></TableCell></TableRow>}
            {showInternal && error && <TableRow><TableCell colSpan={9} className="py-8 text-center text-sm text-destructive">
              <div role="alert">加载代理失败：{error}</div>
              <Button variant="outline" size="sm" className="mt-3" onClick={reload}>重试</Button>
            </TableCell></TableRow>}
          </TableBody>
          {showExternal && <TableBody>
            {visible.length > 0 && visibleExternal.length > 0 && <TableRow className="border-0 hover:bg-transparent"><TableCell colSpan={9} className="px-3 py-1"><div className="border-t border-dashed border-muted-foreground/40" /></TableCell></TableRow>}
            {visibleExternal.map(proxy => <ExternalProxyRow key={proxy.id} proxy={proxy} />)}
            {external.loading && <TableRow><TableCell colSpan={9} className="p-4"><Skeleton className="h-10 w-full" /></TableCell></TableRow>}
            {external.error && <TableRow><TableCell colSpan={9} className="py-8 text-center text-sm text-destructive">
              <div role="alert">加载外部代理失败：{external.error}</div>
              <Button variant="outline" size="sm" className="mt-3" onClick={() => void external.reload()}>重试</Button>
            </TableCell></TableRow>}
          </TableBody>}
          {!(showInternal && (loading || error)) && !(showExternal && (external.loading || external.error)) && !visible.length && !visibleExternal.length && (
            <TableBody><TableRow><TableCell colSpan={9} className="py-10 text-center text-sm text-muted-foreground">
              {typeFilter === "external" && !external.items.length ? "还没有外部代理，可在上方导入" : searching ? "没有匹配的代理" : "还没有代理，可在上方新增或导入"}
            </TableCell></TableRow></TableBody>
          )}
        </Table>
      </Card>

      {importing && <ExternalImportDialog onClose={() => setImporting(false)} />}
      {creating && <ProxyDialog compact={creationType === null} busy={creationBusy} onClose={() => setCreating(false)}>
        {creationType === null ? <><DialogHeader className="px-5 pt-5 pb-3 text-left"><DialogTitle>选择代理类型</DialogTitle><DialogDescription>选择要创建的代理服务</DialogDescription></DialogHeader><div className="flex flex-col gap-2 px-5 pb-5">{([
          ["vless", "VLESS Reality", "配置节点上的代理服务"],
          ["snell", "Snell", "单端口 TCP 代理"],
          ["hysteria2", "HY2", "单端口 UDP 代理"],
        ] as const).map(([type, title, description]) => <Button key={type} className="group h-auto w-full justify-between gap-3 rounded-lg px-4 py-3 text-left" variant="outline" onClick={() => setCreationType(type)}><span className="flex min-w-0 flex-col gap-1"><strong className="whitespace-nowrap text-sm font-medium">{title}</strong><span className="whitespace-nowrap text-xs font-normal text-muted-foreground">{description}</span></span><ArrowRight aria-hidden="true" className="size-4 shrink-0 text-muted-foreground transition-transform group-hover:translate-x-0.5" /></Button>)}</div></>
        : creationType === "vless" ? <ProxyForm embedded nodes={nodes} proxy={null} onClose={() => setCreating(false)} onSaved={reload} onBack={() => setCreationType(null)} onBusyChange={setCreationBusy} />
        : creationType === "snell" ? <SnellForm embedded proxy={null} nodes={nodes} onClose={() => setCreating(false)} onSaved={reload} onBack={() => setCreationType(null)} onBusyChange={setCreationBusy} />
        : creationType === "hysteria2" ? <Hysteria2Form embedded proxy={null} nodes={nodes} onClose={() => setCreating(false)} onSaved={reload} onBack={() => setCreationType(null)} onBusyChange={setCreationBusy} /> : null}
      </ProxyDialog>}
      {editing && (editing.protocol === "snell" ? <SnellForm nodes={nodes} proxy={editing} onClose={() => setEditing(null)} onSaved={reload} /> : editing.protocol === "hysteria2" ? <Hysteria2Form nodes={nodes} proxy={editing} onClose={() => setEditing(null)} onSaved={reload} /> : <ProxyForm nodes={nodes} proxy={editing} onClose={() => setEditing(null)} onSaved={reload} />)}
      {deleting && <ConfirmDialog
        title={`删除代理「${displayProxyName(deleting, nodeById.get(deleting.node_id))}」？`}
        description="删除会一并解除所有关联用户授权，并自动同步对应节点的代理配置。"
        confirmLabel="删除代理"
        busy={removing}
        onClose={() => setDeleting(null)}
        onConfirm={remove}
      />}
    </div>
  )
}

export function ProxiesPage(props: { nodes: Node[]; site: string; refusal: string; search: string; go: Go }) {
  return <ProxyPage {...props} />
}
