<template>
	<div class="flex flex-col gap-4">
		<div class="flex flex-col gap-1 rounded-2xl bg-surface-3 p-3 text-sm text-secondary">
			<span>支持 Modrinth App、Prism Launcher、MultiMC、CurseForge、ATLauncher 和 GDLauncher。</span>
			<span>PCL、HMCL、Baka XL 等 .minecraft 格式请返回选择“创建或导入版本库”。</span>
		</div>

		<div class="flex flex-col gap-3 rounded-2xl border border-solid border-surface-4 p-3">
			<span class="font-semibold text-contrast">添加导入来源</span>
			<Combobox v-model="launcherType" :options="launcherOptions" placeholder="选择启动器类型" />
			<template v-if="launcherType === 'Modrinth'">
				<label for="modrinth-import-database" class="text-sm font-semibold">源数据库文件或其所在目录</label>
				<Input id="modrinth-import-database" v-model="ctx.importDatabasePath.value" placeholder="app.db 或数据库所在目录" wrapper-class="w-full" />
				<div class="flex flex-wrap gap-2">
					<Button @click="pickDatabase">选择数据库文件</Button>
					<Button :disabled="ctx.importInspecting.value" @click="discoverSource">读取数据库中的数据根</Button>
					<Button @click="pickDatabaseDirectory">选择数据库目录</Button>
				</div>
				<label for="modrinth-import-data" class="text-sm font-semibold">游戏数据根目录（包含 profiles 文件夹）</label>
				<Input id="modrinth-import-data" v-model="ctx.importDataPath.value" placeholder="Modrinth App 游戏 data 根目录" wrapper-class="w-full">
					<template #right><IconButton label="选择游戏数据根目录" @click="pickDataDirectory"><FolderSearchIcon /></IconButton></template>
				</Input>
				<p v-if="discoveryMessage" class="m-0 text-sm text-secondary">{{ discoveryMessage }}</p>
				<p class="m-0 text-sm text-secondary">数据库与游戏数据可以位于不同位置。先读取数据库中的路径候选，确认下方游戏数据根后再预览。接入只新增兼容的 instance.json，不移动、重命名或复制 profiles，不迁移账号、全局设置或 hooks。</p>
				<Checkbox v-model="ctx.importSourceClosed.value" label="我已关闭所有待导入来源的 Modrinth App 和游戏" />
				<Button :disabled="ctx.importInspecting.value || !ctx.importSourceClosed.value || !ctx.importDatabasePath.value.trim() || !ctx.importDataPath.value.trim()" @click="inspectSource">
					{{ ctx.importInspecting.value ? '正在检查来源…' : '确认路径并预览全部实例' }}
				</Button>
			</template>
			<template v-else>
				<Input v-model="newLauncherPath" placeholder="启动器根目录" wrapper-class="w-full">
					<template #right><IconButton label="选择启动器目录" @click="pickLegacyDirectory"><FolderSearchIcon /></IconButton></template>
				</Input>
				<Button :disabled="ctx.importInspecting.value || !newLauncherPath.trim() || !launcherType" @click="addLegacySource">检测实例</Button>
			</template>
			<p v-if="sourceError" role="alert" class="m-0 break-words text-sm text-red">{{ sourceError }}</p>
		</div>

		<template v-if="launcherType !== 'Modrinth'">
		<div class="flex items-center justify-between">
			<span class="font-semibold text-contrast">启动器实例</span>
			<Button type="quiet" size="xs" :disabled="ctx.importSelectedCount.value === 0" @click="clearAll">清除选择</Button>
		</div>
		<p v-if="detecting" class="m-0 text-sm text-secondary">正在检测其它启动器的已知默认位置…</p>
		<Input v-if="ctx.importLaunchers.value.length" v-model="ctx.importSearchQuery.value" :icon="SearchIcon" placeholder="搜索实例名称" />
		<div v-for="source in visibleLaunchers" :key="source.sourceId" class="overflow-clip rounded-[20px] border border-solid border-surface-4">
			<div class="flex items-center gap-3 bg-surface-3 p-3">
				<button class="flex cursor-pointer items-center border-none bg-transparent p-0" :aria-expanded="expandedLaunchers.has(source.sourceId)" :aria-label="`展开或收起 ${source.displayName}`" @click="toggleExpanded(source.sourceId)">
					<ChevronRightIcon class="size-5 text-secondary transition-transform" :class="{ 'rotate-90': expandedLaunchers.has(source.sourceId) }" />
				</button>
				<Checkbox :model-value="checkState(source)" :indeterminate="indeterminate(source)" :disabled="!selectable(source).length" :label="source.displayName" @update:model-value="toggleAll(source, $event)" />
			</div>
			<Collapsible :collapsed="!expandedLaunchers.has(source.sourceId)">
				<div class="flex flex-col">
					<div class="break-all bg-surface-2 px-3 py-2 text-xs text-secondary">
						<div>来源：{{ source.path }}</div>
						<div v-if="source.databasePath">数据库：{{ source.databasePath }} · {{ source.schema }}</div>
					</div>
					<p v-if="!source.instances.length" class="m-0 p-3 text-sm text-secondary">此来源没有实例记录。</p>
					<div v-for="(instance, i) in filteredInstances(source)" :key="instance.id" class="flex gap-3 border-0 border-t border-solid border-surface-4 p-3 pl-11" :class="i % 2 === 0 ? 'bg-surface-2' : 'bg-surface-1.5'">
						<Checkbox :model-value="selected(source.sourceId, instance.id)" :disabled="!instance.importable" :label="instance.name" @update:model-value="toggleInstance(source.sourceId, instance.id, $event)" />
						<div class="flex min-w-0 flex-1 flex-col gap-1 text-xs text-secondary">
							<span v-if="instance.gameVersion">{{ instance.gameVersion }} · {{ instance.loader ?? '未知加载器' }} {{ instance.loaderVersion ?? '' }}</span>
							<span v-for="issue in instance.issues" :key="issue" :class="{ 'text-red': !instance.importable }">{{ issue }}</span>
						</div>
					</div>
				</div>
			</Collapsible>
		</div>

		</template>
	</div>
</template>

<script setup lang="ts">
import { ChevronRightIcon, FolderSearchIcon, SearchIcon } from '@modrinth/assets'
import { computed, onMounted, onUnmounted, ref, watch } from 'vue'

import { Button, IconButton } from '#ui/components/base/buttons'

import { injectInstanceImport } from '../../../../providers'
import type { ImportableInstance, ImportableLauncher, LegacyLauncherType } from '../../../../providers/instance-import'
import Checkbox from '../../../base/Checkbox.vue'
import Collapsible from '../../../base/Collapsible.vue'
import Combobox from '../../../base/Combobox.vue'
import Input from '../../../base/inputs/Input.vue'
import { injectCreationFlowContext } from '../creation-flow-context'

const ctx = injectCreationFlowContext()
const provider = injectInstanceImport()
const launcherType = ctx.importLauncherType
const launcherOptions = [
	{ value: 'Modrinth', label: 'Modrinth App' },
	{ value: 'PrismLauncher', label: 'Prism Launcher' },
	{ value: 'MultiMC', label: 'MultiMC' },
	{ value: 'Curseforge', label: 'CurseForge' },
	{ value: 'ATLauncher', label: 'ATLauncher' },
	{ value: 'GDLauncher', label: 'GDLauncher' },
]
const newLauncherPath = ref('')
const sourceError = ref<string | null>(null)
const discoveryMessage = ref<string | null>(null)
const detecting = ref(false)
const expandedLaunchers = ref(new Set(ctx.importLaunchers.value.map((source) => source.sourceId)))
let expandedBeforeSearch: Set<string> | null = null
let requestId = 0
let alive = true

function errorText(error: unknown) {
	return error instanceof Error ? error.message : String(error)
}


function upsertSource(source: ImportableLauncher) {
	ctx.importLaunchers.value = [...ctx.importLaunchers.value.filter((item) => item.sourceId !== source.sourceId), source]
	const available = new Set(source.instances.filter((instance) => instance.importable).map((instance) => instance.id))
	ctx.importSelectedInstances.value[source.sourceId] = new Set([...(ctx.importSelectedInstances.value[source.sourceId] ?? [])].filter((id) => available.has(id)))
	expandedLaunchers.value = new Set([...expandedLaunchers.value, source.sourceId])
}

onMounted(async () => {
	if (launcherType.value === 'Modrinth' && !ctx.importLaunchers.value.some((source) => source.launcherType === 'Modrinth')
		&& !ctx.importDataPath.value.trim()) void discoverSource()
	if (ctx.importLaunchers.value.some((source) => source.launcherType !== 'Modrinth')) return
	detecting.value = true
	try {
		const detected = await provider.getDetectedLaunchers()
		if (alive) {
			for (const source of detected) {
				if (!ctx.importLaunchers.value.some((item) => item.sourceId === source.sourceId)) upsertSource(source)
			}
		}
	} catch (error) {
		if (alive) sourceError.value = `自动检测失败，仍可手动添加来源：${errorText(error)}`
	} finally {
		if (alive) detecting.value = false
	}
})

onUnmounted(() => {
	alive = false
	requestId++
	ctx.importInspecting.value = false
})

watch([ctx.importDatabasePath, ctx.importDataPath], () => {
	requestId++
	ctx.importInspecting.value = false
	ctx.importSourceClosed.value = false
	ctx.importLaunchers.value = ctx.importLaunchers.value.filter((source) => source.launcherType !== 'Modrinth')
	discoveryMessage.value = null
	sourceError.value = null
}, { flush: 'sync' })
watch([launcherType, newLauncherPath], () => {
	requestId++
	ctx.importInspecting.value = false
	sourceError.value = null
}, { flush: 'sync' })

async function inspectSource() {
	if (ctx.importInspecting.value || !ctx.importSourceClosed.value) return
	const current = ++requestId
	ctx.importInspecting.value = true
	sourceError.value = null
	try {
		const preview = await provider.inspectModrinthSource(ctx.importDatabasePath.value.trim(), ctx.importDataPath.value.trim())
		if (!alive || current !== requestId) return
		ctx.importLaunchers.value = ctx.importLaunchers.value.filter((source) => source.launcherType !== 'Modrinth')
		upsertSource({ sourceId: preview.sourceId, launcherType: 'Modrinth', displayName: 'Modrinth App', path: preview.dataPath, databasePath: preview.databasePath, schema: preview.schema, instances: preview.instances })
		ctx.modal.value?.setStage('import-preview')
	} catch (error) {
		if (alive && current === requestId) sourceError.value = `无法读取来源，请检查路径、数据库布局以及来源程序是否已关闭：${errorText(error)}`
	} finally {
		if (alive && current === requestId) ctx.importInspecting.value = false
	}
}

async function addLegacySource() {
	const type = launcherType.value
	const path = newLauncherPath.value.trim()
	if (!type || type === 'Modrinth' || !path || ctx.importInspecting.value) return
	const current = ++requestId
	ctx.importInspecting.value = true
	sourceError.value = null
	try {
		const instances = await provider.getImportableInstances(type as LegacyLauncherType, path)
		if (!alive || current !== requestId) return
		if (!instances.length) throw new Error('所选类型和目录中没有可导入的实例。')
		upsertSource({ sourceId: JSON.stringify([type, path]), launcherType: type, displayName: launcherOptions.find((option) => option.value === type)?.label ?? type, path, instances })
	} catch (error) {
		if (alive && current === requestId) sourceError.value = errorText(error)
	} finally {
		if (alive && current === requestId) ctx.importInspecting.value = false
	}
}

async function discoverSource() {
	if (ctx.importInspecting.value) return
	const current = ++requestId
	ctx.importInspecting.value = true
	sourceError.value = null
	try {
		const discovery = await provider.discoverModrinthSource(ctx.importDatabasePath.value.trim() || undefined)
		if (!alive || current !== requestId) return
		if (discovery.databasePath) ctx.importDatabasePath.value = discovery.databasePath
		if (discovery.dataPath) ctx.importDataPath.value = discovery.dataPath
		discoveryMessage.value = discovery.message
	} catch (error) {
		if (alive && current === requestId) sourceError.value = errorText(error)
	} finally {
		if (alive && current === requestId) ctx.importInspecting.value = false
	}
}

async function pickDatabase() {
	try {
		const path = await provider.selectDatabase()
		if (alive && path) { ctx.importDatabasePath.value = path; await discoverSource() }
	} catch (error) { sourceError.value = errorText(error) }
}
async function pickDatabaseDirectory() {
	try {
		const path = await provider.selectDirectory()
		if (alive && path) { ctx.importDatabasePath.value = path; await discoverSource() }
	} catch (error) { sourceError.value = errorText(error) }
}
async function pickDataDirectory() {
	try {
		const path = await provider.selectDirectory()
		if (alive && path) ctx.importDataPath.value = path
	} catch (error) { sourceError.value = errorText(error) }
}
async function pickLegacyDirectory() {
	try {
		const path = await provider.selectDirectory()
		if (alive && path) newLauncherPath.value = path
	} catch (error) { sourceError.value = errorText(error) }
}

function filteredInstances(source: ImportableLauncher): ImportableInstance[] {
	const query = ctx.importSearchQuery.value.toLowerCase().trim()
	return query ? source.instances.filter((instance) => instance.name.toLowerCase().includes(query)) : source.instances
}
const visibleLaunchers = computed(() => ctx.importLaunchers.value.filter((source) => source.launcherType !== 'Modrinth' && filteredInstances(source).length > 0))
function selectable(source: ImportableLauncher) { return filteredInstances(source).filter((instance) => instance.importable) }
function selected(sourceId: string, id: string) { return ctx.importSelectedInstances.value[sourceId]?.has(id) ?? false }
function toggleInstance(sourceId: string, id: string, value: boolean) {
	const next = new Set(ctx.importSelectedInstances.value[sourceId] ?? [])
	if (value) next.add(id)
	else next.delete(id)
	ctx.importSelectedInstances.value = { ...ctx.importSelectedInstances.value, [sourceId]: next }
}
function checkState(source: ImportableLauncher) {
	const instances = selectable(source)
	return instances.length > 0 && instances.every((instance) => selected(source.sourceId, instance.id))
}
function indeterminate(source: ImportableLauncher) {
	const instances = selectable(source)
	const count = instances.filter((instance) => selected(source.sourceId, instance.id)).length
	return count > 0 && count < instances.length
}
function toggleAll(source: ImportableLauncher, value: boolean) {
	for (const instance of selectable(source)) toggleInstance(source.sourceId, instance.id, value)
}
function toggleExpanded(id: string) {
	const next = new Set(expandedLaunchers.value)
	if (next.has(id)) next.delete(id)
	else next.add(id)
	expandedLaunchers.value = next
}
function clearAll() { ctx.importSelectedInstances.value = {} }
watch(ctx.importSearchQuery, (query) => {
	if (query.trim()) {
		expandedBeforeSearch ??= new Set(expandedLaunchers.value)
		expandedLaunchers.value = new Set([...expandedLaunchers.value, ...visibleLaunchers.value.map((source) => source.sourceId)])
	} else if (expandedBeforeSearch) {
		expandedLaunchers.value = expandedBeforeSearch
		expandedBeforeSearch = null
	}
})
</script>
