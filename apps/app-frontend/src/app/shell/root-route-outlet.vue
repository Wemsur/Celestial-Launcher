<script setup lang="ts">
import { nextTick, onScopeDispose, ref, shallowRef, type VNode, watch } from 'vue'
import { useRouter } from 'vue-router'

import { getRootRouteKey, type RootRouteLoad } from '@/app/runtime/root-route-key'

const props = defineProps<{
	component: VNode
}>()

const emit = defineEmits<{
	pending: [load: RootRouteLoad]
	resolve: [load: RootRouteLoad]
}>()

type RouteEntry = {
	load: RootRouteLoad
	onPending: () => void
	onResolve: () => void
}

const router = useRouter()
const entry = shallowRef<RouteEntry>()
const entering = ref(false)
let enterTimer: ReturnType<typeof setTimeout> | undefined
let disposed = false

function stopEnter() {
	clearTimeout(enterTimer)
	enterTimer = undefined
	entering.value = false
}

watch(
	() => getRootRouteKey(router.currentRoute.value),
	(key) => {
		stopEnter()
		if (key === null) {
			entry.value = undefined
			return
		}

		const load: RootRouteLoad = { id: Symbol('Root route load'), key }
		const isCurrent = () => !disposed && entry.value?.load === load
		entry.value = {
			load,
			onPending() {
				if (!isCurrent()) return
				stopEnter()
				emit('pending', load)
			},
			onResolve() {
				if (!isCurrent()) return
				emit('resolve', load)
				void nextTick(() => {
					if (!isCurrent()) return
					entering.value = true
					clearTimeout(enterTimer)
					enterTimer = setTimeout(stopEnter, 170)
				})
			},
		}
	},
	{ immediate: true, flush: 'sync' },
)

onScopeDispose(() => {
	disposed = true
	stopEnter()
})
</script>

<template>
	<div class="root-route-outlet" :class="{ 'root-route-outlet--entering': entering }">
		<!-- KeepAlive must see the real page through Suspense, not an animation wrapper.
		     A new boundary also invalidates pending work when another root page replaces it. -->
		<KeepAlive v-if="entry" include="LibraryPage">
			<Suspense
				:key="entry.load.key"
				:timeout="0"
				@pending="entry.onPending"
				@resolve="entry.onResolve"
			>
				<component :is="props.component" :key="entry.load.key" />
				<template #fallback>
					<div class="h-full w-full" data-root-route-fallback aria-busy="true"></div>
				</template>
			</Suspense>
		</KeepAlive>
	</div>
</template>

<style scoped>
.root-route-outlet {
	display: contents;
}

@media (prefers-reduced-motion: no-preference) {
	.root-route-outlet--entering > :deep(:not([data-root-route-fallback])) {
		animation: root-route-enter 170ms ease-out;
	}

	@keyframes root-route-enter {
		from {
			opacity: 0;
		}

		to {
			opacity: 1;
		}
	}
}
</style>
