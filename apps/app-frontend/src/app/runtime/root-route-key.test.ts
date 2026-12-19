import { describe, expect, it } from 'vitest'
import { createMemoryHistory, createRouter } from 'vue-router'

import { getRootRouteKey } from './root-route-key'

const page = { render: () => null }

function createRoutes() {
	return createRouter({
		history: createMemoryHistory(),
		routes: [
			{ path: '/', component: page },
			{
				path: '/browse/:projectType',
				component: page,
				children: [{ path: 'p/:id/versions', component: page }],
			},
			{
				path: '/instance/:id',
				component: page,
				children: [{ path: 'logs', component: page }],
			},
			{
				path: '/project/:id',
				component: page,
				children: [{ path: 'versions', component: page }],
			},
			{ path: '/source/:sourceId/:projectId', component: page },
		],
	})
}

describe('root route identity', () => {
	it('reuses Browse for type, query, hash and split detail changes', () => {
		const router = createRoutes()
		const key = (path: string) => getRootRouteKey(router.resolve(path))

		expect(key('/browse/mod')).toBe(key('/browse/modpack?q=example#results'))
		expect(key('/browse/mod')).toBe(key('/browse/mod/p/example/versions'))
	})

	it('reuses instance and project tabs but replaces a different entity', () => {
		const router = createRoutes()
		const key = (path: string) => getRootRouteKey(router.resolve(path))

		expect(key('/instance/first')).toBe(key('/instance/first/logs'))
		expect(key('/instance/first')).not.toBe(key('/instance/second/logs'))
		expect(key('/project/first')).toBe(key('/project/first/versions'))
		expect(key('/project/first')).not.toBe(key('/project/second'))
		expect(key('/instance/first')).not.toBe(key('/project/first'))
	})

	it('distinguishes content sources and encoded project ids', () => {
		const router = createRoutes()
		const key = (path: string) => getRootRouteKey(router.resolve(path))

		expect(key('/source/first/owner%2Frepo')).not.toBe(key('/source/second/owner%2Frepo'))
		expect(key('/source/first/owner%2Frepo')).not.toBe(key('/source/first/other%2Frepo'))
	})
})
