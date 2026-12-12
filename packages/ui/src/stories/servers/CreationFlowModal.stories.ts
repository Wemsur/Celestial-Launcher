import type { Meta, StoryObj } from '@storybook/vue3-vite'
import { ref } from 'vue'

import { Button } from '../../components/base/buttons'
import type {
	CreationFlowContextValue,
	ProjectInstallCreateData,
} from '../../components/flows/creation-flow-modal/creation-flow-context'
import CreationFlowModal from '../../components/flows/creation-flow-modal/index.vue'
import AddLibraryModal from '../../components/flows/library-modal/index.vue'
import {
	provideInstanceImport,
	provideLibraryManagement,
	type LibraryEntry,
	type ModrinthImportStatus,
} from '../../providers'

const meta = {
	title: 'Servers/CreationFlowModal',
	component: CreationFlowModal,
	parameters: {
		layout: 'centered',
	},
} satisfies Meta<typeof CreationFlowModal>

export default meta
type Story = StoryObj<typeof meta>

// ============================================
// Create World (Hosting)
// ============================================

export const CreateWorld: Story = {
	name: 'Create World (Hosting)',
	render: () => ({
		components: { CreationFlowModal, Button },
		setup() {
			const modalRef = ref<InstanceType<typeof CreationFlowModal> | null>(null)
			const lastEvent = ref('')
			const openModal = () => modalRef.value?.show()

			const onCreate = (config: CreationFlowContextValue) => {
				lastEvent.value = `create emitted — name: "${config.worldName.value}", mode: ${config.gamemode.value}`
			}
			return { modalRef, openModal, lastEvent, onCreate }
		},
		template: /*html*/ `
			<div class="flex flex-col gap-4 items-center">
				<Button type="colored" color="brand" @click="openModal">Create World</Button>
				<p v-if="lastEvent" class="text-sm text-secondary mt-2">Last event: {{ lastEvent }}</p>
				<CreationFlowModal
					ref="modalRef"
					type="world"
					:show-snapshot-toggle="true"
					@hide="() => {}"
					@browse-modpacks="() => console.log('browse-modpacks emitted')"
					@create="onCreate"
				/>
			</div>
		`,
	}),
}

// ============================================
// Server Setup (Legacy) (Hosting)
// ============================================

export const ServerOnboarding: Story = {
	name: 'Server onboarding (Hosting)',
	render: () => ({
		components: { CreationFlowModal, Button },
		setup() {
			const modalRef = ref<InstanceType<typeof CreationFlowModal> | null>(null)
			const lastEvent = ref('')
			const openModal = () => modalRef.value?.show()

			const onCreate = (config: CreationFlowContextValue) => {
				lastEvent.value = `create emitted — loader: ${config.selectedLoader.value}, version: ${config.selectedGameVersion.value}`
				config.loading.value = false
				config.invite.link.value = 'https://modrinth.com/share/example-invite'
				config.inviteSubmitted.value = true
				config.modal.value?.setStage('invite-friends')
			}
			return { modalRef, openModal, lastEvent, onCreate }
		},
		template: /*html*/ `
			<div class="flex flex-col gap-4 items-center">
				<Button type="colored" color="brand" @click="openModal">Set Up Server</Button>
				<p v-if="lastEvent" class="text-sm text-secondary mt-2">Last event: {{ lastEvent }}</p>
				<CreationFlowModal
					ref="modalRef"
					type="server-onboarding"
					:show-snapshot-toggle="true"
					@hide="() => {}"
					@browse-modpacks="() => console.log('browse-modpacks emitted')"
					@create="onCreate"
				/>
			</div>
		`,
	}),
}

// ============================================
// Create Instance (App)
// ============================================

export const LibraryInspectionAndModrinthImport: Story = {
	name: 'Library inspection and in-place Modrinth import (synthetic)',
	render: () => ({
		components: { CreationFlowModal, AddLibraryModal, Button },
		setup() {
			const modalRef = ref<InstanceType<typeof CreationFlowModal> | null>(null)
			const libraryModalRef = ref<InstanceType<typeof AddLibraryModal> | null>(null)
			const libraries: LibraryEntry[] = [{ path: 'C:/synthetic/target', name: '合成目标库', format: 'modrinth' }]
			let statusQueries = 0
			let cancelled = false
			const scenario = ref('partial')
			const adoptionSaved = ref(false)
			provideLibraryManagement({
				async inspectLibrary(path) {
					const kind = path.includes('official') ? 'modrinth_data' : path.includes('unknown') ? 'nonempty_unknown' : path.includes('empty') ? 'empty' : path.includes('blocked') ? 'inaccessible' : path.includes('versions') ? 'wrong_level' : 'existing'
					return { canonicalPath: path, kind, validCount: kind === 'existing' ? 2 : 0, invalidCount: 0, suggestedPath: null, message: null }
				},
				async addLibrary(input) { libraries.push({ path: input.path, name: input.name, format: input.format }) },
				async pickFolder() { return 'C:/synthetic/official' },
				async libraries() { return [...libraries] },
				async openModrinthImport(path) {
					await modalRef.value?.show((ctx) => { ctx.prefillModrinthSource(path); ctx.setImportMode() })
				},
			})
			provideInstanceImport({
                async discoverModrinthSource(databasePath) {
                    if ((scenario.value === 'manual' && !databasePath) || databasePath?.includes('unknown')) return { databasePath: null, dataPath: null, message: '自动检测失败，请手动输入或选择合成路径' }
                    return { databasePath: databasePath ?? 'C:/synthetic/official/app.db', dataPath: 'C:/synthetic/official', message: '路径已检测，尚未读取实例目录，请确认' }
                },
                async inspectGameDataDirectory() {
                    return { eligible: scenario.value === 'success', message: scenario.value === 'success' ? null : '合成安全拒绝：旧根仍有内容存储引用' }
                },
                async adoptGameDataDirectory() {
                    if (scenario.value !== 'success') throw new Error('合成安全拒绝：当前根仍有内容存储引用；保持原目录不变')
                    adoptionSaved.value = true
                },
				async getDetectedLaunchers() { return [] },
				async getImportableInstances() { return [] },
				async importInstances(selections) { return selections.flatMap((selection) => selection.instanceIds.map((id) => ({ id, submitted: true, message: null }))) },
				async inspectModrinthSource(databasePath, dataPath) {
					if (databasePath.includes('unknown')) throw new Error('不支持此合成数据库布局')
					return {
						sourceId: JSON.stringify([databasePath, dataPath]), databasePath, dataPath, schema: 'profiles',
						instances: [
							{ id: 'first', name: '同名实例', gameVersion: '1.21.1', loader: 'fabric', loaderVersion: '0.16.0', importable: true, issues: ['已有兼容 sidecar 将原样保留'] },
							{ id: 'second', name: '同名实例', gameVersion: '1.20.1', loader: 'forge', loaderVersion: '47.3.0', importable: true, issues: [] },
							...(scenario.value === 'partial' ? [{ id: 'invalid', name: '不可导入实例', gameVersion: null, loader: null, loaderVersion: null, importable: false, issues: ['缺少游戏版本'] }] : []),
						],
					}
				},
				async startModrinthImport() { statusQueries = 0; cancelled = false; return 'synthetic-job' },
				async getModrinthImportStatus(jobId): Promise<ModrinthImportStatus> {
					statusQueries++
					const done = cancelled || statusQueries > 2
                    const success = scenario.value !== 'partial'
                    const imported = done && !cancelled ? [
                        { sourceId: 'first', instanceId: 'new-first', name: '同名实例', path: 'C:/synthetic/official/profiles/first' },
                        { sourceId: 'second', instanceId: 'new-second', name: '同名实例', path: 'C:/synthetic/official/profiles/second' },
                    ] : []
                    return { jobId, phase: cancelled ? 'cancelled' : done ? success ? 'completed' : 'completed_with_errors' : 'adopting', current: done ? null : '同名实例', completed: done ? success ? 2 : 3 : 0, total: success ? 2 : 3, bytesCopied: 0, imported, failed: done && !cancelled && !success ? [{ id: 'invalid', message: '缺少游戏版本，未写 sidecar' }] : [], cancelled, done }
				},
				async cancelModrinthImport() { cancelled = true },
				async selectDirectory() { return 'C:/synthetic/official' },
				async selectDatabase() { return 'C:/synthetic/official/app.db' },
			})
			function onCreate(ctx: CreationFlowContextValue) {
				if (ctx.isImportMode.value) void ctx.executeImports().finally(() => { ctx.loading.value = false })
			}
			return { modalRef, libraryModalRef, onCreate, scenario, adoptionSaved }
		},
		template: /*html*/ `
			<div class="flex flex-col gap-3">
				<p class="text-sm text-secondary">合成路径：existing / empty / unknown / blocked / versions / official。无真实文件访问。</p>
				<label>合成场景（打开流程前选择）：<select v-model="scenario"><option value="partial">全部预览与逐项部分失败</option><option value="manual">自动发现失败与手动路径／接管拒绝</option><option value="success">全部成功／可跳过或保存接管</option></select></label>
				<p v-if="adoptionSaved">已模拟保存待重启接管，没有真实文件访问。</p>
				<Button @click="modalRef?.show()">打开共享创建流程</Button>
				<Button @click="libraryModalRef?.show()">打开独立添加库</Button>
				<CreationFlowModal ref="modalRef" type="instance" @create="onCreate" />
				<AddLibraryModal ref="libraryModalRef" />
			</div>
		`,
	}),
}

export const Instance: Story = {
	name: 'Create Instance (App)',
	render: () => ({
		components: { CreationFlowModal, Button },
		setup() {
			const modalRef = ref<InstanceType<typeof CreationFlowModal> | null>(null)
			const lastEvent = ref('')
			const openModal = () => modalRef.value?.show()

			const onCreate = (config: CreationFlowContextValue) => {
				lastEvent.value = `create emitted — loader: ${config.selectedLoader.value}, version: ${config.selectedGameVersion.value}`
			}
			const prepareProjectInstall = async (projectId: string, projectType: string) => {
				lastEvent.value = `project selected — ${projectId}`
				if (projectType === 'modpack') return null
				return {
					projectId,
					title: 'Fabric API',
					iconUrl: 'https://cdn.modrinth.com/data/P7dR8mSH/icon.png',
					link: '/project/fabric-api',
					compatibleLoaders: ['fabric'],
					gameVersions: ['1.21.5', '1.21.4'],
					releaseGameVersions: new Set(['1.21.5', '1.21.4']),
				}
			}
			const createProjectInstall = async (data: ProjectInstallCreateData) => {
				lastEvent.value = `project instance created — ${data.name}`
			}
			const searchProjects = async () => ({
				hits: [
					{
						project_id: 'fabric-api',
						project_type: 'mod',
						title: 'Fabric API',
						icon_url: 'https://cdn.modrinth.com/data/P7dR8mSH/icon.png',
					},
					{
						project_id: 'adrenaline',
						project_type: 'modpack',
						title: 'Adrenaline',
						icon_url: 'https://cdn.modrinth.com/data/RPYx1T0D/icon.png',
					},
				],
				offset: 0,
				limit: 10,
				total_hits: 2,
			})
			return {
				modalRef,
				openModal,
				lastEvent,
				onCreate,
				prepareProjectInstall,
				createProjectInstall,
				searchProjects,
			}
		},
		template: /*html*/ `
			<div class="flex flex-col gap-4 items-center">
				<Button type="colored" color="brand" @click="openModal">Create Instance</Button>
				<p v-if="lastEvent" class="text-sm text-secondary mt-2">Last event: {{ lastEvent }}</p>
				<CreationFlowModal
					ref="modalRef"
					type="instance"
					:show-snapshot-toggle="true"
					:search-projects="searchProjects"
					:prepare-project-install="prepareProjectInstall"
					:create-project-install="createProjectInstall"
					@hide="() => {}"
					@browse-modpacks="() => console.log('browse-modpacks emitted')"
					@create="onCreate"
				/>
			</div>
		`,
	}),
}
