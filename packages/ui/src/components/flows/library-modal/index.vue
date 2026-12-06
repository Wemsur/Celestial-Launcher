<template>
	<MultiStageModal
		ref="modal"
		:stages="stages"
		:context="ctx"
		disable-progress
		@hide="handleHide"
	/>
</template>

<script setup lang="ts">
import { nextTick, useTemplateRef } from 'vue'
import type { ComponentExposed } from 'vue-component-type-helpers'

import type { LibraryFormat } from '../../../providers/library-management'
import MultiStageModal from '../../base/MultiStageModal.vue'
import {
	type AddLibraryContextValue,
	createAddLibraryContext,
	provideAddLibraryContext,
} from './add-library-context'
import { createAddLibraryStages, libraryDetailsStageId, libraryFormatStageId } from './stages'

const emit = defineEmits<{
	(e: 'hide'): void
	(e: 'added', path: string): void
}>()

const modal = useTemplateRef<ComponentExposed<typeof MultiStageModal>>('modal')
const ctx = createAddLibraryContext(() => modal.value?.setStage(libraryDetailsStageId))
provideAddLibraryContext(ctx)

const stages = createAddLibraryStages<AddLibraryContextValue>(ctx, {
	setStage: (id) => modal.value?.setStage(id),
	onAdded: async (path) => {
		ctx.submitting = false
		await nextTick()
		modal.value?.hide()
		emit('added', path)
	},
})

function handleHide() {
	ctx.reset()
	emit('hide')
}

function show(format?: LibraryFormat) {
	if (ctx.submitting) return
	ctx.reset()
	ctx.format = format ?? null
	modal.value?.setStage(libraryFormatStageId)
	modal.value?.show()
}

function hide() {
	modal.value?.hide()
}

defineExpose({ show, hide })
</script>
