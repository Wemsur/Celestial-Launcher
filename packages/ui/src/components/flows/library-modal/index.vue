<template>
	<MultiStageModal
		ref="modal"
		:stages="stages"
		:context="ctx"
		disable-progress
		@hide="handleHide"
		@after-hide="handleAfterHide"
	/>
</template>

<script setup lang="ts">
import { nextTick, useTemplateRef } from 'vue'
import type { ComponentExposed } from 'vue-component-type-helpers'

import { injectLibraryManagement, injectNotificationManager } from '../../../providers'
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

const libraryManagement = injectLibraryManagement()
const { handleError } = injectNotificationManager()
let pendingImportPath: string | null = null
const modal = useTemplateRef<ComponentExposed<typeof MultiStageModal>>('modal')
const ctx = createAddLibraryContext(() => modal.value?.setStage(libraryDetailsStageId))
provideAddLibraryContext(ctx)

const stages = createAddLibraryStages<AddLibraryContextValue>(ctx, {
	setStage: (id) => modal.value?.setStage(id),
	onImport: async (path) => {
		pendingImportPath = path
		ctx.submitting = false
		await nextTick()
		modal.value?.hide()
	},
	onAdded: async (path) => {
		ctx.submitting = false
		await nextTick()
		modal.value?.hide()
		emit('added', path)
	},
})

async function handleAfterHide() {
	const path = pendingImportPath
	pendingImportPath = null
	if (path) await libraryManagement.openModrinthImport(path).catch(handleError)
}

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
