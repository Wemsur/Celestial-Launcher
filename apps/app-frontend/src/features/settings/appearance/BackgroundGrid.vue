<script setup lang="ts">
import { TrashIcon } from '@modrinth/assets'
import { computed, ref } from 'vue'
import { useAppearance } from './store'
import type { BackgroundMedia } from './model'
const props = defineProps<{ media: BackgroundMedia[]; selected: string | null; editing?: boolean; busy?: boolean }>()
const emit = defineEmits<{ select: [id: string]; remove: [id: string]; add: [files: File[]] }>()
const { assets } = useAppearance()
const input = ref<HTMLInputElement>()
const dragging = ref(false)
const failed = ref(new Set<string>())
const missing = computed(() => new Set(props.media.filter((m) => !assets.value[m.id] || failed.value.has(m.id)).map((m) => m.id)))
function filesChanged(event: Event) {
	const target = event.target as HTMLInputElement
	emit('add', Array.from(target.files ?? [])); target.value = ''
}
function drop(event: DragEvent) {
	dragging.value = false
	if (!props.busy) emit('add', Array.from(event.dataTransfer?.files ?? []))
}
function markFailed(id: string) { failed.value = new Set([...failed.value, id]) }
</script>

<template>
	<div class="appearance-media-grid" :class="{ 'appearance-media-grid-editing': editing }" role="group" :aria-label="editing ? '选择要调整的图片' : '背景图片'">
		<div v-for="item in media" :key="item.id" class="background-tile" :class="{ selected: selected === item.id }">
			<img v-if="!missing.has(item.id)" :src="assets[item.id]?.thumbnail" alt="" loading="lazy" @error="markFailed(item.id)" />
			<span v-else class="background-missing">图片不可用<br />{{ item.name }}</span>
			<button v-if="editing" class="background-edit-target" type="button" :aria-label="`调整 ${item.name}`" :aria-pressed="selected === item.id" @click="emit('select', item.id)">
				<span>{{ selected === item.id ? '正在编辑' : item.name }}</span>
			</button>
			<div v-else class="background-actions">
				<button class="background-use" type="button" :disabled="busy || selected === item.id || missing.has(item.id)" :aria-label="`${selected === item.id ? '使用中' : '使用'}：${item.name}`" @click="emit('select', item.id)">{{ selected === item.id ? '使用中' : '使用' }}</button>
				<button class="background-delete" type="button" :disabled="busy" :aria-label="`删除 ${item.name}`" v-tooltip="'删除图片'" @click="emit('remove', item.id)"><TrashIcon /></button>
			</div>
		</div>
		<button v-if="!editing" class="background-tile background-add" type="button" :class="{ dragging }" :disabled="busy" @click="input?.click()" @dragover.prevent="dragging = true" @dragleave.prevent="dragging = false" @drop.prevent="drop">
			<span>{{ busy ? '正在添加图片…' : dragging ? '松开以添加图片' : '拖放图片或点击以添加图片' }}</span>
			<small>JPG、PNG、WebP</small>
		</button>
	</div>
	<input v-if="!editing" ref="input" type="file" accept="image/jpeg,image/png,image/webp" multiple hidden @change="filesChanged" />
</template>

<style scoped>
.appearance-media-grid-editing { grid-template-columns: repeat(auto-fill, minmax(min(7rem, 100%), 1fr)); gap: 0.75rem; }
.appearance-media-grid-editing .background-edit-target { padding: 0.35rem; }
.appearance-media-grid-editing .background-edit-target span { padding: 0.15rem 0.4rem; font-size: 0.7rem; }
.background-tile { position: relative; aspect-ratio: 16/9; min-width: 0; overflow: hidden; border-radius: var(--radius-md); border: 1px solid var(--color-divider); background: var(--surface-2); outline: 2px solid transparent; outline-offset: 2px; }
.background-tile.selected { outline-color: var(--color-brand); }
.background-tile > img { width: 100%; height: 100%; object-fit: cover; }
.background-missing { display: flex; height: 100%; align-items: center; justify-content: center; text-align: center; font-size: 0.8rem; padding: 0.5rem; overflow: hidden; }
.background-actions { position: absolute; inset: 0; display: flex; align-items: center; justify-content: center; background: #0007; opacity: 0; transition: opacity 120ms; }
.background-tile:hover .background-actions, .background-tile:focus-within .background-actions { opacity: 1; }
.background-use { border: 0; border-radius: 999px; padding: 0.45rem 1.25rem; background: var(--color-brand); color: var(--color-accent-contrast); font: inherit; cursor: pointer; }
.background-use:disabled { background: #666; color: #ddd; cursor: default; }
.background-delete { position: absolute; right: 0.5rem; top: 0.5rem; width: 1.8rem; height: 1.8rem; border: 0; border-radius: 50%; background: #242424cc; color: white; display: grid; place-items: center; cursor: pointer; }
.background-delete svg { width: 1rem; height: 1rem; }
.background-add { cursor: pointer; border-style: dashed; color: var(--color-base); display: flex; flex-direction: column; align-items: center; justify-content: center; gap: 0.5rem; padding: 1rem; font: inherit; font-size: 0.85rem; }
.background-add small { color: var(--color-secondary); }
.background-add:hover, .background-add.dragging { border-color: var(--color-brand); background: var(--surface-3); }
.background-edit-target { position: absolute; inset: 0; border: 0; cursor: pointer; background: transparent; color: white; display: flex; align-items: flex-end; padding: 0.6rem; text-align: left; }
.background-edit-target span { max-width: 100%; overflow: hidden; text-overflow: ellipsis; white-space: nowrap; border-radius: 999px; padding: 0.2rem 0.6rem; background: #0009; font-size: 0.75rem; }
button:focus-visible { outline: 2px solid var(--color-brand); outline-offset: -3px; }
</style>
