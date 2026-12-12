import { computed, onScopeDispose, ref } from 'vue'

import { injectInstanceImport } from '../../../providers/instance-import'
import type {
	ImportableLauncher,
	ImportLauncherType,
	LegacyImportResult,
	LegacyImportSelection,
	ModrinthImportStatus,
} from '../../../providers/instance-import'

export interface ImportJobRow {
	jobId: string
	displayName: string
	status: ModrinthImportStatus | null
	error: string | null
	cancelling: boolean
}

export function createInstanceImportFlow(setStage: (id: string) => void) {
	const provider = injectInstanceImport(null)
	const importLaunchers = ref<ImportableLauncher[]>([])
	const importSelectedInstances = ref<Record<string, Set<string>>>({})
	const importSearchQuery = ref('')
	const importLauncherType = ref<ImportLauncherType | null>('Modrinth')
	const importDatabasePath = ref('')
	const importDataPath = ref('')
	const importSourceClosed = ref(false)
	const importAdoptionSaved = ref(false)
	const importAdopting = ref(false)
	const importAdoptionError = ref<string | null>(null)
	const importInspecting = ref(false)
	const submittingBatch = ref(false)
	const startingSource = ref(false)
	const importSubmitting = computed(() => submittingBatch.value || startingSource.value)
	const importJobs = ref<ImportJobRow[]>([])
	const importStartErrors = ref<string[]>([])
	const importLegacyResults = ref<LegacyImportResult[]>([])
	const importQueuedSources = ref<string[]>([])
	let queuedSources: { source: ImportableLauncher }[] = []
	let batchCancelled = false
	let timer: ReturnType<typeof setTimeout> | undefined
	let generation = 0
	let polling = false
	let pollingEnabled = false
	let disposed = false

    const importSelectedCount = computed(() => importLaunchers.value.reduce((count, source) => {
        if (importLauncherType.value === 'Modrinth') return count + (source.launcherType === 'Modrinth' ? source.instances.length : 0)
        return count + (source.launcherType === 'Modrinth' ? 0 : source.instances.filter((instance) =>
            instance.importable && importSelectedInstances.value[source.sourceId]?.has(instance.id)).length)
    }, 0))
    const importHasModrinthSelection = computed(() => importLauncherType.value === 'Modrinth' &&
        importLaunchers.value.some((source) => source.launcherType === 'Modrinth' && source.instances.length > 0))
    const importCanSubmit = computed(() => !!provider && !importInspecting.value && !importSubmitting.value &&
        (importLauncherType.value === 'Modrinth' ? importHasModrinthSelection.value && importSourceClosed.value :
            importLaunchers.value.some((source) => source.launcherType !== 'Modrinth' && source.instances.some((instance) =>
                instance.importable && importSelectedInstances.value[source.sourceId]?.has(instance.id)))))
	const importHasPendingJobs = computed(() => importQueuedSources.value.length > 0 || importJobs.value.some((job) => !job.status?.done))

	function stopQueuedSources(reason: string) {
		for (const { source } of queuedSources) {
			importStartErrors.value.push(`${source.displayName}（${source.path}）尚未开始：${reason}`)
		}
		queuedSources = []
		importQueuedSources.value = []
	}

	async function startNextSource() {
		if (!provider || disposed || batchCancelled || startingSource.value || !queuedSources.length ||
			importJobs.value.some((row) => !row.status?.done)) return
		startingSource.value = true
		const next = queuedSources.shift()!
		importQueuedSources.value = queuedSources.map(({ source }) => `${source.displayName} — ${source.path}`)
		try {
			if (!next.source.databasePath) throw new Error('来源数据库未选择。')
			const jobId = await provider.startModrinthImport({
				databasePath: next.source.databasePath,
				dataPath: next.source.path,
				expectedSourceId: next.source.sourceId,
			})
			importJobs.value.push({ jobId, displayName: `${next.source.displayName} — ${next.source.path}`, status: null, error: null, cancelling: false })
		} catch (error) {
			importStartErrors.value.push(`${next.source.displayName}（${next.source.path}）启动失败：${error instanceof Error ? error.message : String(error)}`)
			stopQueuedSources('前一来源任务启动失败，无法确认是否已创建任务；请核对后重新选择。')
		} finally {
			startingSource.value = false
		}
	}

	function stopImportPolling() {
		generation++
		pollingEnabled = false
		clearTimeout(timer)
		timer = undefined
	}

	async function pollImportJobs() {
		if (!provider || polling || !pollingEnabled || disposed) return
		polling = true
		const current = generation
		try {
			for (const row of importJobs.value) {
				if (row.status?.done || row.error) continue
				try {
					const status = await provider.getModrinthImportStatus(row.jobId)
					if (current !== generation || disposed) return
					row.status = status
					if (status.cancelled) {
						batchCancelled = true
						stopQueuedSources('导入批次已取消。')
					}
				} catch (error) {
					if (current !== generation || disposed) return
					row.error = `无法查询任务状态，不能确认导入是否完成：${error instanceof Error ? error.message : String(error)}`
					stopQueuedSources('前一来源的任务状态查询失败，未继续启动后续任务。')
				}
			}
			if (current === generation && !disposed && !batchCancelled && queuedSources.length &&
				importJobs.value.every((row) => row.status?.done)) {
				await startNextSource()
			}
		} finally {
			polling = false
			if (pollingEnabled && !disposed && (queuedSources.length > 0 ||
				importJobs.value.some((row) => !row.status?.done && !row.error))) {
				timer = setTimeout(() => void pollImportJobs(), 800)
			}
		}
	}

	function resumeImportPolling() {
		stopImportPolling()
		pollingEnabled = true
		for (const row of importJobs.value) row.error = null
		void pollImportJobs()
	}

	async function cancelImportJobs() {
		if (!provider) return
		batchCancelled = true
		stopQueuedSources('用户已取消后续来源。')
		for (const row of importJobs.value) {
			if (row.status?.done || row.cancelling) continue
			row.cancelling = true
			try {
				await provider.cancelModrinthImport(row.jobId)
			} catch (error) {
				importStartErrors.value.push(`任务 ${row.jobId} 取消请求失败：${error instanceof Error ? error.message : String(error)}`)
			} finally {
				row.cancelling = false
			}
		}
		// Cancellation is a request; only a subsequent status can confirm its outcome.
		resumeImportPolling()
	}

	async function executeImports() {
		if (!provider || !importCanSubmit.value || importHasPendingJobs.value) return
		stopImportPolling()
		submittingBatch.value = true
		importStartErrors.value = []
		importAdoptionError.value = null
		importAdoptionSaved.value = false
		importLegacyResults.value = []
		importJobs.value = []
		batchCancelled = false
		queuedSources = []
		importQueuedSources.value = []
		setStage('import-results')
		const legacy: LegacyImportSelection[] = []
		try {
            for (const source of importLaunchers.value) {
                if (source.launcherType === 'Modrinth') {
                    if (importLauncherType.value === 'Modrinth') queuedSources.push({ source })
                    continue
                }
                if (importLauncherType.value === 'Modrinth') continue
                const instanceIds = source.instances.filter((instance) => instance.importable &&
                    importSelectedInstances.value[source.sourceId]?.has(instance.id)).map((instance) => instance.id)
                if (instanceIds.length) legacy.push({ launcherType: source.launcherType, path: source.path, instanceIds })
            }
			importQueuedSources.value = queuedSources.map(({ source }) => `${source.displayName} — ${source.path}`)
			if (!disposed) resumeImportPolling()
			if (legacy.length) importLegacyResults.value = await provider.importInstances(legacy)
		} catch (error) {
			importStartErrors.value.push(error instanceof Error ? error.message : String(error))
		} finally {
			submittingBatch.value = false
		}
	}

	function prefillModrinthSource(path: string) {
		importDatabasePath.value = path
		importDataPath.value = ''
		importSourceClosed.value = false
	}

	function resetImport() {
		stopImportPolling()
		importLauncherType.value = 'Modrinth'
		importAdoptionSaved.value = false
		importAdopting.value = false
		importAdoptionError.value = null
		importLaunchers.value = []
		importSelectedInstances.value = {}
		importSearchQuery.value = ''
		importDatabasePath.value = ''
		importDataPath.value = ''
		importSourceClosed.value = false
		importInspecting.value = false
		submittingBatch.value = false
		queuedSources = []
		importQueuedSources.value = []
		batchCancelled = false
		importJobs.value = []
		importStartErrors.value = []
		importLegacyResults.value = []
	}

    async function adoptImportedDataRoot() {
        if (!provider || importAdopting.value || importHasPendingJobs.value || !importSourceClosed.value) return
        const source = importLaunchers.value.find((source) => source.launcherType === 'Modrinth')
        if (!source) return
        importAdopting.value = true
        importAdoptionError.value = null
        try {
            await provider.adoptGameDataDirectory(source.path, importSourceClosed.value)
            importAdoptionSaved.value = true
        } catch (error) {
            importAdoptionError.value = error instanceof Error ? error.message : String(error)
        } finally { importAdopting.value = false }
    }

	onScopeDispose(() => {
		disposed = true
		stopImportPolling()
	})

	return {
        importLauncherType, importAdoptionSaved, importAdopting, importAdoptionError, adoptImportedDataRoot,
		importLaunchers, importSelectedInstances, importSearchQuery, importDatabasePath, importDataPath,
		importSourceClosed, importInspecting, importSubmitting,
		importJobs, importStartErrors, importLegacyResults, importQueuedSources, importSelectedCount, importHasModrinthSelection,
		importCanSubmit, importHasPendingJobs, executeImports, prefillModrinthSource, resetImport,
		stopImportPolling, resumeImportPolling, cancelImportJobs,
	}
}

export type InstanceImportFlow = ReturnType<typeof createInstanceImportFlow>
