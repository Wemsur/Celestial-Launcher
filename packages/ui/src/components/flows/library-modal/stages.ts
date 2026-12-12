import { LeftArrowIcon } from '@modrinth/assets'
import { markRaw } from 'vue'

import { injectNotificationManager } from '../../../providers'
import type { StageConfigInput } from '../../base'
import AddLibraryDetailsStage from './AddLibraryDetailsStage.vue'
import AddLibraryFormatStage from './AddLibraryFormatStage.vue'
import type { AddLibraryContextValue } from './add-library-context'

export const libraryFormatStageId = 'library-format'
export const libraryDetailsStageId = 'library-details'

export function createAddLibraryStages<T>(
	ctx: AddLibraryContextValue,
	options: {
		setStage: (id: string) => void
		back?: () => void
		onAdded: (path: string) => void | Promise<void>
		onImport: (path: string) => void | Promise<void>
		skip?: () => boolean
	},
): StageConfigInput<T>[] {
	const { handleError } = injectNotificationManager()

	async function submit() {
		if (!ctx.canSubmit) return
		ctx.submitting = true
		try {
			const path = await ctx.addLibrary()
			await options.onAdded(path)
		} catch (error) {
			handleError(error as Error)
		} finally {
			ctx.submitting = false
		}
	}

	return [
		{
			id: libraryFormatStageId,
			title: () => ctx.formatMessage(ctx.messages.chooseFormatTitle),
			stageContent: markRaw(AddLibraryFormatStage),
			skip: options.skip,
			disableClose: () => ctx.submitting,
			beforeHide: () => !ctx.submitting,
			leftButtonConfig: () => options.back ? {
				label: ctx.formatMessage(ctx.messages.back),
				icon: LeftArrowIcon,
				disabled: ctx.submitting,
				onClick: () => { if (!ctx.submitting) options.back?.() },
			} : null,
			rightButtonConfig: null,
			maxWidth: '560px',
		},
		{
			id: libraryDetailsStageId,
			title: () => ctx.formatMessage(ctx.messages.detailsTitle),
			stageContent: markRaw(AddLibraryDetailsStage),
			skip: options.skip,
			disableClose: () => ctx.submitting,
			beforeHide: () => !ctx.submitting,
			leftButtonConfig: () => ({
				label: ctx.formatMessage(ctx.messages.back),
				icon: LeftArrowIcon,
				disabled: ctx.submitting,
				onClick: () => { if (!ctx.submitting) options.setStage(libraryFormatStageId) },
			}),
			rightButtonConfig: () => ({
				label: ctx.inspection?.kind === 'modrinth_data' ? '确认来源并预览全部实例' : ctx.formatMessage(ctx.messages.addButton),
				color: 'brand',
				disabled: ctx.inspection?.kind === 'modrinth_data' ? ctx.submitting || ctx.inspecting : !ctx.canSubmit,
				loading: ctx.submitting,
				onClick: () => {
					if (ctx.inspection?.kind === 'modrinth_data' && !ctx.submitting && !ctx.inspecting) {
						void Promise.resolve(options.onImport(ctx.inspection.canonicalPath ?? ctx.path.trim())).catch(handleError)
					} else {
						void submit()
					}
				},
			}),
			maxWidth: '560px',
		},
	]
}
