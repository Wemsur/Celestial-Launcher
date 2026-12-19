import type { RouteLocationNormalized, RouteRecordNormalized } from 'vue-router'

export type RootRouteLoad = {
	id: symbol
	key: string
}

/** Keeps entity changes distinct without remounting the root page for filters or child tabs. */
export function getRootRouteKey(route: RouteLocationNormalized): string | null {
	const matchedRoot = route.matched[0]
	if (!matchedRoot) return null
	const root: RouteRecordNormalized = matchedRoot.aliasOf ?? matchedRoot
	const identity = [...root.path.matchAll(/:([A-Za-z_][A-Za-z0-9_]*)/g)]
		.map((match) => match[1])
		.filter((param) => param !== 'projectType')
		.map((param) => [param, route.params[param] ?? null])

	return JSON.stringify([root.path, identity])
}
