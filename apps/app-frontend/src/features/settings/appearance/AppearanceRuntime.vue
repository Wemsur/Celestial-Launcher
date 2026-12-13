<script setup lang="ts">
import { useQueryClient } from '@tanstack/vue-query'
import { getCurrentWindow } from '@tauri-apps/api/window'
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useTheme } from '@/composables/use-theme'
import BackgroundScene from './BackgroundScene.vue'
import { effectVariables, effectiveHue, paletteVariables, usesAutoHue } from './model'
import { backgroundPaletteOptions, useBackgroundPalette } from './use-background-palette'
import { applyWindowMaterial, ensureAppearanceLoaded, setRuntimeBackground, useAppearance } from './store'

const { renderedConfig: config, assets, windowActive, pauseCount, previewing } = useAppearance()
const theme = useTheme()
const displayed = ref<{ id: string; source: string } | null>(null)
const imageActive = computed(() => config.value.enabled && !!displayed.value)
const active = computed(() => imageActive.value || windowActive.value)
const supportsHue = computed(() => theme.active === 'customdark' || theme.active === 'customlight')
const { palette: imagePalette } = useBackgroundPalette(() => {
	const id = displayed.value?.id ?? null
	return supportsHue.value && imageActive.value && usesAutoHue(config.value, id) ? id : null
})
let generation = 0
let disposed = false
let deadline = Date.now() + config.value.intervalMinutes * 60_000
let timer: ReturnType<typeof setTimeout> | undefined
let queue: string[] = []
let rotating = false
let unlistenResize: (() => void) | undefined
let unlistenFocus: (() => void) | undefined
let hidden = true

function cancelTimer() { clearTimeout(timer); timer = undefined }
function resetDeadline() { deadline = Date.now() + config.value.intervalMinutes * 60_000; arm() }
function arm() {
	cancelTimer()
	if (hidden || pauseCount.value || previewing.value || !config.value.rotate || !imageActive.value || config.value.media.length < 2) return
	timer = setTimeout(() => { void rotate() }, Math.max(0, deadline - Date.now()))
}
async function visibleCheck() {
	try {
		const win = getCurrentWindow()
		hidden = document.visibilityState === 'hidden' || !(await win.isVisible()) || await win.isMinimized()
		if (disposed) return
		if (hidden) cancelTimer()
		else arm()
	} catch { hidden = document.hidden; arm() }
}
function shuffled(ids: string[]) {
	const result = [...ids]
	for (let i = result.length - 1; i > 0; i--) {
		const index = Math.floor(Math.random() * (i + 1))
		;[result[i], result[index]] = [result[index], result[i]]
	}
	return result
}
const queryClient = useQueryClient()
async function preload(id: string, source: string): Promise<boolean> {
	if (supportsHue.value && usesAutoHue(config.value, id)) {
		void queryClient.prefetchQuery(backgroundPaletteOptions(id))
	}
	return new Promise((resolve) => {
		const img = new Image()
		const timeout = setTimeout(() => { img.src = ''; resolve(false) }, 15_000)
		img.onload = () => { clearTimeout(timeout); resolve(true) }
		img.onerror = () => { clearTimeout(timeout); resolve(false) }
		img.src = source
	})
}
async function loadCurrent() {
	const token = ++generation
	if (!config.value.enabled) { displayed.value = null; syncAppearance(); return }
	const id = config.value.currentId
	const source = id ? assets.value[id]?.original : undefined
	if (id && source && await preload(id, source)) {
		if (token !== generation || disposed) return
		displayed.value = { id, source }
	} else if (token === generation && !disposed) {
		// Keep a usable previous picture while a replacement fails to load. An
		// explicitly cleared selection or a deleted previous picture still clears it.
		if (!id || !config.value.media.some((m) => m.id === displayed.value?.id)) displayed.value = null
		if (id) console.warn('当前背景无法加载，保留可用的上一张图片和背景记录')
	}
	if (token === generation && !disposed) { syncAppearance(); resetDeadline() }
}
function syncAppearance() {
	const body = document.body
	const freeColor = supportsHue.value
	const hue = freeColor
		? effectiveHue(config.value, displayed.value?.id ?? null, imageActive.value, imagePalette.value)
		: config.value.hue
	// Only custom palettes use hue-based surface colouring. Semantic colours stay untouched.
	document.documentElement.style.setProperty('--brand-hue', String(hue))
	const palette = paletteVariables(document.documentElement)
	const effective = {
		...config.value,
		window: { ...config.value.window, tint: freeColor ? config.value.window.tint : 0 },
		surfaces: { ...config.value.surfaces, tint: freeColor ? config.value.surfaces.tint : 0 },
	}
	const variables = { ...palette, ...effectVariables(effective, active.value, windowActive.value) }
	for (const [name, value] of Object.entries(variables)) body.style.setProperty(name, String(value))
	body.classList.toggle('appearance-effects', active.value)
	body.classList.toggle('appearance-light', theme.active === 'customlight')
	document.documentElement.classList.toggle('appearance-window-active', windowActive.value)
}
async function rotate() {
	try {
		const win = getCurrentWindow()
		hidden = !(await win.isVisible()) || await win.isMinimized() || document.hidden
	} catch { hidden = document.hidden }
	if (disposed || rotating || hidden || pauseCount.value || previewing.value || !config.value.enabled || !config.value.rotate) return
	rotating = true
	const revision = config.value.revision
	const token = generation
	try {
		const ids = config.value.media.filter((m) => assets.value[m.id]).map((m) => m.id)
		queue = queue.filter((id) => ids.includes(id) && id !== displayed.value?.id)
		if (!queue.length) {
			queue = shuffled(ids)
			if (queue[0] === displayed.value?.id && queue.length > 1) [queue[0], queue[1]] = [queue[1], queue[0]]
		}
		while (queue.length) {
			const id = queue.shift()!
			const source = assets.value[id]?.original
			if (!source || !(await preload(id, source))) { console.warn('跳过无法加载的轮换背景', id); continue }
			if (disposed || token !== generation || hidden || pauseCount.value || previewing.value || revision !== config.value.revision) return
			await setRuntimeBackground(id, revision)
			return
		}
	} catch (error) { console.warn('背景轮换失败，保留当前图片', error) }
	finally { rotating = false; if (!disposed) resetDeadline() }
}
watch([() => config.value.currentId, () => config.value.enabled, assets], () => { void loadCurrent() })
watch(() => config.value.revision, () => { queue = []; resetDeadline() })
watch(() => config.value.window.enabled, async (enabled) => { await applyWindowMaterial(enabled); if (!disposed) syncAppearance() })
watch(config, syncAppearance, { deep: true, flush: 'post' })
watch([() => theme.active, () => theme.hueValue, windowActive, imagePalette], syncAppearance, { flush: 'post' })
watch([pauseCount, previewing], ([paused, preview]) => { if (paused || preview) cancelTimer(); else resetDeadline() })
onMounted(async () => {
	document.addEventListener('visibilitychange', visibleCheck)
	window.addEventListener('focus', visibleCheck)
	try {
		await ensureAppearanceLoaded()
		if (disposed) return
		await applyWindowMaterial(config.value.window.enabled)
		await loadCurrent()
		await visibleCheck()
		unlistenResize = await getCurrentWindow().onResized(() => { void visibleCheck() })
		unlistenFocus = await getCurrentWindow().onFocusChanged(() => { void visibleCheck() })
		if (disposed) { unlistenResize(); unlistenFocus() }
	} catch (error) { console.error('外观初始化失败，使用普通主题', error) }
})
onBeforeUnmount(() => {
	disposed = true; generation++; cancelTimer(); unlistenResize?.(); unlistenFocus?.()
	document.removeEventListener('visibilitychange', visibleCheck)
	window.removeEventListener('focus', visibleCheck)
})
</script>

<template>
	<Teleport to="body">
		<div class="appearance-background-host">
			<BackgroundScene :config="config" :source="imageActive ? displayed?.source : undefined" :window-active="windowActive" transition interactive />
		</div>
	</Teleport>
</template>

<style scoped>
.appearance-background-host { position: fixed; inset: 0; z-index: -1; pointer-events: none; }
</style>
