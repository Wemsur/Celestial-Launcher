import { invoke } from '@tauri-apps/api/core'

export function getDefaultAppDirectory(): Promise<string> {
	return invoke('plugin:settings|default_app_directory')
}

export function getAppDirectoryStatus(): Promise<{ current: string; pending: string | null; adoption: boolean }> {
	return invoke('plugin:settings|app_directory_status')
}

export function inspectGameDataDirectory(path: string): Promise<{ eligible: boolean; message: string | null }> {
	return invoke('plugin:settings|inspect_game_data_directory', { path })
}

export function adoptGameDataDirectory(path: string, sourceClosed: boolean): Promise<void> {
	return invoke('plugin:settings|adopt_game_data_directory', { path, sourceClosed })
}

/** Replaces the analytics installation ID with a new random one and returns it. */
export function resetAnalyticsInstallationId(): Promise<string> {
	return invoke('plugin:settings|reset_analytics_installation_id')
}
