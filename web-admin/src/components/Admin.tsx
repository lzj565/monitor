import { useState } from "react"
import { Activity, ArrowUpCircle, Bell, ChevronDown, Database, Network, Palette, Radio, Server, Settings, Shield, Users } from "lucide-react"
import { behind, outdatedAgents, type Node } from "@/lib/api"
import { useVersions } from "./admin/hooks"
import { lazy, Suspense } from "react"

const Nodes = lazy(() => import("./admin/Nodes").then((m) => ({ default: m.Nodes })))
const Ping = lazy(() => import("./admin/Ping").then((m) => ({ default: m.Ping })))
const Themes = lazy(() => import("./admin/Themes").then((m) => ({ default: m.Themes })))
const SettingsTab = lazy(() => import("./admin/Settings").then((m) => ({ default: m.SettingsTab })))
const Notify = lazy(() => import("./admin/Settings").then((m) => ({ default: m.Notify })))
const Security = lazy(() => import("./admin/Security").then((m) => ({ default: m.Security })))
const Data = lazy(() => import("./admin/Data").then((m) => ({ default: m.Data })))
const Update = lazy(() => import("./admin/Update").then((m) => ({ default: m.Update })))
const ProxiesPage = lazy(() => import("@/components/Resources").then((m) => ({ default: m.ProxiesPage })))
const UsersResourcePage = lazy(() => import("@/components/Resources").then((m) => ({ default: m.UsersResourcePage })))
const ProxyTrafficPage = lazy(() => import("@/components/ProxyTrafficPage").then((m) => ({ default: m.ProxyTrafficPage })))

// Each area is its own route rather than a tab, so a page can be linked to and a
// reload returns to the same section.
export const ADMIN_SECTIONS = [
  { path: "/admin/nodes", label: "节点", icon: Server },
  { path: "/admin/proxies", label: "代理", icon: Network },
  { path: "/admin/users", label: "用户", icon: Users },
  { path: "/admin/traffic", label: "流量", icon: Activity },
  { path: "/admin/ping", label: "延迟", icon: Radio },
  { path: "/admin/notify", label: "通知", icon: Bell },
  { path: "/admin/data", label: "数据", icon: Database },
  { path: "/admin/themes", label: "主题", icon: Palette },
  { path: "/admin/security", label: "安全", icon: Shield },
  { path: "/admin/settings", label: "设置", icon: Settings },
  { path: "/admin/update", label: "更新", icon: ArrowUpCircle },
] as const

export function Admin({
  path,
  search,
  go,
  nodes,
  refresh,
  site,
  refusal,
  reloadMe,
}: {
  path: string
  search: string
  go: (to: string) => void
  nodes: Node[]
  refresh: () => void
  site: string
  refusal: string
  reloadMe: () => void
}) {
  const { versions, reload } = useVersions()
  const [menuOpen, setMenuOpen] = useState(false)
  const current = ADMIN_SECTIONS.find((section) => section.path === path) ?? ADMIN_SECTIONS[0]
  // One dot for both; the page separates them. Absent when switched off on that
  // page, or when the lookup failed and the page has nothing to say.
  const updates =
    !!versions?.notice
    && (behind(versions.hub, versions.hub_latest) || outdatedAgents(nodes, versions.agent_latest).length > 0)
  return (
    <div className="flex flex-col gap-6 md:flex-row">
      <div className="min-w-0 md:w-40 md:shrink-0">
        <button type="button" aria-controls="admin-navigation" aria-expanded={menuOpen}
          onClick={() => setMenuOpen(!menuOpen)}
          className="flex min-h-11 w-full items-center justify-between rounded-lg border bg-card px-3 text-sm font-medium md:hidden">
          {current.label} <ChevronDown className="size-4" />
        </button>
        <nav id="admin-navigation" aria-label="管理后台"
          className={`mt-2 rounded-lg border bg-card p-2 md:mt-0 md:block ${menuOpen ? "block" : "hidden"}`}>
          {[
            { label: "资源", sections: ADMIN_SECTIONS.slice(0, 3) },
            { label: "监测", sections: ADMIN_SECTIONS.slice(3, 6) },
            { label: "系统", sections: ADMIN_SECTIONS.slice(6) },
          ].map(({ label, sections }) => (
            <div key={label} className="flex flex-col gap-0.5 border-b py-2 first:pt-0 last:border-0 last:pb-0">
              <p className="px-2 py-1 text-xs text-muted-foreground">{label}</p>
              {sections.map(({ path: to, label, icon: Icon }) => (
                <button key={to} type="button" aria-current={path === to ? "page" : undefined}
                  onClick={() => { setMenuOpen(false); go(to) }}
                  className="flex min-h-11 items-center gap-2 rounded-md border-s-2 border-transparent px-2 text-sm text-muted-foreground hover:bg-muted hover:text-foreground aria-[current=page]:border-primary aria-[current=page]:bg-secondary aria-[current=page]:font-semibold aria-[current=page]:text-foreground md:min-h-9">
                  <Icon className="size-4" /> {label}
                  {to === "/admin/update" && updates && <span className="ml-auto size-1.5 rounded-full bg-primary" role="img" aria-label="有新版本" />}
                </button>
              ))}
            </div>
          ))}
        </nav>
      </div>

      <div className="min-w-0 flex-1">
        {path !== "/admin/nodes" && path !== "/admin/traffic" && (
          <h1 className="mb-4 text-2xl font-semibold tracking-tight">{current.label}</h1>
        )}
        <Suspense fallback={<p className="p-6 text-sm text-muted-foreground">加载中…</p>}>
        {path === "/admin/traffic" ? (
          <ProxyTrafficPage />
        ) : path === "/admin/proxies" ? (
          <ProxiesPage nodes={nodes} site={site} refusal={refusal} search={search} go={go} />
        ) : path === "/admin/users" ? (
          <UsersResourcePage nodes={nodes} search={search} />
        ) : path === "/admin/ping" ? (
          <Ping nodes={nodes} />
        ) : path === "/admin/notify" ? (
          <Notify nodes={nodes} refresh={refresh} />
        ) : path === "/admin/data" ? (
          <Data />
        ) : path === "/admin/themes" ? (
          <Themes />
        ) : path === "/admin/security" ? (
          <Security site={site} />
        ) : path === "/admin/settings" ? (
          <SettingsTab onSaved={reloadMe} />
        ) : path === "/admin/update" ? (
          <Update versions={versions} reload={reload} nodes={nodes} site={site} refusal={refusal} />
        ) : (
          <Nodes nodes={nodes} refresh={refresh} site={site} refusal={refusal} />
        )}
        </Suspense>
      </div>
    </div>
  )
}
