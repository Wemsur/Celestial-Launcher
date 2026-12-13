import { invoke } from '@tauri-apps/api/core'

export interface PaletteColor {
	hex: string
	hue: number
}

export interface BackgroundPalette {
	colors: PaletteColor[]
	smart: PaletteColor | null
	dominant: PaletteColor | null
	vibrant: PaletteColor | null
}

export function loadBackgroundPalette(id: string): Promise<BackgroundPalette> {
	return invoke('appearance_palette', { id })
}
