import {
	type AbstractWebNotificationManager,
	type ImportableInstance,
	type ImportableLauncher,
	type LegacyLauncherType,
	provideInstanceImport,
} from '@modrinth/ui'
import { useQueryClient } from '@tanstack/vue-query'
import { open } from '@tauri-apps/plugin-dialog'

import { get_default_launcher_path, get_importable_instances, import_instance } from '@/helpers/import.js'
import { adoptGameDataDirectory, inspectGameDataDirectory } from '@/platform/app-lib/settings/commands'
import {
	modrinth_discover_source,
	modrinth_cancel_import,
	modrinth_import_status,
	modrinth_inspect_source,
	modrinth_start_import,
} from '@/platform/modrinth-import'

function instancesFromNames(names: string[]): ImportableInstance[] {
	return names.map((name) => ({
		id: name,
		name,
		gameVersion: null,
		loader: null,
		loaderVersion: null,
		importable: true,
		issues: [],
	}))
}

export function setupInstanceImportProvider(_notificationManager: AbstractWebNotificationManager) {
	const queryClient = useQueryClient()
	provideInstanceImport({
		async getDetectedLaunchers() {
			const launcherTypes: LegacyLauncherType[] = ['MultiMC', 'GDLauncher', 'ATLauncher', 'Curseforge', 'PrismLauncher']
			const launchers: ImportableLauncher[] = []
			for (const launcherType of launcherTypes) {
				try {
					const path = await get_default_launcher_path(launcherType)
					if (!path) continue
					const names: string[] = (await get_importable_instances(launcherType, path)) ?? []
					if (names.length > 0) {
						launchers.push({
							sourceId: JSON.stringify([launcherType, path]),
							launcherType,
							displayName: launcherType,
							path,
							instances: instancesFromNames(names),
						})
					}
				} catch {
					// Optional legacy launcher discovery is restricted to its known default path.
				}
			}
			return launchers
		},
		async getImportableInstances(launcherType, path) {
			return instancesFromNames((await get_importable_instances(launcherType, path)) ?? [])
		},
		async importInstances(selections) {
			const results = []
			for (const selection of selections) {
				for (const id of selection.instanceIds) {
					try {
						await import_instance(selection.launcherType, selection.path, id)
						results.push({ id, submitted: true, message: null })
					} catch (error) {
						results.push({ id, submitted: false, message: error instanceof Error ? error.message : String(error) })
					}
				}
			}
			return results
		},
		inspectGameDataDirectory,
		async adoptGameDataDirectory(path, sourceClosed) {
			await adoptGameDataDirectory(path, sourceClosed)
			await queryClient.invalidateQueries({ queryKey: ['app-directory', 'status'] })
		},
		discoverModrinthSource: modrinth_discover_source,
		inspectModrinthSource: modrinth_inspect_source,
		startModrinthImport: modrinth_start_import,
		getModrinthImportStatus: modrinth_import_status,
		cancelModrinthImport: modrinth_cancel_import,
		async selectDirectory() {
			const result = await open({ multiple: false, directory: true })
			return typeof result === 'string' ? result : null
		},
		async selectDatabase() {
			const result = await open({ multiple: false, filters: [{ name: 'Modrinth 数据库', extensions: ['db'] }] })
			return typeof result === 'string' ? result : null
		},
	})
}
