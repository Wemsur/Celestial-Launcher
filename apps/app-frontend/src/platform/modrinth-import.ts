import type { ModrinthImportStatus, ModrinthSourcePreview, ModrinthSourceDiscovery } from '@modrinth/ui'
import { invoke } from '@tauri-apps/api/core'

export function modrinth_discover_source(databasePath?: string): Promise<ModrinthSourceDiscovery> {
	return invoke('plugin:import|modrinth_discover_source', { databasePath })
}

export function modrinth_inspect_source(databasePath: string, dataPath: string): Promise<ModrinthSourcePreview> {
	return invoke('plugin:import|modrinth_inspect_source', { databasePath, dataPath })
}

export function modrinth_start_import(input: {
	databasePath: string
	dataPath: string
	expectedSourceId: string
}): Promise<string> {
	return invoke('plugin:import|modrinth_start_import', input)
}

export function modrinth_import_status(jobId: string): Promise<ModrinthImportStatus> {
	return invoke('plugin:import|modrinth_import_status', { jobId })
}

export function modrinth_cancel_import(jobId: string): Promise<void> {
	return invoke('plugin:import|modrinth_cancel_import', { jobId })
}

export function check_for_import(): Promise<{ should_show: boolean }> {
	return invoke('check_for_import')
}

export function get_import_banner_setting(): Promise<boolean> {
	return invoke('get_import_banner_setting')
}

export function set_dont_show_import_modal(value: boolean): Promise<void> {
	return invoke('set_dont_show_import_modal', { value })
}
