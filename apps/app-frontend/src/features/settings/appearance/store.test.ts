import { afterEach, describe, expect, it, vi } from 'vitest'
import { defaultAppearance } from './model'
import { previewAppearance, useAppearance } from './store'

vi.mock('@tauri-apps/api/core', () => ({
	convertFileSrc: (path: string) => path,
	invoke: vi.fn(),
}))

afterEach(() => previewAppearance(null))

describe('reversible appearance preview', () => {
	it('applies edits to the rendered configuration without changing the saved baseline', () => {
		const { config, renderedConfig, previewing } = useAppearance()
		const committed = config.value
		const draft = defaultAppearance()
		draft.hue = 120
		draft.window.enabled = true
		draft.image.blur = 24
		draft.autoHue = { enabled: true, mode: 'vibrant' }
		draft.parallax = { enabled: true, amount: 12 }
		previewAppearance(draft)
		expect(renderedConfig.value.autoHue).toEqual({ enabled: true, mode: 'vibrant' })
		expect(config.value.autoHue).toEqual({ enabled: false, mode: 'smart' })
		expect(renderedConfig.value.parallax).toEqual({ enabled: true, amount: 12 })
		expect(config.value.parallax).toEqual({ enabled: false, amount: 4 })
		expect(renderedConfig.value.hue).toBe(120)
		expect(renderedConfig.value.window.enabled).toBe(true)
		expect(renderedConfig.value.image.blur).toBe(24)
		expect(previewing.value).toBe(true)
		expect(config.value).toBe(committed)
		expect(config.value.window.enabled).toBe(false)
	})
	it('restores the committed configuration when a preview is cancelled', () => {
		const { config, renderedConfig, previewing } = useAppearance()
		const draft = defaultAppearance()
		draft.surfaces.chrome = 0
		previewAppearance(draft)
		previewAppearance(null)
		expect(renderedConfig.value).toBe(config.value)
		expect(previewing.value).toBe(false)
	})
	it('keeps a snapshot so subsequent draft mutations cannot bypass preview updates', () => {
		const { renderedConfig } = useAppearance()
		const draft = defaultAppearance()
		previewAppearance(draft)
		draft.image.blur = 40
		expect(renderedConfig.value.image.blur).toBe(5)
		previewAppearance(draft)
		expect(renderedConfig.value.image.blur).toBe(40)
	})
})
