<template>
	<div class="flex flex-col gap-4" aria-live="polite">
		<p v-if="ctx.importSubmitting.value" class="m-0 text-secondary">正在提交实例接入任务…</p>
		<p v-else-if="ctx.importHasPendingJobs.value" class="m-0 text-secondary">导入尚未确认完成。关闭此窗口不会取消后台任务，重新打开创建/导入窗口可继续查看。</p>
		<p v-else class="m-0 text-secondary">导入流程已结束，请查看每一项的实际结果。已成功提交的实例会保留，失败项不会覆盖现有实例。</p>
		<p v-for="source in ctx.importQueuedSources.value" :key="source" class="m-0 break-words text-secondary">等待前一来源完成：{{ source }}</p>
		<p v-for="(error, index) in ctx.importStartErrors.value" :key="index" role="alert" class="m-0 break-words text-red">任务提交失败：{{ error }}</p>
		<div v-for="job in ctx.importJobs.value" :key="job.jobId" class="flex flex-col gap-2 rounded-2xl bg-surface-3 p-3">
			<span class="font-semibold text-contrast">{{ job.displayName }}</span>
			<span class="break-all text-xs text-secondary">任务 {{ job.jobId }}</span>
			<p v-if="job.error" role="alert" class="m-0 break-words text-red">{{ job.error }}</p>
			<p v-if="!job.status" class="m-0 text-secondary">等待查询任务状态，尚未确认完成。</p>
			<template v-else>
				<span :class="job.status.failed.length || job.status.cancelled ? 'text-orange' : 'text-secondary'">{{ phaseLabel(job.status.phase) }} · {{ job.status.completed }} / {{ job.status.total }}</span>
				<span v-if="job.status.current" class="break-all text-sm text-secondary">当前：{{ job.status.current }}</span>
				<p v-if="job.status.cancelled" class="m-0 text-sm text-secondary">任务已取消，已完成的实例不会删除。</p>
				<div v-for="item in job.status.imported" :key="item.instanceId" class="flex flex-col text-sm">
					<span class="text-green">已原地接入：{{ item.name }}</span>
					<span class="break-all text-xs text-secondary">{{ item.path }}</span>
				</div>
				<p v-for="(item, index) in job.status.failed" :key="`${item.id}-${index}`" class="m-0 break-words text-sm text-red">{{ candidateName(item.id) }}：{{ item.message }}</p>
			</template>
		</div>
		<div v-if="ctx.importLegacyResults.value.length" class="flex flex-col gap-2 rounded-2xl bg-surface-3 p-3">
			<span class="font-semibold text-contrast">其它启动器</span>
			<p v-for="(result, index) in ctx.importLegacyResults.value" :key="index" class="m-0 break-words text-sm" :class="result.submitted ? 'text-secondary' : 'text-red'">{{ result.id }}：{{ result.submitted ? '已提交安装任务，请在任务列表查看最终结果。' : result.message }}</p>
		</div>
        <div v-if="canAdopt && adoptionCheck?.eligible" class="flex flex-col gap-3 rounded-2xl bg-surface-3 p-3">
            <span class="font-semibold text-contrast">可选：接管 Modrinth 游戏数据根</span>
            <p class="m-0 text-sm text-secondary">跳过不会影响已接入的实例。接管仅在重启后切换资源根，旧目录不会搬移或删除；Celestial 数据库仍独立保存。双方将共享 profiles 和 meta，任何一方修改都会影响另一方。已有资源会先验证再复用，不保证零下载。存在内容存储、任务或旧目录依赖时将拒绝接管。</p>
            <Checkbox v-model="confirmedAdoption" label="我已关闭 Modrinth App 和所有游戏，并理解共享目录的影响" />
            <Button :disabled="!confirmedAdoption || ctx.importAdopting.value || ctx.importAdoptionSaved.value" @click="ctx.adoptImportedDataRoot()">{{ ctx.importAdoptionSaved.value ? '已保存待接管路径，重启后生效' : '保存待重启接管（不搬迁）' }}</Button>
            <p v-if="ctx.importAdoptionError.value" role="alert" class="m-0 text-sm text-red">{{ ctx.importAdoptionError.value }}</p>
            <p class="m-0 text-xs text-secondary">可以直接完成并跳过；待接管状态可在应用目录设置中查看或取消。</p>
        </div>
		<p v-if="adoptionCheck && !adoptionCheck.eligible" class="m-0 break-words text-sm text-secondary">已保留当前游戏数据根，不提供直接接管：{{ adoptionCheck.message }}</p>
		<Button v-if="ctx.importJobs.value.some((job) => job.error)" @click="ctx.resumeImportPolling()">重试查询任务状态</Button>
		<Button v-if="ctx.importHasPendingJobs.value" :disabled="ctx.importSubmitting.value || ctx.importJobs.value.some((job) => job.cancelling)" @click="ctx.cancelImportJobs()">取消尚未完成的 Modrinth 导入任务</Button>
	</div>
</template>

<script setup lang="ts">
import { computed, onScopeDispose, ref, watch } from 'vue'

import { injectInstanceImport } from '../../../../providers/instance-import'

import Checkbox from '../../../base/Checkbox.vue'
import { Button } from '#ui/components/base/buttons'

import { injectCreationFlowContext } from '../creation-flow-context'

const ctx = injectCreationFlowContext()
const confirmedAdoption = ref(false)
const provider = injectInstanceImport()
const adoptionCheck = ref<{ eligible: boolean; message: string | null } | null>(null)
let inspection = 0
const canAdopt = computed(() => !ctx.importHasPendingJobs.value && ctx.importJobs.value.some((job) =>
    job.status?.done && !job.status.cancelled && job.status.imported.length > 0 && job.status.failed.length === 0))
watch(canAdopt, async (eligible) => {
	const current = ++inspection
	adoptionCheck.value = null
	if (!eligible) return
	const source = ctx.importLaunchers.value.find((source) => source.launcherType === 'Modrinth')
	if (!source) return
	try {
		const result = await provider.inspectGameDataDirectory(source.path)
		if (current === inspection) adoptionCheck.value = result
	} catch (error) {
		if (current === inspection) adoptionCheck.value = { eligible: false, message: error instanceof Error ? error.message : String(error) }
	}
}, { immediate: true })
onScopeDispose(() => { inspection++ })
const phases: Record<string, string> = {
	queued: '等待执行',
	inspecting: '核对来源',
	adopting: '原地接入',
	registering: '注册并激活版本库',
	publishing: '提交实例',
	completed: '导入完成',
	completed_with_errors: '导入结束（有失败项）',
	cancelled: '已取消',
}
function phaseLabel(phase: string) { return phases[phase] ?? `任务阶段：${phase}` }
function candidateName(id: string) {
	for (const source of ctx.importLaunchers.value) {
		const candidate = source.instances.find((instance) => instance.id === id)
		if (candidate) return candidate.name
	}
	return id
}
</script>
