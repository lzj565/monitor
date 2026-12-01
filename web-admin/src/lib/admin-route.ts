export function normaliseRoute(path: string, search: string) {
  let next = path.replace(/\/$/, "") || "/admin/nodes"
  if (next === "/admin") next = "/admin/nodes"
  if (next === "/admin/subscriptions") next = "/admin/users"
  if (next === "/user") next = "/user/center"
  if (next === "/admin/external-proxies") {
    const params = new URLSearchParams(search)
    params.set("type", "external")
    return { path: "/admin/proxies", search: `?${params}` }
  }
  return { path: next, search }
}
