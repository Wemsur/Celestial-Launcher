import { createContext } from '.'

/** The two layouts a library folder can be in. */
export type LibraryFormat = 'modrinth' | 'minecraft'

export interface LibraryEntry {
	path: string
	/** The name the user gave the library, empty when it was never named. */
	name: string
	format: LibraryFormat
}

export interface LibraryProbeResult {
	canonicalPath: string | null
	kind: 'empty' | 'existing' | 'nonempty_unknown' | 'wrong_level' | 'modrinth_data' | 'inaccessible'
	validCount: number
	invalidCount: number
	suggestedPath: string | null
	message: string | null
}

export interface AddLibraryInput {
	path: string
	format: LibraryFormat
	/** Optional display name; an empty string means "use the folder name". */
	name: string
	allowUnknown?: boolean
}

/** Registering and inspecting library folders from every entry point. */
export interface LibraryManagementProvider {
	inspectLibrary: (path: string, format: LibraryFormat) => Promise<LibraryProbeResult>
	/** Called only after the standalone library dialog has finished hiding. */
	openModrinthImport: (path: string) => Promise<void>
	/** Registers a library folder and reloads the list. */
	addLibrary: (input: AddLibraryInput) => Promise<void>
	/** Opens the platform's own directory picker; `null` when cancelled. */
	pickFolder: () => Promise<string | null>
	/** Every library currently registered, read fresh. */
	libraries: () => Promise<LibraryEntry[]>
}

export const [injectLibraryManagement, provideLibraryManagement] =
	createContext<LibraryManagementProvider>('LibraryManagement')
