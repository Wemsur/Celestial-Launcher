<script setup lang="ts">
import { ref } from 'vue'
import type { Appearance } from './model'
import { useBackgroundParallax } from './use-background-parallax'
const props = defineProps<{ config: Appearance; source?: string; windowActive: boolean; transition?: boolean; interactive?: boolean }>()
const viewport = ref<HTMLElement>()
const motion = ref<HTMLElement>()
useBackgroundParallax(viewport, motion, () => !!props.interactive && !!props.source && props.config.parallax.enabled, () => props.config.parallax.amount)
</script>

<template>
	<div ref="viewport" class="appearance-scene" aria-hidden="true">
		<div class="appearance-window-base" />
		<div v-if="windowActive" class="appearance-window-grain" />
		<div ref="motion" class="appearance-motion-layer">
			<div v-if="source" class="appearance-image-group">
				<Transition :name="transition ? 'appearance-crossfade' : undefined">
					<img :key="source" :src="source" class="appearance-image" alt="" />
				</Transition>
				<div v-if="config.image.noise > 0" class="appearance-image-grain" />
			</div>
		</div>
	</div>
</template>

<style scoped>
.appearance-scene { position: absolute; inset: 0; overflow: hidden; pointer-events: none; }
.appearance-window-base { position: absolute; inset: 0; background: var(--appearance-window-color, var(--appearance-raw-1, #1a1a1a)); opacity: var(--appearance-window-alpha, 1); }
.appearance-window-grain, .appearance-image-grain { position: absolute; inset: 0; background-image: url('../../../assets/appearance-noise.svg'); background-repeat: repeat; background-size: 128px; mix-blend-mode: overlay; }
.appearance-window-grain { opacity: var(--appearance-window-noise, 0); background-size: var(--appearance-window-noise-size, 128px); }
.appearance-motion-layer { position: absolute; inset: 0; transform-origin: center; }
.appearance-image-group { position: absolute; inset: 0; opacity: var(--appearance-image-alpha, 1); }
.appearance-image { position: absolute; width: 100%; height: 100%; object-fit: cover; object-position: center; filter: blur(var(--appearance-image-blur)) contrast(var(--appearance-image-contrast)) brightness(var(--appearance-image-brightness)); }
/* Extend by the blur kernel without stretching the content's aspect ratio. */
.appearance-image { inset: calc(var(--appearance-image-blur) * -3); width: calc(100% + var(--appearance-image-blur) * 6); height: calc(100% + var(--appearance-image-blur) * 6); }
.appearance-image-grain { opacity: var(--appearance-image-noise, 0); background-size: var(--appearance-noise-size, 128px); }
.appearance-crossfade-enter-active, .appearance-crossfade-leave-active { transition: opacity 1s ease; }
.appearance-crossfade-enter-from, .appearance-crossfade-leave-to { opacity: 0; }
@media (prefers-reduced-motion: reduce) { .appearance-crossfade-enter-active, .appearance-crossfade-leave-active { transition: none; } }
</style>
