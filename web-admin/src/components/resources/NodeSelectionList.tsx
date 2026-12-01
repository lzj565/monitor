import { useState, type ReactNode } from "react"
import { AdminSearchInput } from "@/components/AdminShared"
import { Badge } from "@/components/ui/badge"
import { Button } from "@/components/ui/button"
import { Skeleton } from "@/components/ui/skeleton"

type Entry = {
  id: number
  name: string
  protocol: string
  address: string | null
  port: number | null
  enabled: boolean
  server?: string
}

type Props = {
  entries: Entry[]
  selected: ReadonlySet<number>
  onChange: (ids: Set<number>) => void
  disabled: boolean
  loading?: boolean
  error?: string
  onRetry?: () => void
  options?: ReactNode
}

export function NodeSelectionList({ entries, selected, onChange, disabled, loading, error, onRetry, options }: Props) {
  const [query, setQuery] = useState("")
  const needle = query.trim().toLocaleLowerCase()
  const visible = entries.filter(entry =>
    [entry.name, entry.server, entry.address, entry.protocol, entry.port].join(" ").toLocaleLowerCase().includes(needle),
  )
  const locked = disabled || loading || Boolean(error)
  return (
    <div className="flex min-h-0 flex-1 flex-col gap-3 px-4 pb-4 sm:px-6">
      {options}
      <div className="flex shrink-0 flex-wrap items-center gap-2" onKeyDown={event => {
        if (event.key === "Enter" && event.target instanceof HTMLInputElement) event.preventDefault()
      }}>
        <AdminSearchInput value={query} onChange={setQuery} placeholder="搜索名称、服务器或地址" className="min-w-44 flex-1" />
        <div className="flex gap-2">
          <Button type="button" variant="outline" size="sm" disabled={locked || !entries.length} onClick={() => onChange(new Set(entries.map(entry => entry.id)))}>全选入口</Button>
          <Button type="button" variant="outline" size="sm" disabled={locked || !selected.size} onClick={() => onChange(new Set())}>清空选择</Button>
        </div>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto rounded-md border">
        {error ? <div role="alert" className="break-words p-3 text-sm text-destructive">{error}{onRetry && <Button type="button" variant="link" onClick={onRetry}>重试</Button>}</div>
          : loading ? <div aria-label="正在加载入口" className="space-y-3 p-3"><Skeleton className="h-10 w-full" /><Skeleton className="h-10 w-full" /></div>
          : visible.length ? visible.map(entry => {
            const checked = selected.has(entry.id)
            const host = entry.address?.includes(":") && !entry.address.startsWith("[") ? `[${entry.address}]` : entry.address
            return (
              <label key={entry.id} className={`flex min-h-14 items-start gap-3 border-b px-3 py-2.5 last:border-0 focus-within:ring-2 focus-within:ring-inset focus-within:ring-ring ${checked ? "bg-muted" : ""} ${locked ? "cursor-default" : "cursor-pointer hover:bg-muted/70"}`}>
                <input type="checkbox" className="mt-1 size-4 shrink-0 accent-primary" disabled={locked} checked={checked} onChange={event => {
                  const next = new Set(selected)
                  if (event.target.checked) next.add(entry.id)
                  else next.delete(entry.id)
                  onChange(next)
                }} />
                <span className="min-w-0 space-y-1">
                  <span className="flex flex-wrap items-center gap-2">
                    <span className="text-sm font-medium [overflow-wrap:anywhere]">{entry.name}</span>
                    <Badge variant="outline">{entry.protocol}</Badge>
                    {!entry.enabled && <Badge variant="secondary">已停用</Badge>}
                  </span>
                  <span className="block text-xs text-muted-foreground [overflow-wrap:anywhere]">{[entry.server, host && (entry.port == null ? host : `${host}:${entry.port}`)].filter(Boolean).join(" · ")}</span>
                </span>
              </label>
            )
          }) : <p className="p-4 text-sm text-muted-foreground">{entries.length ? "没有匹配的入口" : "目前没有可授权的入口"}</p>}
      </div>
    </div>
  )
}
