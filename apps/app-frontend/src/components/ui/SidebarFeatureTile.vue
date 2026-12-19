<script setup lang="ts">
import { KeyboardSensor, PointerSensor } from '@dnd-kit/vue'
import { useSortable } from '@dnd-kit/vue/sortable'
import { MinusIcon } from '@modrinth/assets'
import { computed, ref } from 'vue'

const props = defineProps<{
	featureKey: string
	index: number
	removeLabel: string
	disabled?: boolean
	suppressTooltip?: boolean
}>()
const emit = defineEmits<{ remove: [] }>()
const element = ref<HTMLElement | null>(null)
const handle = ref<HTMLElement | null>(null)
const { isDragging } = useSortable({
	id: computed(() => props.featureKey),
	index: computed(() => props.index),
	group: 'sidebar-features',
	element,
	handle,
	disabled: computed(() => !!props.disabled),
	sensors: [PointerSensor, KeyboardSensor],
})
</script>

<template>
	<div ref="element" class="apps-sortable-tile" :class="{ 'is-dragging': isDragging }">
		<button ref="handle" class="apps-sortable-handle" :disabled="disabled" type="button">
			<slot />
		</button>
		<button
			class="apps-remove"
			type="button"
			v-tooltip="suppressTooltip ? null : removeLabel"
			:disabled="disabled"
			:aria-label="removeLabel"
			:title="removeLabel"
			@click="emit('remove')"
		>
			<MinusIcon />
		</button>
	</div>
</template>

<style scoped>
.apps-sortable-tile { position: relative; border-radius: 0.5rem; min-width: 0; }
.apps-sortable-tile.is-dragging { opacity: 0.45; background: var(--color-button-bg); }
.apps-sortable-handle { display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 0.375rem; width: 100%; padding: 0.625rem 0.25rem; border: none; background: transparent; color: var(--color-primary); border-radius: 0.5rem; cursor: grab; touch-action: none; }
.apps-sortable-handle:active { cursor: grabbing; }
.apps-sortable-handle:focus-visible { outline: 2px solid var(--color-brand); outline-offset: 2px; }
.apps-remove { position: absolute; top: 0.125rem; right: 0.125rem; width: 1.125rem; height: 1.125rem; border-radius: 9999px; border: none; display: flex; align-items: center; justify-content: center; cursor: pointer; color: #fff; background: var(--color-red); padding: 0; }
.apps-remove svg { width: 0.75rem; height: 0.75rem; }
</style>
