import { convertFileSrc, invoke } from '@tauri-apps/api/core'
import { computed, readonly, ref, shallowReadonly, shallowRef } from 'vue'

import { cloneAppearance, defaultAppearance, type Appearance, type BackgroundAsset, type BackgroundMedia } from './model'

// Keep the committed document separate from the live, reversible preview.
// Preview changes must never move the saved baseline or persist a rotation.
const config = shallowRef<Appearance>(defaultAppearance())
const preview = shallowRef<Appearance | null>(null)
const renderedConfig = computed(() => preview.value ?? config.value)
const previewing = computed(() => preview.value !== null)
export function previewAppearance(value: Appearance | null): void {
	preview.value = value ? cloneAppearance(value) : null
}
const assets = shallowRef<Record<string, BackgroundAsset>>({})
const loaded = ref(false)
const loadError = ref('')
const windowActive = ref(false)
const windowError = ref('')
const pauseCount = ref(0)
let loading: Promise<void> | undefined
let materialQueue: Promise<void> = Promise.resolve()

function adoptAssets(values: BackgroundAsset[]) {
	assets.value = { ...assets.value, ...Object.fromEntries(values.map((a) => [a.id, {
		...a, original: convertFileSrc(a.original), thumbnail: convertFileSrc(a.thumbnail),
	}])) }
}
export function ensureAppearanceLoaded(): Promise<void> {
	if (loaded.value) return Promise.resolve()
	return loading ??= (async () => {
		try {
			const cachedHue = localStorage.getItem('celestial_hue_value')
			const legacyHue = cachedHue === null ? undefined : Number(cachedHue)
			config.value = await invoke<Appearance>('appearance_load', {
				legacyHue: Number.isInteger(legacyHue) && legacyHue! >= 0 && legacyHue! <= 360 ? legacyHue : null,
			})
			adoptAssets(await invoke<BackgroundAsset[]>('appearance_assets'))
			loaded.value = true
			loadError.value = ''
		} catch (error) {
			loadError.value = String(error)
			throw error
		} finally { loading = undefined }
	})()
}
export async function importBackground(file: File): Promise<BackgroundMedia> {
	if (!file.size || file.size > 32 * 1024 * 1024) throw new Error('图片必须小于或等于 32 MiB')
	const result = await invoke<{ media: BackgroundMedia; asset: BackgroundAsset }>('appearance_import', {
		bytes: Array.from(new Uint8Array(await file.arrayBuffer())), name: file.name,
	})
	adoptAssets([result.asset])
	return result.media
}
export async function saveAppearance(value: Appearance): Promise<Appearance> {
	const saved = await invoke<Appearance>('appearance_save', { config: cloneAppearance(value) })
	config.value = saved
	return saved
}
export async function discardBackgrounds(ids: string[]): Promise<void> {
	if (ids.length) await invoke('appearance_discard', { ids })
}
export async function setRuntimeBackground(id: string, revision: number): Promise<void> {
	await invoke('appearance_set_current', { id, revision })
	// Do not overwrite a new preferences save with an obsolete rotation result.
	if (config.value.revision === revision) config.value = { ...config.value, currentId: id }
}
export function applyWindowMaterial(enabled: boolean): Promise<void> {
	materialQueue = materialQueue.catch(() => {}).then(() => updateWindowMaterial(enabled))
	return materialQueue
}
async function updateWindowMaterial(enabled: boolean): Promise<void> {
	try {
		windowActive.value = await invoke<boolean>('appearance_window_effect', { enabled })
		windowError.value = enabled && !windowActive.value ? '当前系统无法启用窗口材质' : ''
	} catch (error) {
		windowActive.value = false
		windowError.value = `当前系统无法启用窗口材质：${String(error)}`
		// Clear a formerly active material as well as restoring an opaque CSS base.
		try { await invoke('appearance_window_effect', { enabled: false }) } catch { /* CSS fallback remains opaque. */ }
	}
}
export function pauseAppearanceRotation(): () => void {
	pauseCount.value++
	let released = false
	return () => { if (!released) { released = true; pauseCount.value-- } }
}
export function useAppearance() {
	return { config: shallowReadonly(config), renderedConfig, previewing, assets: shallowReadonly(assets), loaded: readonly(loaded),
		loadError: readonly(loadError), windowActive: readonly(windowActive), windowError: readonly(windowError), pauseCount: readonly(pauseCount) }
}
