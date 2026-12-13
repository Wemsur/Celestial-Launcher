import type { CSSProperties } from 'vue'

import type { BackgroundPalette } from '@/platform/appearance-palette'

export type HueSource = 'follow' | 'fixed' | 'custom'
export type HueMode = 'smart' | 'dominant' | 'vibrant'
export const hueModeLabels = { smart: '智能取色', dominant: '主色调', vibrant: '鲜艳色' }
export const hueSourceLabels = { follow: '跟随全局设置', fixed: '使用全局固定色', custom: '自定义主题色' }

export interface BackgroundMedia {
	id: string
	name: string
	kind: 'image'
	extension: 'jpg' | 'png' | 'webp'
	hueSource: HueSource
	customHueSet: boolean
	hue: number
}
export interface Appearance {
	version: 1
	revision: number
	enabled: boolean
	currentId: string | null
	media: BackgroundMedia[]
	hue: number
	autoHue: { enabled: boolean; mode: HueMode }
	rotate: boolean
	intervalMinutes: number
	parallax: { enabled: boolean; amount: number }
	image: { blur: number; opacity: number; contrast: number; brightness: number; noise: number; noiseScale: number }
	window: { enabled: boolean; opacity: number; noise: number; noiseScale: number; tint: number }
	surfaces: { chrome: number; page: number; controls: number; tint: number }
}
export interface BackgroundAsset { id: string; original: string; thumbnail: string }
export const cloneAppearance = (value: Appearance): Appearance => JSON.parse(JSON.stringify(value))
export function defaultAppearance(): Appearance {
	return {
		version: 1, revision: 0, enabled: false, currentId: null, media: [], hue: 38,
		autoHue: { enabled: false, mode: 'smart' },
		rotate: false, intervalMinutes: 15, parallax: { enabled: false, amount: 4 },
		image: { blur: 5, opacity: 85, contrast: 100, brightness: 100, noise: 0, noiseScale: 1 },
		window: { enabled: false, opacity: 45, noise: 0, noiseScale: 1, tint: 0 },
		surfaces: { chrome: 45, page: 60, controls: 60, tint: 30 },
	}
}
export function parallaxTransform(width: number, height: number, amount: number, nx: number, ny: number) {
	if (![width, height, amount, nx, ny].every(Number.isFinite) || width <= 0 || height <= 0 || amount <= 0) {
		return { x: 0, y: 0, scale: 1 }
	}
	const shift = Math.min(amount, 20)
	return {
		x: -Math.max(-1, Math.min(1, nx)) * shift,
		y: -Math.max(-1, Math.min(1, ny)) * shift,
		scale: 1 + Math.max(2 * shift / width, 2 * shift / height),
	}
}
export function usesAutoHue(config: Appearance, id: string | null): boolean {
	return config.autoHue.enabled && config.media.some((media) => media.id === id && media.hueSource === 'follow')
}

export function effectiveHue(
	config: Appearance,
	id = config.currentId,
	imageActive = config.enabled,
	palette?: BackgroundPalette,
): number {
	const media = imageActive ? config.media.find((m) => m.id === id) : undefined
	if (media?.hueSource === 'custom') return media.hue
	if (media?.hueSource === 'follow' && config.autoHue.enabled) {
		return palette?.[config.autoHue.mode]?.hue ?? config.hue
	}
	return config.hue
}

export function setHueSource(media: BackgroundMedia, source: HueSource, initialHue: number) {
	if (media.hueSource === 'custom') media.customHueSet = true
	if (source === 'custom' && !media.customHueSet) {
		media.hue = initialHue
		media.customHueSet = true
	}
	media.hueSource = source
}
export function effectVariables(config: Appearance, active: boolean, windowActive: boolean): CSSProperties {
	const alpha = (weight: number) => `${100 - weight * (100 - config.surfaces.controls)}%`
	return {
		'--appearance-chrome-alpha': `${active ? config.surfaces.chrome : 100}%`,
		'--appearance-page-alpha': `${active ? config.surfaces.page : 100}%`,
		'--appearance-15-alpha': active ? alpha(0.85) : '100%',
		'--appearance-2-alpha': active ? alpha(0.75) : '100%',
		'--appearance-3-alpha': active ? alpha(0.60) : '100%',
		'--appearance-4-alpha': active ? alpha(0.45) : '100%',
		'--appearance-5-alpha': active ? alpha(0.30) : '100%',
		'--appearance-card-alpha': active ? alpha(0.55) : '100%',
		'--appearance-popup-alpha': active ? alpha(0.20) : '100%',
		'--appearance-tooltip-alpha': active ? alpha(0.10) : '100%',
		'--appearance-chrome-tint': `${active ? config.surfaces.tint * 0.30 : 0}%`,
		'--appearance-page-tint': `${active ? config.surfaces.tint * 0.15 : 0}%`,
		'--appearance-control-tint': `${active ? config.surfaces.tint * 0.25 : 0}%`,
		'--appearance-card-tint': `${active ? config.surfaces.tint * 0.20 : 0}%`,
		'--appearance-popup-tint': `${active ? config.surfaces.tint * 0.125 : 0}%`,
		'--appearance-window-alpha': `${windowActive ? config.window.opacity / 100 : 1}`,
		'--appearance-window-noise': `${windowActive ? config.window.noise / 100 : 0}`,
		'--appearance-window-noise-size': `${128 * config.window.noiseScale}px`,
		'--appearance-window-tint': `${windowActive ? config.window.tint : 0}%`,
		'--appearance-image-alpha': `${config.image.opacity / 100}`,
		'--appearance-image-blur': `${config.image.blur}px`,
		'--appearance-image-contrast': `${config.image.contrast}%`,
		'--appearance-image-brightness': `${config.image.brightness}%`,
		'--appearance-image-noise': `${config.image.noise / 100}`,
		'--appearance-noise-size': `${128 * config.image.noiseScale}px`,
	} as CSSProperties
}
// Snapshot an opaque palette outside the effect scope. Never redefine a token
// in terms of itself: that creates a CSS custom-property cycle.
export function paletteVariables(element: HTMLElement): CSSProperties {
	const style = getComputedStyle(element)
	const vars: Record<string, string> = {}
	for (const name of ['1', '1-5', '2', '2-5', '3', '4', '5']) {
		// Compute a real colour before carrying it across theme scopes. Keeping a
		// raw hsl(var(--brand-hue)) string would resolve against the wrong ancestor.
		const probe = document.createElement('span')
		probe.style.color = `var(--surface-${name})`
		probe.hidden = true
		element.appendChild(probe)
		vars[`--appearance-raw-${name}`] = getComputedStyle(probe).color || style.getPropertyValue(`--surface-${name}`).trim()
		probe.remove()
	}
	return vars as CSSProperties
}
