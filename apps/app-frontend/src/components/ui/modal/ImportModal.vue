<script setup lang="ts">
import { Button, Checkbox, injectNotificationManager, NewModal as Modal } from '@modrinth/ui'
import { inject, ref } from 'vue'

import { set_dont_show_import_modal } from '@/platform/modrinth-import'

const showImportModal = inject<() => Promise<void>>('showImportModal')
const { handleError } = injectNotificationManager()
const modal = ref<InstanceType<typeof Modal> | null>(null)
const dontShowAgain = ref(false)
const saving = ref(false)
let openAfterHide = false

async function dismiss(proceed: boolean) {
	if (saving.value) return
	saving.value = true
	try {
		if (dontShowAgain.value) await set_dont_show_import_modal(true)
		openAfterHide = proceed
		saving.value = false
		modal.value?.hide()
	} catch (error) {
		handleError(error as Error)
	} finally {
		saving.value = false
	}
}

async function afterHide() {
	if (!openAfterHide) return
	openAfterHide = false
	await showImportModal?.().catch(handleError)
}

defineExpose({
	show: () => modal.value?.show(),
	hide: () => modal.value?.hide(),
})
</script>

<template>
	<Modal ref="modal" :disable-close="saving" :on-after-hide="afterHide">
		<template #title><span class="text-lg font-extrabold text-contrast">接入 Modrinth App 实例</span></template>
		<div class="flex max-w-[35rem] flex-col gap-4">
			<p class="m-0">检测到可能的 Modrinth App 来源。可打开共享导入流程，核对数据库和游戏数据位置，再预览全部实例并原地接入。</p>
			<p class="m-0 text-secondary">不会覆盖本启动器数据库，不导入账号、全局设置、背景图片或启动 hooks，不会移动来源文件或重启应用。请先关闭来源 Modrinth App 和游戏。</p>
			<Checkbox v-model="dontShowAgain" :disabled="saving" label="不再显示此提示" />
			<div class="flex justify-end gap-2">
				<Button :disabled="saving" @click="dismiss(false)">暂不导入</Button>
				<Button color="brand" :disabled="saving || !showImportModal" @click="dismiss(true)">确认来源并预览实例</Button>
			</div>
		</div>
	</Modal>
</template>
