<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { Button, Checkbox, Slider } from '@modrinth/ui'
import BackgroundGrid from './BackgroundGrid.vue'
import EffectsPreview from './EffectsPreview.vue'
import { defaultAppearance, type Appearance } from './model'
import { useAppearance } from './store'
const props = defineProps<{ theme: string; disabled?: boolean }>()
const draft = defineModel<Appearance>({ required: true })
const tab = ref<'global' | 'image'>('global')
const editingId = ref<string | null>(null)
const editing = computed(() => draft.value.media.find((m) => m.id === editingId.value))
const { windowError } = useAppearance()
const freeColor = computed(() => props.theme === 'customdark' || props.theme === 'customlight')
watch(
	[() => draft.value.media.map((m) => m.id), () => draft.value.currentId],
	() => {
		if (draft.value.media.some((m) => m.id === editingId.value)) return
		editingId.value = draft.value.media.find((m) => m.id === draft.value.currentId)?.id ?? draft.value.media[0]?.id ?? null
	},
	{ immediate: true },
)
function switchTab(value: 'global' | 'image') {
	if (props.disabled) return
	tab.value = value
	document.getElementById(`effects-${value}-tab`)?.focus()
}
function inherit(value: boolean) {
	if (props.disabled || !editing.value) return
	if (!value && !editing.value.customHueSet) {
		editing.value.hue = draft.value.hue
		editing.value.customHueSet = true
	}
	editing.value.inheritHue = value
}
const imageFields = [
	{ key: 'blur', label: '叠加模糊', min: 0, max: 64, step: 1, unit: 'px' },
	{ key: 'opacity', label: '叠加不透明度', min: 0, max: 100, step: 1, unit: '%' },
	{ key: 'contrast', label: '叠加媒体对比度', min: 50, max: 200, step: 1, unit: '%' },
	{ key: 'brightness', label: '叠加媒体亮度', min: 50, max: 200, step: 1, unit: '%' },
	{ key: 'noise', label: '叠加噪点', min: 0, max: 20, step: 1, unit: '%' },
	{ key: 'noiseScale', label: '叠加噪点缩放', min: 0.25, max: 4, step: 0.05, unit: '倍' },
] as const
const windowFields = [
	{ key: 'opacity', label: '不透明度', min: 0, max: 100, step: 1, unit: '%' },
	{ key: 'noise', label: '额外颗粒', min: 0, max: 20, step: 1, unit: '%' },
	{ key: 'noiseScale', label: '叠加噪点缩放', min: 0.25, max: 4, step: 0.05, unit: '倍' },
	{ key: 'tint', label: '叠加主题色浓度', min: 0, max: 50, step: 0.5, unit: '%' },
] as const
function displayedWindowValue(key: typeof windowFields[number]['key']): number {
	const value = draft.value.window[key]
	return key === 'tint' ? value / 2 : value
}
function setWindowValue(key: typeof windowFields[number]['key'], value: number) {
	if (props.disabled || !Number.isFinite(value)) return
	draft.value.window[key] = key === 'tint' ? value * 2 : value
}
const surfaceFields = [
	{ key: 'chrome', label: '顶栏与侧栏不透明度', min: 0, max: 100, step: 1, unit: '%' },
	{ key: 'page', label: '主视图底板不透明度', min: 0, max: 100, step: 1, unit: '%' },
	{ key: 'controls', label: '控件不透明度', min: 5, max: 100, step: 1, unit: '%' },
	{ key: 'tint', label: '控件着色程度', min: 0, max: 30, step: 0.3, unit: '%' },
] as const
function displayedSurfaceValue(key: keyof Appearance['surfaces']): number {
	const value = draft.value.surfaces[key]
	if (key === 'controls') return Math.round(5 + value * 0.95)
	if (key === 'tint') return Number((value * 0.3).toFixed(1))
	return value
}
function setSurfaceValue(key: keyof Appearance['surfaces'], value: number) {
	if (props.disabled || !Number.isFinite(value)) return
	const stored = key === 'controls' ? (value - 5) / 0.95 : key === 'tint' ? value / 0.3 : value
	draft.value.surfaces[key] = Math.max(0, Math.min(100, Math.round(stored)))
}
</script>

<template>
	<fieldset class="effects-editor" :disabled="disabled">
		<div class="effects-tabs" role="tablist" aria-label="效果设置范围">
			<button id="effects-global-tab" type="button" role="tab" :aria-selected="tab === 'global'" aria-controls="effects-global-panel" :class="{ selected: tab === 'global' }" @click="tab = 'global'" @keydown.right.prevent="switchTab('image')">全局调整</button>
			<button id="effects-image-tab" type="button" role="tab" :aria-selected="tab === 'image'" aria-controls="effects-image-panel" :class="{ selected: tab === 'image' }" @click="tab = 'image'" @keydown.left.prevent="switchTab('global')">单图调整</button>
		</div>
		<div class="effects-body">
			<div class="effects-parameters">
				<div v-if="tab === 'global'" id="effects-global-panel" role="tabpanel" aria-labelledby="effects-global-tab">
					<section>
						<div class="effects-heading"><h3>背景图片</h3><Button type="quiet" :disabled="disabled" @click="draft.image = defaultAppearance().image">恢复默认</Button></div>
						<p v-if="!draft.enabled" class="effects-hint">尚未开启背景图片，开启后生效。</p>
						<p v-else-if="!draft.media.length" class="effects-hint">尚未添加图片，可先配置参数。</p>
						<p class="effects-hint">不透明度仅控制背景图片，不影响文字和控件。</p>
						<div v-for="field in imageFields" :key="field.key" class="effects-field">
							<span>{{ field.label }}</span>
							<Slider
								v-model="draft.image[field.key]"
								size="small"
								:min="field.min"
								:max="field.max"
								:step="field.step"
								:unit="field.unit"
								:snap-points="field.key === 'contrast' || field.key === 'brightness' ? [100] : []"
								:snap-range="5"
								:aria-label="field.label"
								:disabled="disabled"
							/>
						</div>
					</section>
					<section>
						<div class="effects-heading"><h3>窗口透明效果</h3><Button type="quiet" :disabled="disabled" @click="draft.window = { ...defaultAppearance().window, enabled: draft.window.enabled }">恢复默认</Button></div>
						<p v-if="!draft.window.enabled" class="effects-hint">尚未开启窗口透明效果，开启后生效。</p>
						<p v-if="windowError" class="effects-hint">{{ windowError }}</p>
						<p class="effects-hint">Windows 亚克力模糊由系统控制；额外颗粒为 0 不会消除系统自带纹理。</p>
						<p v-if="!freeColor" class="effects-hint">叠加主题色仅在自由配色主题下生效，浓度可提前调整。</p>
						<div v-for="field in windowFields" :key="field.key" class="effects-field">
							<span>{{ field.label }}</span>
							<Slider :model-value="displayedWindowValue(field.key)" size="small" :min="field.min" :max="field.max" :step="field.step" :unit="field.unit" :aria-label="`窗口${field.label}`" :disabled="disabled" @update:model-value="setWindowValue(field.key, $event)" />
						</div>
					</section>
					<section>
						<div class="effects-heading"><h3>控件效果</h3><Button type="quiet" :disabled="disabled" @click="draft.surfaces = defaultAppearance().surfaces">恢复默认</Button></div>
						<p v-if="!draft.enabled && !draft.window.enabled" class="effects-hint">尚未开启背景或窗口透明效果，参数可提前编辑。</p>
						<p class="effects-hint">控件按各自层级保留不透明底线，不会让文字和图标一起变淡。</p>
						<div v-for="field in surfaceFields" :key="field.key" class="effects-field">
							<span>{{ field.label }}</span>
							<Slider :model-value="displayedSurfaceValue(field.key)" size="small" :min="field.min" :max="field.max" :step="field.step" :unit="field.unit" :aria-label="field.label" :disabled="disabled" @update:model-value="setSurfaceValue(field.key, $event)" />
						</div>
					</section>
				</div>
				<div v-else id="effects-image-panel" role="tabpanel" aria-labelledby="effects-image-tab">
					<p class="effects-hint">选择要调整的图片，只改变编辑对象与预览，不更改当前背景。</p>
					<BackgroundGrid :media="draft.media" :selected="editingId" editing @select="editingId = $event" />
					<section v-if="editing">
						<div class="effects-heading"><h3>主题色 · {{ editing.name }}</h3><Button type="quiet" :disabled="disabled" @click="inherit(true)">恢复继承</Button></div>
						<Checkbox :model-value="editing.inheritHue" :disabled="disabled" label="使用全局主题色" @update:model-value="inherit" />
						<p v-if="!freeColor" class="effects-hint">当前主题不支持自由配色。切换到自由配色主题后生效。</p>
						<label class="effects-field"><span>图片主题色<output>{{ editing.inheritHue ? draft.hue : editing.hue }}°</output></span>
							<input v-model.number="editing.hue" type="range" class="appearance-range appearance-hue-range" min="0" max="360" step="1" :disabled="disabled || editing.inheritHue || !freeColor" />
						</label>
					</section>
					<p v-else class="effects-hint">请先在外观设置中添加图片。</p>
				</div>
			</div>
			<EffectsPreview class="effects-preview" :config="draft" :media-id="tab === 'image' ? editingId : draft.currentId" :theme="theme" />
		</div>
	</fieldset>
</template>

<style scoped>
.effects-editor { display: flex; flex-direction: column; flex: 1; min-height: 0; min-width: 0; margin: 0; padding: 0; border: 0; }
.effects-tabs { display: flex; flex-shrink: 0; gap: 0.5rem; padding: 1rem 1.5rem; border-bottom: 1px solid var(--color-divider); }
.effects-tabs button { border: 0; border-radius: 999px; padding: 0.5rem 1rem; color: var(--color-base); background: var(--surface-2); font: inherit; cursor: pointer; }
.effects-tabs button.selected { background: var(--color-button-bg-selected); color: var(--color-button-text-selected); }
.effects-tabs button:disabled { cursor: default; opacity: 0.5; }
.effects-body { display: grid; flex: 1; min-height: 0; min-width: 0; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); grid-template-rows: minmax(0, 1fr); gap: 1.5rem; padding: 1.5rem; }
.effects-parameters { min-height: 0; min-width: 0; overflow-y: auto; padding-right: 0.75rem; }
.effects-preview { min-width: 0; }
section + section { border-top: 1px solid var(--color-divider); margin-top: 1.5rem; padding-top: 1rem; }
.effects-heading { display: flex; align-items: center; justify-content: space-between; gap: 0.5rem; }
h3 { font-size: 1rem; margin: 0.5rem 0; }
.effects-hint { font-size: 0.8rem; color: var(--color-secondary); margin: 0.5rem 0 1rem; }
.effects-field { display: flex; flex-direction: column; gap: 0.5rem; margin: 1rem 0; font-size: 0.875rem; }
.effects-field > span { display: flex; justify-content: space-between; gap: 0.5rem; }
output { color: var(--color-secondary); font-variant-numeric: tabular-nums; }
@media (max-width: 1050px) { .effects-body { grid-template-columns: 1fr; grid-template-rows: auto auto; align-content: start; overflow-y: auto; } .effects-parameters { overflow: visible; padding-right: 0; } .effects-preview { max-width: 32rem; width: 100%; } }
</style>
