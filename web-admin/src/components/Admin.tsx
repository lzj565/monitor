import { AdminResourcesProvider } from "@/components/AdminResources"
import { Activity, ArrowUpCircle, Bell, Database, Network, Palette, Radio, Server, Settings, Shield, Users } from "lucide-react"
import { behind, outdatedAgents, type Node } from "@/lib/api"
import { useVersions } from "./admin/hooks"
import { lazy, Suspense, useEffect, useRef } from "react"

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
  nodeError,
}: {
  path: string
  search: string
  go: (to: string) => void
  nodeError: string | null
  nodes: Node[] | null
  refresh: () => void
  site: string
  refusal: string
  reloadMe: () => void
}) {
  const { versions, error: versionError, reload } = useVersions()
  // Below `md` the sections are one scrolling row about twice the width of a
  // phone, so a page opened directly would otherwise have its button out of
  // view. Only the row scrolls, never the window.
  const navRef = useRef<HTMLElement>(null)
  useEffect(() => {
    const nav = navRef.current
    const current = nav?.querySelector<HTMLElement>("[aria-current=page]")
    if (!nav || !current) return
    const row = nav.getBoundingClientRect()
    const button = current.getBoundingClientRect()
    if (button.left < row.left || button.right > row.right) {
      nav.scrollLeft += button.left - row.left - (row.width - button.width) / 2
    }
  }, [path])
  const current = ADMIN_SECTIONS.find((section) => section.path === path) ?? ADMIN_SECTIONS[0]
  // One dot for both; the page separates them. Absent when switched off on that
  // page, or when the lookup failed and the page has nothing to say.
  const updates =
    !!versions?.notice
    && (behind(versions.hub, versions.hub_latest) || outdatedAgents(nodes ?? [], versions.agent_latest).length > 0)
  return (
    <div className="mx-auto flex max-w-7xl flex-col gap-6 px-4 py-6 md:flex-row">
      <nav id="admin-navigation" aria-label="管理后台" ref={navRef} className="flex gap-1 overflow-x-auto md:w-44 md:shrink-0 md:flex-col md:overflow-visible">
        {ADMIN_SECTIONS.map(({ path: to, label, icon: Icon }) => {
          const active = current.path === to
          return (
            <a
              key={to}
              href={to}
              onClick={(event) => {
                if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return
                event.preventDefault()
                if (path !== to || search) { go(to); window.scrollTo(0, 0) }
                document.getElementById("admin-content")?.focus({ preventScroll: true })
              }}
              aria-current={active ? "page" : undefined}
              className={`flex shrink-0 items-center gap-2 rounded-md px-3 py-2 text-sm transition-colors ${
                active ? "bg-secondary font-medium" : "text-muted-foreground hover:bg-muted hover:text-foreground"
              }`}
            >
              <Icon className="size-4" />
              {label}
              {to === "/admin/update" && updates && (
                <span className="ml-1 size-1.5 shrink-0 rounded-full bg-foreground md:ml-auto" role="img" aria-label="有新版本" title="有新版本" />
              )}
            </a>
          )
        })}
      </nav>

      <main id="admin-content" tabIndex={-1} className="min-w-0 flex-1 scroll-mt-20 focus:outline-none">
        {nodeError && <div role="alert" className="admin-feedback"><span>{nodes && !nodeError.includes("上次") ? "正在显示上次取得的节点数据。 " : ""}{nodeError}</span><button type="button" onClick={refresh} className="underline underline-offset-4">重试</button></div>}
        {(!nodes || (current.path !== "/admin/nodes" && current.path !== "/admin/traffic")) && (
          <h1 className="sr-only">{current.label}</h1>
        )}
        {nodes ? <AdminResourcesProvider nodes={nodes}><Suspense fallback={<p role="status" className="admin-placeholder">加载中…</p>}>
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
          <Update versions={versions} error={versionError} reload={reload} nodes={nodes} site={site} refusal={refusal} />
        ) : (
          <Nodes nodes={nodes} refresh={refresh} site={site} refusal={refusal} />
        )}
        </Suspense></AdminResourcesProvider> : !nodeError && <p role="status" className="admin-placeholder">正在加载节点…</p>}
      </main>
    </div>
  )
}
