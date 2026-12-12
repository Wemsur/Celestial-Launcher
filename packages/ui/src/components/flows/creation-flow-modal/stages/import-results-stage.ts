import { markRaw } from 'vue'

import type { StageConfigInput } from '../../../base'
import ImportResultsStage from '../components/ImportResultsStage.vue'
import type { CreationFlowContextValue } from '../creation-flow-context'

export const stageConfig: StageConfigInput<CreationFlowContextValue> = {
	id: 'import-results',
	title: '实例导入进度与结果',
	stageContent: markRaw(ImportResultsStage),
	skip: (ctx) => !ctx.isImportMode.value,
	disableClose: (ctx) => ctx.importSubmitting.value || ctx.loading.value || ctx.importAdopting.value,
	beforeHide: (ctx) => !ctx.importSubmitting.value && !ctx.loading.value && !ctx.importAdopting.value,
	leftButtonConfig: (ctx) => ctx.importHasPendingJobs.value ? null : {
		label: '返回来源与选择',
		disabled: ctx.importSubmitting.value || ctx.loading.value || ctx.importAdopting.value,
		onClick: () => ctx.modal.value?.setStage('import-instance'),
	},
	rightButtonConfig: (ctx) => ({
		label: ctx.importHasPendingJobs.value ? '关闭（任务继续）' : '关闭',
		disabled: ctx.importSubmitting.value || ctx.loading.value || ctx.importAdopting.value,
		onClick: () => ctx.modal.value?.hide(),
	}),
	maxWidth: '600px',
}
