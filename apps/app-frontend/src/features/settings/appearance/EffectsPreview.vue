<script setup lang="ts">
import { EyeIcon, EyeOffIcon } from '@modrinth/assets'
import { IconButton } from '@modrinth/ui'
import { computed, nextTick, onMounted, onBeforeUnmount, ref, watch, type CSSProperties } from 'vue'
import BackgroundScene from './BackgroundScene.vue'
import { effectVariables, effectiveHue, paletteVariables, usesAutoHue, type Appearance } from './model'
import { useBackgroundPalette } from './use-background-palette'
import { useAppearance } from './store'
const props = defineProps<{ config: Appearance; mediaId: string | null; theme: string }>()
const { assets } = useAppearance()
const palette = ref<HTMLElement>()
const viewport = ref<HTMLElement>()
const vars = ref<CSSProperties>({})
const scale = ref(0.4)
const showBackground = ref(true)
const source = computed(() => showBackground.value && props.mediaId ? assets.value[props.mediaId]?.original : undefined)
const freeColor = computed(() => props.theme === 'customlight' || props.theme === 'customdark')
const { palette: imagePalette } = useBackgroundPalette(() =>
	freeColor.value && source.value && usesAutoHue(props.config, props.mediaId) ? props.mediaId : null,
)
const hue = computed(() => freeColor.value
	? effectiveHue(props.config, props.mediaId, !!source.value, imagePalette.value)
	: props.config.hue,
)
const previewConfig = computed(() => ({
	...props.config,
	window: { ...props.config.window, tint: freeColor.value ? props.config.window.tint : 0 },
	surfaces: { ...props.config.surfaces, tint: freeColor.value ? props.config.surfaces.tint : 0 },
}))
const previewStyle = computed(() => ({
	...vars.value, ...effectVariables(previewConfig.value, true, true),
	'--brand-hue': String(hue.value),
}))
let observer: ResizeObserver | undefined
async function updatePalette() {
	await nextTick()
	if (palette.value) vars.value = paletteVariables(palette.value)
}
watch([() => props.theme, hue], updatePalette)
onMounted(() => {
	void updatePalette()
	observer = new ResizeObserver(([entry]) => { scale.value = entry.contentRect.width / 1000 })
	if (viewport.value) observer.observe(viewport.value)
})
onBeforeUnmount(() => observer?.disconnect())
</script>

<template>
	<div class="preview-column">
		<div class="mb-2 flex items-center justify-between gap-3">
			<p class="appearance-setting-title m-0">效果预览</p>
			<IconButton
				v-tooltip="'预览背景图片'"
				label="预览背景图片"
				type="quiet"
				size="sm"
				:aria-pressed="showBackground"
				@click="showBackground = !showBackground"
			>
				<EyeIcon v-if="showBackground" aria-hidden="true" />
				<EyeOffIcon v-else aria-hidden="true" />
			</IconButton>
		</div>
		<div ref="palette" class="preview-palette" :class="`${theme}-mode`" :style="{ '--brand-hue': String(hue) }" aria-hidden="true" />
		<div ref="viewport" class="preview-viewport" aria-hidden="true" inert>
			<div class="preview-window" :class="[`${theme}-mode`, { 'appearance-light': theme === 'customlight' }]" :style="{ transform: `scale(${scale})`, '--brand-hue': String(hue) }">
				<div class="preview-content appearance-preview-effects" :class="{ 'appearance-light': theme === 'customlight' }" :style="previewStyle">
					<div class="preview-desktop" />
					<BackgroundScene :config="config" :source="source" :window-active="true" />
					<div class="preview-title"><i /><i /><i /><span class="preview-line" /></div>
					<div class="preview-left"><i v-for="n in 5" :key="n" /><i class="preview-bottom" /></div>
					<div class="preview-chrome-corner" />
					<div class="preview-main">
						<div class="preview-tabs"><span /><span /><span /></div>
						<div class="preview-tools"><span /><span /><span /></div>
						<div class="preview-large-cards"><div v-for="n in 2" :key="n"><i /><span /><span /></div></div>
						<div v-for="n in 3" :key="n" class="preview-card-row"><i /><span /><span /><b /></div>
					</div>
					<div class="preview-right"><span class="preview-line" /><div v-for="n in 3" :key="n" class="preview-return"><i /><span /></div><div class="preview-account"><i /><span /></div></div>
				</div>
			</div>
		</div>
		<p class="text-xs text-secondary">静态示意；窗口材质为模拟效果，实际效果以 Windows 为准。</p>
		<p v-if="!config.enabled || !config.window.enabled" class="text-xs text-secondary">未开启的效果可提前调整；此处展示启用后效果示意，不改变真实开关。</p>
	</div>
</template>

<style scoped>
.preview-palette { position: absolute; width: 0; height: 0; overflow: hidden; pointer-events: none; }
.preview-viewport { width: 100%; aspect-ratio: 4/3; border-radius: 14px; overflow: hidden; border: 1px solid var(--color-divider); position: relative; }
.preview-window { position: absolute; top: 0; left: 0; width: 1000px; height: 750px; transform-origin: top left; }
.preview-content { width: 100%; height: 100%; position: relative; isolation: isolate; color: var(--color-base); }
.preview-desktop { position: absolute; inset: 0; background: radial-gradient(ellipse at 20% 30%, #749aa9, transparent 65%), radial-gradient(ellipse at 85% 75%, #a38974, #606879 80%); }
.preview-title, .preview-left, .preview-right, .preview-main { position: absolute; }
.preview-title { left: 0; right: 0; top: 0; height: 56px; display: flex; align-items: center; padding: 0 24px; gap: 12px; background: var(--appearance-chrome); }
.preview-title i { width: 12px; height: 12px; border-radius: 50%; background: var(--color-secondary); }
.preview-title .preview-line { margin-left: auto; width: 96px; }
.preview-line { display: block; height: 10px; border-radius: 5px; background: var(--color-secondary); opacity: 0.5; }
.preview-left { left: 0; top: 56px; bottom: 0; width: 72px; padding: 20px 16px; display: flex; flex-direction: column; gap: 24px; background: var(--appearance-chrome); }
.preview-left i { width: 40px; height: 40px; border-radius: 12px; background: var(--surface-4); }
.preview-left .preview-bottom { margin-top: auto; }
.preview-right { right: 0; top: 56px; bottom: 0; width: 220px; padding: 28px 16px; background: var(--appearance-chrome); }
.preview-return { display: flex; gap: 12px; align-items: center; margin-top: 18px; padding: 12px; background: var(--appearance-card); border-radius: 12px; }
.preview-return i, .preview-account i { width: 36px; height: 36px; border-radius: 8px; background: var(--surface-5); }
.preview-return span, .preview-account span { width: 70px; height: 9px; background: var(--color-base); opacity: 0.5; border-radius: 5px; }
.preview-account { position: absolute; bottom: 28px; display: flex; align-items: center; gap: 12px; }
.preview-chrome-corner { position: absolute; left: 72px; top: 56px; width: 18px; height: 18px; background: radial-gradient(circle at bottom right, transparent 18px, var(--appearance-chrome) 18px); }
.preview-main { left: 72px; right: 220px; top: 56px; bottom: 0; padding: 30px; background: var(--appearance-page); border-radius: 18px 0 0 0; }
.preview-tabs { display: flex; gap: 12px; width: fit-content; padding: 8px; background: var(--surface-3); border-radius: 40px; }
.preview-tabs span { width: 84px; height: 25px; border-radius: 20px; background: var(--surface-4); }
.preview-tabs span:first-child { background: var(--color-brand); }
.preview-tools { display: flex; gap: 14px; margin: 24px 0; }
.preview-tools span { height: 42px; border-radius: 12px; background: var(--surface-4); width: 95px; }
.preview-tools span:first-child { flex: 1; }
.preview-large-cards { display: flex; gap: 20px; margin-bottom: 24px; }
.preview-large-cards > div { flex: 1; padding: 18px; border-radius: 16px; background: var(--appearance-card); }
.preview-large-cards i { display: block; height: 90px; background: var(--surface-4); border-radius: 12px; margin-bottom: 18px; }
.preview-large-cards span { display: block; width: 75%; height: 10px; background: var(--color-base); opacity: 0.4; border-radius: 8px; margin-top: 12px; }
.preview-large-cards span:last-child { width: 45%; }
.preview-card-row { padding: 16px; display: flex; align-items: center; gap: 16px; border-radius: 14px; margin-top: 14px; background: var(--appearance-card); }
.preview-card-row i { width: 48px; height: 48px; border-radius: 10px; background: var(--surface-4); }
.preview-card-row span { height: 10px; width: 100px; background: var(--color-base); opacity: 0.4; border-radius: 6px; }
.preview-card-row span:nth-child(3) { width: 60px; }
.preview-card-row b { margin-left: auto; width: 50px; height: 30px; border-radius: 20px; background: var(--color-brand); }
</style>
