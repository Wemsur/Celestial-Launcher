import { onScopeDispose, type Ref, ref, watch } from 'vue'
import { type RouteLocationNormalized, useRoute, useRouter } from 'vue-router'

import { debugStartup } from '@/helpers/startup-debug'

import { getRootRouteKey, type RootRouteLoad } from './root-route-key'
import { useAppLoadingState } from './use-app-loading-state'
import { useViewportScrollRestore } from './use-viewport-scroll-restore'

type RouteLoadingOptions = {
	stateInitialized: Readonly<Ref<boolean>>
	stateFailed: Readonly<Ref<boolean>>
}

export function useRouteLoading({ stateInitialized, stateFailed }: RouteLoadingOptions) {
	const router = useRouter()
	const route = useRoute()
	const canNavigateBack = ref(false)
	const canNavigateForward = ref(false)
	const onboardingPageReady = ref(true)
	let initialLoadToken: symbol | null = null
	let routerToken: symbol | null = null
	let suspenseToken: symbol | null = null
	let suspenseLoad: RootRouteLoad | null = null
	let navigation: RouteLocationNormalized | null = null
	const releaseTimers = new Set<ReturnType<typeof setTimeout>>()
	const viewportScroll = useViewportScrollRestore()

	const loading = useAppLoadingState(() => ({
		stateInitialized: stateInitialized.value,
		stateFailed: stateFailed.value,
		initialStatePending: !!initialLoadToken,
		navigationPending: !!routerToken,
		routeSuspensePending: !!suspenseToken,
		route: route.path,
	}))
	loading.setEnabled(false)
	initialLoadToken = loading.begin('Initial app state')

	function updateHistoryNavigationState() {
		const historyState = window.history.state
		canNavigateBack.value = historyState?.back != null
		canNavigateForward.value = historyState?.forward != null
	}

	function releaseInitialAndNavigationTokens() {
		if (initialLoadToken) {
			loading.end(initialLoadToken)
			initialLoadToken = null
		}
		if (routerToken) {
			loading.end(routerToken)
			routerToken = null
		}
	}

	function releaseSuspenseToken() {
		suspenseLoad = null
		if (suspenseToken) {
			loading.end(suspenseToken)
			suspenseToken = null
		}
	}

	function releaseSettledNavigation(to: RouteLocationNormalized, failed = false) {
		if (navigation !== to) return
		const token = routerToken
		const timer = setTimeout(() => {
			releaseTimers.delete(timer)
			if (navigation !== to || routerToken !== token) return
			debugStartup('Route loading release check', {
				route: to.path,
				suspensePending: !!suspenseLoad,
				stateInitialized: stateInitialized.value,
			})
			if (failed && routerToken) {
				loading.end(routerToken)
				routerToken = null
			}
			if (!suspenseLoad && stateInitialized.value) {
				releaseInitialAndNavigationTokens()
			}
		}, 100)
		releaseTimers.add(timer)
	}

	updateHistoryNavigationState()

	watch(
		() => getRootRouteKey(router.currentRoute.value),
		(key) => {
			if (suspenseLoad && suspenseLoad.key !== key) {
				releaseSuspenseToken()
				viewportScroll.onRouteResolved()
				onboardingPageReady.value = true
			}
		},
		{ flush: 'sync' },
	)

	const removeBeforeEach = router.beforeEach((to, from) => {
		debugStartup('Route navigation started', { to: to.path, from: from.path })
		navigation = to
		if (routerToken) loading.end(routerToken)
		routerToken = loading.begin(`Route navigation: ${to.path}`)
	})
	const removeAfterEach = router.afterEach((to, from, failure) => {
		debugStartup('Route navigation settled', { to: to.path, failed: !!failure })
		updateHistoryNavigationState()
		releaseSettledNavigation(to, !!failure)
	})
	const removeOnError = router.onError((error, to) => {
		console.error('Route navigation failed', error)
		releaseSettledNavigation(to, true)
	})

	function onSuspensePending(load: RootRouteLoad) {
		if (load.key !== getRootRouteKey(router.currentRoute.value)) return
		onboardingPageReady.value = false
		debugStartup('Route Suspense pending', { route: route.path })
		releaseSuspenseToken()
		suspenseLoad = load
		viewportScroll.onRoutePending()
		suspenseToken = loading.begin(`Route Suspense: ${route.path}`)
	}

	function onSuspenseResolve(load: RootRouteLoad) {
		if (load.key !== getRootRouteKey(router.currentRoute.value)) return
		if (suspenseLoad && suspenseLoad.id !== load.id) return
		releaseSuspenseToken()
		onboardingPageReady.value = true
		debugStartup('Route Suspense resolved', { route: route.path })
		viewportScroll.onRouteResolved()
		if (!navigation || navigation === router.currentRoute.value) {
			releaseInitialAndNavigationTokens()
		}
	}

	watch(stateInitialized, (ready) => {
		debugStartup('State readiness changed', { ready })
		if (ready) releaseInitialAndNavigationTokens()
	})

	onScopeDispose(() => {
		removeBeforeEach()
		removeAfterEach()
		removeOnError()
		for (const timer of releaseTimers) clearTimeout(timer)
		releaseTimers.clear()
		releaseInitialAndNavigationTokens()
		if (suspenseToken) {
			loading.end(suspenseToken)
			suspenseToken = null
		}
	})

	return {
		loading,
		canNavigateBack,
		canNavigateForward,
		onboardingPageReady,
		onSuspensePending,
		onSuspenseResolve,
	}
}
