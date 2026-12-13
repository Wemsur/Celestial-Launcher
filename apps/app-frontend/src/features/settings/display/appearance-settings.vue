<script setup lang="ts">
import { AppearanceSettingsLayout, Button, Checkbox, DropdownSelect, Input, injectAuth, injectUserPreferences, provideAppearanceSettings, Slider, Toggle, useSavable } from '@modrinth/ui'
import { platform } from '@tauri-apps/plugin-os'
import { computed, h, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useAppSettings } from '@/composables/use-app-settings'
import { type ColorTheme, isDarkTheme, useTheme } from '@/composables/use-theme'
import { injectAppSettingsModal } from '@/features/settings/app-settings-modal/context'
import { type AppSettings, get, set } from '@/helpers/settings'
import BackgroundGrid from '../appearance/BackgroundGrid.vue'
import EffectsModal from '../appearance/EffectsModal.vue'
import { cloneAppearance, hueModeLabels, type Appearance, type BackgroundMedia, type HueMode } from '../appearance/model'
import { useBackgroundPalette } from '../appearance/use-background-palette'
import { discardBackgrounds, ensureAppearanceLoaded, importBackground, pauseAppearanceRotation, previewAppearance, saveAppearance, useAppearance } from '../appearance/store'

const theme = useTheme()
const appSettings = useAppSettings()
const auth = injectAuth()
const { updatePreferences } = injectUserPreferences()
const settingsModal = injectAppSettingsModal()
const os = platform()
const { config, loaded, loadError, windowError } = useAppearance()
const importing = ref(false)
const error = ref('')
const removed = ref<{ item: BackgroundMedia; index: number; currentId: string | null }[]>([])
const temporary = new Set<string>()
let disposed = false
// Freeze the runtime selection while this page owns a draft. Automatic rotation
// must not turn a clean settings form into an apparent unsaved edit.
const releaseRotation = pauseAppearanceRotation()

type AppearanceSettingsState = {
	theme: ColorTheme
	syncAcrossDevices: boolean
	advancedRendering: boolean
	nativeDecorations: boolean
	instanceCardIconBg: boolean
	appearance: Appearance
}
// Live previews must not become useSavable's saved baseline.
const committed = ref({ theme: theme.preferred, syncAcrossDevices: theme.syncAcrossDevices,
	advancedRendering: theme.advancedRendering, nativeDecorations: appSettings.nativeDecorations,
	instanceCardIconBg: theme.instanceCardIconBg })
function getState(): AppearanceSettingsState {
	return { ...committed.value, appearance: cloneAppearance(config.value) }
}
const { saved, current, changes, saving, hasChanges, reset, save } = useSavable(getState, async (appearanceChanges) => {
	if (importing.value || !loaded.value) throw new Error('请等待背景图片加载完成')
	const value = current.value
	if (value.syncAcrossDevices && auth.user.value && (appearanceChanges.theme !== undefined || appearanceChanges.syncAcrossDevices !== undefined)) {
		await updatePreferences({ appearance: value.theme === 'system' ? { auto: true } : { auto: false, theme: value.theme } })
	}
	const originalSettings = await get()
	const originalCardBackground = committed.value.instanceCardIconBg
	let cardSaved = false
	const nextSettings: AppSettings = {
		...originalSettings, theme: value.theme, sync_theme_across_devices: value.syncAcrossDevices,
		advanced_rendering: value.advancedRendering, native_decorations: value.nativeDecorations,
	}
	try {
		await set(nextSettings)
		if (appearanceChanges.instanceCardIconBg !== undefined) {
			await theme.toggleInstanceCardIconBg(value.instanceCardIconBg)
			cardSaved = true
		}
		if (appearanceChanges.appearance !== undefined) await saveAppearance(value.appearance)
	} catch (cause) {
		try {
			await set(originalSettings)
			if (cardSaved) await theme.toggleInstanceCardIconBg(originalCardBackground)
		} catch (rollbackError) { console.error('恢复外观设置失败', rollbackError) }
		theme.instanceCardIconBg = value.instanceCardIconBg
		throw cause
	}
	if (isDarkTheme(value.theme)) theme.preferredDark = value.theme
	theme.preferred = value.theme
	theme.syncAcrossDevices = value.syncAcrossDevices
	theme.advancedRendering = value.advancedRendering
	appSettings.nativeDecorations = value.nativeDecorations
	try { localStorage.setItem('celestial_hue_value', String(value.appearance.hue)) }
	catch { /* The committed appearance document remains the source of truth. */ }
	theme.hueValue = value.appearance.hue
	committed.value = { theme: value.theme, syncAcrossDevices: value.syncAcrossDevices,
		advancedRendering: value.advancedRendering, nativeDecorations: value.nativeDecorations,
		instanceCardIconBg: value.instanceCardIconBg }
	removed.value = []
	await cleanupTemporary()
})
const themeOptions = computed(() => theme.options.filter((option) => option !== 'retro' || appSettings.devMode || current.value.theme === 'retro'))
const preferredDarkTheme = computed(() => isDarkTheme(current.value.theme) ? current.value.theme : theme.preferredDark)
// Apply transient state immediately, without writing the backend or local caches.
watch(() => current.value, (value) => {
	if (disposed) return
	theme.preview = value.theme
	theme.advancedRendering = value.advancedRendering
	theme.instanceCardIconBg = value.instanceCardIconBg
	appSettings.nativeDecorations = value.nativeDecorations
}, { deep: true, immediate: true })
watch([() => current.value.appearance, loaded], () => {
	if (!disposed && loaded.value) previewAppearance(current.value.appearance)
}, { deep: true, immediate: true })
const resolvedTheme = computed(() => current.value.theme === 'system' ? (theme.native === 'light' ? 'customlight' : preferredDarkTheme.value) : current.value.theme)
const freeColor = computed(() => resolvedTheme.value === 'customdark' || resolvedTheme.value === 'customlight')
const selectedMedia = computed(() => current.value.appearance.media.find((m) => m.id === current.value.appearance.currentId))
const { assets } = useAppearance()
const hueModes = Object.keys(hueModeLabels) as HueMode[]
const modeLabel = (mode: HueMode) => hueModeLabels[mode]
const { palette, loading: extracting, failed: extractionFailed, retry: retryPalette } = useBackgroundPalette(() => {
	const appearance = current.value.appearance
	return appearance.autoHue.enabled && appearance.enabled ? selectedMedia.value?.id : null
})
const extracted = computed(() => palette.value?.[current.value.appearance.autoHue.mode])
const usableMediaCount = computed(() => current.value.appearance.media.filter((m) => assets.value[m.id]).length)
watch(loaded, (ready) => {
	if (ready) current.value.appearance = cloneAppearance(config.value)
})
const intervalInput = computed<string | number | undefined>({
	get: () => Number.isFinite(current.value.appearance.intervalMinutes) ? current.value.appearance.intervalMinutes : undefined,
	set: (value) => { current.value.appearance.intervalMinutes = typeof value === 'number' ? value : Number.NaN },
})
const intervalValid = computed(() => Number.isInteger(current.value.appearance.intervalMinutes) && current.value.appearance.intervalMinutes >= 1 && current.value.appearance.intervalMinutes <= 1440)
async function cleanupTemporary() {
	const ids = [...temporary].filter((id) => !config.value.media.some((m) => m.id === id))
	try { await discardBackgrounds(ids); for (const id of ids) temporary.delete(id) }
	catch (cause) { console.warn('未使用背景副本清理失败', cause) }
	for (const item of config.value.media) temporary.delete(item.id)
}
async function resetSettings() {
	reset(); removed.value = []; error.value = ''
	await cleanupTemporary()
}
async function saveSettings() {
	if (!intervalValid.value) { error.value = '定时轮换间隔须为 1～1440 的整数分钟'; return }
	const parallaxAmount = current.value.appearance.parallax.amount
	if (!Number.isFinite(parallaxAmount) || parallaxAmount < 0 || parallaxAmount > 20) { error.value = '视差效果大小须为 0～20 像素'; return }
	error.value = ''
	try { await save() } catch (cause) { error.value = String(cause) }
}
async function addFiles(files: File[]) {
	if (importing.value || saving.value) return
	importing.value = true
	const errors: string[] = []
	try {
		for (const file of files) {
			try {
				const item = await importBackground(file)
				if (!config.value.media.some((m) => m.id === item.id)) temporary.add(item.id)
				if (disposed) { await cleanupTemporary(); return }
				if (!current.value.appearance.media.some((m) => m.id === item.id)) {
					const prior = removed.value.find((entry) => entry.item.id === item.id)?.item ?? config.value.media.find((entry) => entry.id === item.id)
					item.hue = current.value.appearance.hue
					current.value.appearance.media.push(prior ? { ...prior } : item)
					removed.value = removed.value.filter((entry) => entry.item.id !== item.id)
					current.value.appearance.currentId ??= item.id
				}
			} catch (cause) { errors.push(`${file.name}：${String(cause)}`) }
		}
	} finally { importing.value = false; if (!disposed) error.value = errors.join('\n') }
}
// The subpage renders against this page's draft; returning never unmounts its owner.
const EffectsPage = () => h('div', { class: 'flex min-h-0 flex-1 flex-col' }, [
	h(EffectsModal, {
		modelValue: current.value.appearance,
		'onUpdate:modelValue': (value: Appearance) => { current.value.appearance = value },
		theme: resolvedTheme.value,
		disabled: saving.value || importing.value || !loaded.value,
	}),
	error.value || loadError.value
		? h('p', { class: 'm-0 shrink-0 px-6 pb-3 text-red', role: 'alert' }, error.value || loadError.value)
		: null,
])
function openEffects() {
	settingsModal.openSubpage({
		header: '效果设置',
		width: '68rem',
		backLabel: '返回外观设置',
		content: EffectsPage,
	})
}
function remove(id: string) {
	const value = current.value.appearance
	const index = value.media.findIndex((m) => m.id === id)
	if (index < 0) return
	removed.value.push({ item: value.media[index], index, currentId: value.currentId })
	value.media.splice(index, 1)
	if (value.currentId === id) value.currentId = value.media[Math.min(index, value.media.length - 1)]?.id ?? null
}
function undoRemove() {
	const previous = removed.value.pop()
	if (!previous) return
	const value = current.value.appearance
	if (!value.media.some((m) => m.id === previous.item.id)) value.media.splice(previous.index, 0, previous.item)
	if (previous.currentId && value.media.some((m) => m.id === previous.currentId)) value.currentId = previous.currentId
}
onMounted(async () => {
	settingsModal.registerUnsavedChangesController({
		hasChanges: () => hasChanges.value || importing.value,
		getOriginal: () => saved.value, getModified: () => changes.value,
		isSaving: () => saving.value || importing.value,
		reset: () => { if (!importing.value) void resetSettings() }, save: saveSettings,
	})
	try { await ensureAppearanceLoaded() } catch (cause) { error.value = String(cause) }
})
onBeforeUnmount(() => {
	disposed = true
	previewAppearance(null)
	theme.preview = null
	theme.advancedRendering = committed.value.advancedRendering
	theme.instanceCardIconBg = committed.value.instanceCardIconBg
	appSettings.nativeDecorations = committed.value.nativeDecorations
	releaseRotation(); settingsModal.registerUnsavedChangesController(null)
	void cleanupTemporary()
})
provideAppearanceSettings({
	deferPersistence: true,
	theme: {
		current: computed(() => current.value.theme), options: themeOptions,
		system: computed(() => theme.native === 'light' ? 'customlight' : preferredDarkTheme.value),
		preferredDark: preferredDarkTheme, set: (v: ColorTheme) => { current.value.theme = v },
		syncAcrossDevices: { value: computed(() => current.value.syncAcrossDevices), set: (v: boolean) => { current.value.syncAcrossDevices = v } },
		syncDisabled: computed(() => !auth.user.value),
	},
	advancedRendering: { value: computed(() => current.value.advancedRendering), set: (v: boolean) => { current.value.advancedRendering = v } },
	nativeDecorations: os !== 'macos' ? { value: computed(() => current.value.nativeDecorations), set: (v: boolean) => { current.value.nativeDecorations = v } } : undefined,
	updatePreferences,
})
</script>

<template>
	<AppearanceSettingsLayout class="appearance-settings">
		<template #before-advanced>
			<section class="appearance-section">
				<h2>全局主题色</h2>
				<p>未启用背景图片或无法自动取色时，使用以下手动色相。</p>
				<label class="flex items-center gap-4"><input v-model.number="current.appearance.hue" aria-label="全局主题色色相" type="range" min="0" max="360" step="1" class="appearance-range appearance-hue-range" :disabled="!freeColor || !loaded || saving" /><output>{{ current.appearance.hue }}°</output></label>
				<div class="mt-5 flex flex-col gap-3">
					<div class="appearance-heading">
						<div>
							<span class="appearance-setting-title">从背景图片自动取色</span>
							<p id="auto-hue-description" class="m-0 text-sm text-secondary">切换或轮换背景时自动调整主题色，不覆盖手动色相。</p>
						</div>
						<Toggle v-model="current.appearance.autoHue.enabled" aria-label="从背景图片自动取色" aria-describedby="auto-hue-description" :disabled="!loaded || saving" />
					</div>
					<div class="appearance-heading">
						<div>
							<span id="hue-mode-label" class="appearance-setting-title">取色方式</span>
							<p id="hue-mode-description" class="m-0 text-sm text-secondary">也用于“效果设置 → 单图调整”中的一次性取色。</p>
						</div>
						<DropdownSelect
							v-model="current.appearance.autoHue.mode"
							:options="hueModes"
							:display-name="modeLabel"
							name="background-hue-mode"
							aria-labelledby="hue-mode-label"
							aria-describedby="hue-mode-description"
							:disabled="!loaded || saving"
							class="shrink-0"
						/>
					</div>
					<div v-if="current.appearance.autoHue.enabled" class="flex flex-wrap items-center gap-2 text-sm" role="status">
						<span class="appearance-setting-title">当前取色结果</span>
						<span v-if="!current.appearance.enabled" class="text-secondary">开启背景图片后生效。</span>
						<span v-else-if="!selectedMedia" class="text-secondary">请先选择背景图片。</span>
						<span v-else-if="!assets[selectedMedia.id]" class="text-secondary">当前图片不可用，请重新导入或选择其他图片。</span>
						<span v-else-if="extracting" class="text-secondary">正在取色…</span>
						<template v-else-if="extractionFailed">
							<span class="text-secondary">取色失败。</span>
							<Button type="quiet" :disabled="saving" @click="retryPalette()">重试</Button>
						</template>
						<template v-else-if="extracted">
							<span class="h-5 w-5 rounded-full" :style="{ backgroundColor: extracted.hex }" aria-hidden="true" />
							<output>{{ extracted.hex }} · {{ extracted.hue }}°</output>
						</template>
						<span v-else class="text-secondary">图片中没有足够鲜明的颜色。</span>
					</div>
					<p v-if="selectedMedia?.hueSource === 'custom'" class="m-0 text-sm text-secondary">这张图片使用自定义色相 {{ selectedMedia.hue }}°，不跟随全局主题色。</p>
					<p v-else-if="selectedMedia?.hueSource === 'fixed'" class="m-0 text-sm text-secondary">这张图片固定使用全局手动色相，不参与自动取色。</p>
					<p v-if="!freeColor" class="m-0 text-sm text-secondary">当前主题不支持自由配色。切换到自由配色主题后生效。</p>
				</div>
			</section>
			<section class="appearance-section">
				<div class="appearance-heading"><div><h2>背景图片</h2><p>管理启动器背景图片，选择立即预览；保存后保留，重置可还原。</p></div><Toggle v-model="current.appearance.enabled" aria-label="启用背景图片" :disabled="!loaded || saving" /></div>
				<p v-if="!current.appearance.enabled" class="text-sm text-secondary">背景图片尚未开启。选择图片后，开启背景图片后生效。</p>
				<BackgroundGrid :media="current.appearance.media" :selected="current.appearance.currentId" :busy="!loaded || importing || saving" @add="addFiles" @select="current.appearance.currentId = $event" @remove="remove" />
				<Button v-if="removed.length" type="quiet" class="mt-3" @click="undoRemove">撤销删除（{{ removed.length }}）</Button>
				<div class="mt-5 flex flex-col gap-3">
					<Checkbox v-model="current.appearance.rotate" label="定时随机轮换" label-class="appearance-setting-title" :disabled="usableMediaCount < 2 || !loaded || saving" />
					<p v-if="usableMediaCount < 2" class="m-0 text-sm text-secondary">至少添加两张可用图片后才能轮换。</p>
					<label class="flex items-center justify-between gap-4"><span class="appearance-setting-title">定时轮换间隔</span><span class="flex items-center gap-2"><Input v-model="intervalInput" wrapper-class="w-28" type="number" :min="1" :max="1440" :step="1" aria-label="定时轮换间隔（分钟）" :error="!intervalValid" :disabled="!current.appearance.rotate || !loaded || saving" />分钟</span></label>
					<div class="appearance-heading"><div><span class="appearance-setting-title">图片视差效果</span><p id="parallax-description" class="m-0 text-sm text-secondary">背景随鼠标轻移，系统开启“减少动态效果”时自动停用。</p></div><Toggle v-model="current.appearance.parallax.enabled" aria-label="图片视差效果" aria-describedby="parallax-description" :disabled="!loaded || saving" /></div>
					<div class="flex flex-col gap-2"><span class="appearance-setting-title">视差效果大小</span><Slider v-model="current.appearance.parallax.amount" size="small" :min="0" :max="20" :step="1" unit="px" aria-label="视差效果大小" :disabled="!loaded || saving" /></div>
				</div>
			</section>
			<section class="appearance-section appearance-section-continuation">
				<div class="appearance-heading"><div><h2>窗口透明效果</h2><p>使用 Windows 亚克力材质，可与背景图片同时开启。</p></div><Toggle v-model="current.appearance.window.enabled" aria-label="启用窗口透明效果" :disabled="os !== 'windows' || !loaded || saving" /></div>
				<p v-if="os !== 'windows'" class="text-sm text-secondary">第一阶段仅支持 Windows，当前平台使用普通窗口背景。</p>
				<p v-if="windowError" class="text-sm text-secondary">{{ windowError }}</p>
			</section>
			<div class="mt-5"><Button class="w-full" :disabled="!loaded || importing || saving" @click="openEffects">效果设置</Button></div>
			<p v-if="error || loadError" role="alert" class="appearance-error">{{ error || loadError }}</p>
			<section class="appearance-section"><div class="appearance-heading"><div><h2>实例卡片图标背景</h2><p>用实例图标的高度模糊版本作为主页的实例卡片背景。</p></div><Toggle v-model="current.instanceCardIconBg" aria-label="实例卡片图标背景" :disabled="saving" /></div></section>
		</template>
	</AppearanceSettingsLayout>
</template>

<style scoped>
.appearance-section { margin-top: 2rem; border-top: 1px solid var(--color-divider); padding-top: 1.5rem; }
.appearance-section-continuation { border-top: 0; }
.appearance-heading { display: flex; align-items: center; justify-content: space-between; gap: 1rem; }
h2 { margin: 0; }
p { margin-top: 0.25rem; }
.appearance-error { color: var(--color-red); white-space: pre-line; }
output { min-width: 3rem; font-variant-numeric: tabular-nums; }
</style>
