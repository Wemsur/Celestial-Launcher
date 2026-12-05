<script setup lang="ts">
import { computed, onBeforeUnmount, ref, watch } from 'vue'
import { Button, Checkbox, NewModal } from '@modrinth/ui'
import BackgroundGrid from './BackgroundGrid.vue'
import EffectsPreview from './EffectsPreview.vue'
import { cloneAppearance, defaultAppearance, type Appearance } from './model'
import { pauseAppearanceRotation, useAppearance } from './store'
const props = defineProps<{ theme: string }>()
const emit = defineEmits<{ confirm: [config: Appearance]; preview: [config: Appearance | null] }>()
const open = ref(false)
const modal = ref<InstanceType<typeof NewModal>>()
const draft = ref(defaultAppearance())
const tab = ref<'global' | 'image'>('global')
const editingId = ref<string | null>(null)
const editing = computed(() => draft.value.media.find((m) => m.id === editingId.value))
const { windowError } = useAppearance()
const freeColor = computed(() => props.theme === 'customdark' || props.theme === 'customlight')
let release: (() => void) | undefined
function show(value: Appearance) {
	draft.value = cloneAppearance(value)
	editingId.value = value.currentId ?? value.media[0]?.id ?? null
	tab.value = 'global'
	release?.(); release = pauseAppearanceRotation()
	open.value = true
	modal.value?.show()
}
function closed() { open.value = false; release?.(); release = undefined }
watch([draft, open], () => emit('preview', open.value ? cloneAppearance(draft.value) : null), { deep: true, flush: 'sync' })
function confirm() { emit('confirm', cloneAppearance(draft.value)); modal.value?.hide() }
function switchTab(value: 'global' | 'image') {
	tab.value = value
	document.getElementById(`effects-${value}-tab`)?.focus()
}
function inherit(value: boolean) {
	if (!editing.value) return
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
	{ key: 'opacity', label: '不透明度', min: 0, max: 100, unit: '%' },
	{ key: 'noise', label: '额外颗粒', min: 0, max: 20, unit: '%' },
] as const
const surfaceFields = [
	{ key: 'chrome', label: '顶栏与侧栏不透明度' },
	{ key: 'page', label: '主视图底板不透明度' },
	{ key: 'controls', label: '控件不透明度' },
	{ key: 'tint', label: '控件着色程度' },
] as const
function displayedSurfaceValue(key: keyof Appearance['surfaces']): number {
	const value = draft.value.surfaces[key]
	// Presentation only: the persisted range stays at 0–100 for both controls.
	if (key === 'controls') return Math.round(5 + value * 0.95)
	if (key === 'tint') return Number((value * 0.3).toFixed(1))
	return value
}
onBeforeUnmount(closed)
defineExpose({ show })
</script>

<template>
	<NewModal ref="modal" header="效果设置" width="68rem" max-width="calc(100vw - 3rem)" :on-hide="closed" no-padding>
		<div class="effects-tabs" role="tablist" aria-label="效果设置范围">
			<button id="effects-global-tab" type="button" role="tab" :aria-selected="tab === 'global'" aria-controls="effects-global-panel" :class="{ selected: tab === 'global' }" @click="tab = 'global'" @keydown.right.prevent="switchTab('image')">全局调整</button>
			<button id="effects-image-tab" type="button" role="tab" :aria-selected="tab === 'image'" aria-controls="effects-image-panel" :class="{ selected: tab === 'image' }" @click="tab = 'image'" @keydown.left.prevent="switchTab('global')">单图调整</button>
		</div>
		<div class="effects-body">
			<div class="effects-parameters">
				<div v-if="tab === 'global'" id="effects-global-panel" role="tabpanel" aria-labelledby="effects-global-tab">
					<section>
						<div class="effects-heading"><h3>背景图片</h3><Button type="quiet" @click="draft.image = defaultAppearance().image">恢复默认</Button></div>
						<p v-if="!draft.enabled" class="effects-hint">尚未开启背景图片，开启后生效。</p>
						<p v-else-if="!draft.media.length" class="effects-hint">尚未添加图片，可先配置参数。</p>
						<p class="effects-hint">不透明度仅控制背景图片，不影响文字和控件。</p>
						<label v-for="field in imageFields" :key="field.key" class="effects-field">
							<span>{{ field.label }}<output>{{ Number(draft.image[field.key].toFixed(2)) }} {{ field.unit }}</output></span>
							<input v-model.number="draft.image[field.key]" type="range" class="appearance-range" :min="field.min" :max="field.max" :step="field.step" />
						</label>
					</section>
					<section>
						<div class="effects-heading"><h3>窗口透明效果</h3><Button type="quiet" @click="draft.window = { ...defaultAppearance().window, enabled: draft.window.enabled }">恢复默认</Button></div>
						<p v-if="!draft.window.enabled" class="effects-hint">尚未开启窗口透明效果，开启后生效。</p>
						<p v-if="windowError" class="effects-hint">{{ windowError }}</p>
						<p class="effects-hint">Windows 亚克力模糊由系统控制；额外颗粒为 0 不会消除系统自带纹理。</p>
						<label v-for="field in windowFields" :key="field.key" class="effects-field">
							<span>{{ field.label }}<output>{{ draft.window[field.key] }} {{ field.unit }}</output></span>
							<input v-model.number="draft.window[field.key]" type="range" class="appearance-range" :min="field.min" :max="field.max" step="1" />
						</label>
					</section>
					<section>
						<div class="effects-heading"><h3>控件效果</h3><Button type="quiet" @click="draft.surfaces = defaultAppearance().surfaces">恢复默认</Button></div>
						<p v-if="!draft.enabled && !draft.window.enabled" class="effects-hint">尚未开启背景或窗口透明效果，参数可提前编辑。</p>
						<p class="effects-hint">控件按各自层级保留不透明底线，不会让文字和图标一起变淡。</p>
						<label v-for="field in surfaceFields" :key="field.key" class="effects-field">
							<span>{{ field.label }}<output>{{ displayedSurfaceValue(field.key) }}%</output></span>
							<input v-model.number="draft.surfaces[field.key]" type="range" class="appearance-range" min="0" max="100" step="1" :aria-valuetext="`${displayedSurfaceValue(field.key)}%`" />
						</label>
					</section>
				</div>
				<div v-else id="effects-image-panel" role="tabpanel" aria-labelledby="effects-image-tab">
					<p class="effects-hint">选择要调整的图片，只改变编辑对象与预览，不更改当前背景。</p>
					<BackgroundGrid :media="draft.media" :selected="editingId" editing @select="editingId = $event" />
					<section v-if="editing">
						<div class="effects-heading"><h3>主题色 · {{ editing.name }}</h3><Button type="quiet" @click="inherit(true)">恢复继承</Button></div>
						<Checkbox :model-value="editing.inheritHue" label="使用全局主题色" @update:model-value="inherit" />
						<p v-if="!freeColor" class="effects-hint">当前主题不支持自由配色。切换到自由配色主题后生效。</p>
						<label class="effects-field"><span>图片主题色<output>{{ editing.inheritHue ? draft.hue : editing.hue }}°</output></span>
							<input v-model.number="editing.hue" type="range" class="appearance-range appearance-hue-range" min="0" max="360" step="1" :disabled="editing.inheritHue || !freeColor" />
						</label>
					</section>
					<p v-else class="effects-hint">请先在外观设置中添加图片。</p>
				</div>
			</div>
			<EffectsPreview class="effects-preview" :config="draft" :media-id="tab === 'image' ? editingId : draft.currentId" :theme="theme" />
		</div>
		<template #actions>
			<div class="flex justify-end gap-2"><Button type="outlined" @click="modal?.hide()">取消</Button><Button type="colored" color="brand" @click="confirm">确定</Button></div>
		</template>
	</NewModal>
</template>

<style scoped>
.effects-tabs { display: flex; gap: 0.5rem; padding: 1rem 1.5rem; border-bottom: 1px solid var(--color-divider); }
.effects-tabs button { border: 0; border-radius: 999px; padding: 0.5rem 1rem; color: var(--color-base); background: var(--surface-2); font: inherit; cursor: pointer; }
.effects-tabs button.selected { background: var(--color-button-bg-selected); color: var(--color-button-text-selected); }
.effects-body { display: grid; grid-template-columns: minmax(0, 1fr) minmax(0, 1fr); gap: 1.5rem; padding: 1.5rem; height: min(34rem, calc(100vh - 17rem)); }
.effects-parameters { min-height: 0; overflow-y: auto; padding-right: 0.75rem; }
.effects-preview { min-width: 0; }
section + section { border-top: 1px solid var(--color-divider); margin-top: 1.5rem; padding-top: 1rem; }
.effects-heading { display: flex; align-items: center; justify-content: space-between; gap: 0.5rem; }
h3 { font-size: 1rem; margin: 0.5rem 0; }
.effects-hint { font-size: 0.8rem; color: var(--color-secondary); margin: 0.5rem 0 1rem; }
.effects-field { display: flex; flex-direction: column; gap: 0.5rem; margin: 1rem 0; font-size: 0.875rem; }
.effects-field > span { display: flex; justify-content: space-between; gap: 0.5rem; }
output { color: var(--color-secondary); font-variant-numeric: tabular-nums; }
@media (max-width: 1050px) { .effects-body { grid-template-columns: 1fr; overflow-y: auto; } .effects-parameters { overflow: visible; } .effects-preview { max-width: 32rem; width: 100%; } }
</style>
