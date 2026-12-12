import { createContext } from '.'

export type LegacyLauncherType = 'MultiMC' | 'GDLauncher' | 'ATLauncher' | 'Curseforge' | 'PrismLauncher'
export type ImportLauncherType = LegacyLauncherType | 'Modrinth'

export interface ImportableInstance {
	id: string
	name: string
	gameVersion: string | null
	loader: string | null
	loaderVersion: string | null
	importable: boolean
	issues: string[]
}

export interface ModrinthSourcePreview {
	sourceId: string
	databasePath: string
	dataPath: string
	profilesPath?: string | null
	schema: string
	instances: ImportableInstance[]
}

export interface ImportableLauncher {
	sourceId: string
	launcherType: ImportLauncherType
	displayName: string
	path: string
	databasePath?: string
	schema?: string
	instances: ImportableInstance[]
}

export interface ModrinthImportStatus {
	jobId: string
	phase: string
	current: string | null
	completed: number
	total: number
	bytesCopied: number
	imported: { sourceId: string; instanceId: string; name: string; path: string }[]
	failed: { id: string; message: string }[]
	cancelled: boolean
	done: boolean
}

export interface LegacyImportSelection {
	launcherType: LegacyLauncherType
	path: string
	instanceIds: string[]
}

export interface LegacyImportResult {
	id: string
	/** Legacy installation jobs are submitted, not necessarily complete. */
	submitted: boolean
	message: string | null
}

export interface ModrinthSourceDiscovery {
	databasePath: string | null
	dataPath: string | null
	preview?: ModrinthSourcePreview | null
	message: string | null
}

export interface InstanceImportProvider {
	discoverModrinthSource: (databasePath?: string) => Promise<ModrinthSourceDiscovery>
	inspectGameDataDirectory: (path: string) => Promise<{ eligible: boolean; message: string | null }>
	adoptGameDataDirectory: (path: string, sourceClosed: boolean) => Promise<void>
	getDetectedLaunchers: () => Promise<ImportableLauncher[]>
	getImportableInstances: (launcherType: LegacyLauncherType, path: string) => Promise<ImportableInstance[]>
	importInstances: (selections: LegacyImportSelection[]) => Promise<LegacyImportResult[]>
	inspectModrinthSource: (databasePath: string, dataPath: string) => Promise<ModrinthSourcePreview>
	startModrinthImport: (input: {
		databasePath: string
		dataPath: string
		expectedSourceId: string
	}) => Promise<string>
	getModrinthImportStatus: (jobId: string) => Promise<ModrinthImportStatus>
	cancelModrinthImport: (jobId: string) => Promise<void>
	selectDirectory: () => Promise<string | null>
	selectDatabase: () => Promise<string | null>
}

export const [injectInstanceImport, provideInstanceImport] =
	createContext<InstanceImportProvider>('InstanceImport')
