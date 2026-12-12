import { DownloadIcon, LeftArrowIcon } from '@modrinth/assets'
import { markRaw } from 'vue'

import type { StageConfigInput } from '../../../base'
import ImportPreviewStage from '../components/ImportPreviewStage.vue'
import type { CreationFlowContextValue } from '../creation-flow-context'

export const stageConfig: StageConfigInput<CreationFlowContextValue> = {
	id: 'import-preview',
	title: '全部实例预览',
	stageContent: markRaw(ImportPreviewStage),
	skip: (ctx) => !ctx.isImportMode.value || ctx.importLauncherType.value !== 'Modrinth',
	disableClose: (ctx) => ctx.loading.value || ctx.importSubmitting.value,
	leftButtonConfig: (ctx) => ({
		label: '返回确认来源',
		icon: LeftArrowIcon,
		disabled: ctx.loading.value || ctx.importSubmitting.value,
		onClick: () => ctx.modal.value?.setStage('import-instance'),
	}),
	rightButtonConfig: (ctx) => ({
		label: `全部原地接入（${ctx.importSelectedCount.value}）`,
		icon: DownloadIcon,
		color: 'brand' as const,
		disabled: !ctx.importCanSubmit.value || ctx.loading.value,
		onClick: () => ctx.finish(),
	}),
	maxWidth: '560px',
}
