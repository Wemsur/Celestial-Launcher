import { DownloadIcon, LeftArrowIcon } from '@modrinth/assets'
import { markRaw } from 'vue'

import { commonMessages } from '#ui/utils/common-messages'

import type { StageConfigInput } from '../../../base'
import ImportInstanceStage from '../components/ImportInstanceStage.vue'
import { type CreationFlowContextValue, creationFlowMessages } from '../creation-flow-context'

function getSelectedCount(ctx: CreationFlowContextValue): number {
	return ctx.importSelectedCount.value
}

export const stageConfig: StageConfigInput<CreationFlowContextValue> = {
	id: 'import-instance',
	title: (ctx) => ctx.formatMessage(creationFlowMessages.importInstanceTitle),
	stageContent: markRaw(ImportInstanceStage),
	skip: (ctx) => !ctx.isImportMode.value,
	disableClose: (ctx) => ctx.loading.value || ctx.importSubmitting.value,
	beforeHide: (ctx) => !ctx.loading.value && !ctx.importSubmitting.value,
	leftButtonConfig: (ctx) => ({
		label: ctx.formatMessage(commonMessages.backButton),
		icon: LeftArrowIcon,
		disabled: ctx.loading.value || ctx.importSubmitting.value,
		onClick: () => {
			if (ctx.loading.value || ctx.importSubmitting.value) return
			ctx.isImportMode.value = false
			ctx.modal.value?.setStage('setup-type')
		},
	}),
	rightButtonConfig: (ctx) => {
		if (ctx.importLauncherType.value === 'Modrinth') {
			return {
				label: '查看全部实例预览',
				disabled: !ctx.importCanSubmit.value,
				onClick: () => ctx.modal.value?.setStage('import-preview'),
			}
		}
		const count = getSelectedCount(ctx)
		return {
			label:
				count > 0
					? ctx.formatMessage(creationFlowMessages.importInstancesButton, { count })
					: ctx.formatMessage(creationFlowMessages.importButton),
			icon: DownloadIcon,
			iconPosition: 'before' as const,
			color: 'brand' as const,
			disabled: !ctx.importCanSubmit.value || ctx.loading.value || ctx.finishDisabled.value,
			loading: ctx.loading.value,
			tooltip: ctx.finishDisabled.value ? ctx.finishDisabledTooltip.value : undefined,
			onClick: () => ctx.finish(),
		}
	},
	maxWidth: '560px',
}
