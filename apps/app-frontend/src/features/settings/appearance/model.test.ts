import { describe, expect, it } from 'vitest'
import { cloneAppearance, defaultAppearance, effectiveHue, effectVariables, parallaxTransform, setHueSource, usesAutoHue, type BackgroundMedia } from './model'

describe('background theme colors', () => {
	const smart = { hex: '#00FF00', hue: 120 }
	const dominant = { hex: '#0000FF', hue: 240 }
	const vibrant = { hex: '#FF0000', hue: 0 }
	const palette = { colors: [smart, dominant, vibrant], smart, dominant, vibrant }
	function withBackground() {
		const config = defaultAppearance()
		const media: BackgroundMedia = { id: 'first', name: 'sample', kind: 'image', extension: 'png', hueSource: 'follow', customHueSet: false, hue: 38 }
		config.media.push(media)
		config.currentId = media.id
		config.enabled = true
		config.hue = 67
		return { config, media }
	}

	it('applies each selection mode without overwriting the manual hue', () => {
		const { config, media } = withBackground()
		expect(usesAutoHue(config, media.id)).toBe(false)
		expect(effectiveHue(config, media.id, true, palette)).toBe(67)
		config.autoHue.enabled = true
		expect(usesAutoHue(config, media.id)).toBe(true)
		for (const mode of ['smart', 'dominant', 'vibrant'] as const) {
			config.autoHue.mode = mode
			expect(effectiveHue(config, media.id, true, palette)).toBe(palette[mode].hue)
		}
		expect(config.hue).toBe(67)
		expect(media.customHueSet).toBe(false)
		config.autoHue.enabled = false
		expect(effectiveHue(config, media.id, true, palette)).toBe(67)
	})

	it('uses the manual hue for missing and neutral palettes or an inactive image', () => {
		const { config, media } = withBackground()
		config.autoHue.enabled = true
		expect(effectiveHue(config)).toBe(67)
		expect(effectiveHue(config, media.id, true, { colors: [], smart: null, dominant: null, vibrant: null })).toBe(67)
		expect(effectiveHue(config, 'missing', true, palette)).toBe(67)
		expect(effectiveHue(config, media.id, false, palette)).toBe(67)
	})

	it('keeps a custom hue across fixed and inherited overrides, including zero', () => {
		const { config, media } = withBackground()
		config.autoHue.enabled = true
		setHueSource(media, 'custom', effectiveHue(config, media.id, true, palette))
		expect(media.hue).toBe(120)
		media.hue = 0
		setHueSource(media, 'fixed', config.hue)
		expect(usesAutoHue(config, media.id)).toBe(false)
		expect(effectiveHue(config, media.id, true, palette)).toBe(67)
		setHueSource(media, 'follow', config.hue)
		expect(effectiveHue(config, media.id, true, palette)).toBe(120)
		setHueSource(media, 'custom', 120)
		expect(usesAutoHue(config, media.id)).toBe(false)
		expect(effectiveHue(config, media.id, true, palette)).toBe(0)
	})

	it('previews the edited image independently of the current image and rotation', () => {
		const { config, media } = withBackground()
		config.autoHue.enabled = true
		config.media.push({ ...media, id: 'second', hueSource: 'fixed' })
		expect(effectiveHue(config, 'second', true, palette)).toBe(67)
		expect(config.currentId).toBe('first')
		expect(effectiveHue(config, config.currentId, true, palette)).toBe(120)
		config.currentId = 'second'
		expect(effectiveHue(config, config.currentId, true, palette)).toBe(67)
		expect(config.revision).toBe(0)
	})
})

describe('appearance effect model', () => {
	it('defaults to optional four-pixel parallax without changing rotation', () => {
		const config = defaultAppearance()
		expect(config.parallax).toEqual({ enabled: false, amount: 4 })
		const draft = cloneAppearance(config)
		draft.parallax.enabled = true
		expect(config.parallax.enabled).toBe(false)
		expect(draft.rotate).toBe(false)
	})
	it('calculates the minimum uniform overscan for both axes', () => {
		for (const [width, height, amount] of [[1280, 720, 4], [400, 900, 20], [720, 720, 8]]) {
			const result = parallaxTransform(width, height, amount, 1, -1)
			expect(result.x).toBe(-amount)
			expect(result.y).toBe(amount)
			expect(result.scale).toBe(1 + Math.max(2 * amount / width, 2 * amount / height))
			expect((result.scale - 1) * width / 2 + 1e-9).toBeGreaterThanOrEqual(amount)
			expect((result.scale - 1) * height / 2 + 1e-9).toBeGreaterThanOrEqual(amount)
		}
	})
	it('keeps the same overscan at the center and bounds invalid geometry and pointers', () => {
		expect(parallaxTransform(1280, 720, 4, 0, 0).scale).toBe(parallaxTransform(1280, 720, 4, 1, 1).scale)
		expect(parallaxTransform(100, 100, 4, 9, -9)).toEqual({ x: -4, y: 4, scale: 1.08 })
		expect(parallaxTransform(0, 720, 4, 1, 1)).toEqual({ x: 0, y: 0, scale: 1 })
		expect(parallaxTransform(100, 100, Number.NaN, 1, 1)).toEqual({ x: 0, y: 0, scale: 1 })
	})
	it('keeps all ordinary surfaces opaque without active effects', () => {
		const config = defaultAppearance()
		config.surfaces.controls = 0
		const vars = effectVariables(config, false, false) as Record<string, string>
		for (const key of ['chrome', 'page', '15', '2', '3', '4', '5', 'card', 'popup', 'tooltip']) {
			expect(vars[`--appearance-${key}-alpha`]).toBe('100%')
		}
		expect(vars['--appearance-window-alpha']).toBe('1')
	})
	it('interpolates controls without fading their text or eliminating readable floors', () => {
		const config = defaultAppearance()
		config.surfaces.controls = 60
		const vars = effectVariables(config, true, true) as Record<string, string>
		expect(vars['--appearance-2-alpha']).toBe('70%')
		expect(vars['--appearance-card-alpha']).toBe('78%')
		expect(vars['--appearance-popup-alpha']).toBe('92%')
		expect(vars['--appearance-tooltip-alpha']).toBe('96%')
		expect(vars.opacity).toBeUndefined()
	})
	it('keeps window grain scaling and tint independent from image and surface effects', () => {
		const config = defaultAppearance()
		expect(config.window.noiseScale).toBe(1)
		expect(config.window.tint).toBe(0)
		config.window.noiseScale = 2
		config.window.tint = 70
		config.image.noiseScale = 0.5
		const vars = effectVariables(config, true, true) as Record<string, string>
		expect(vars['--appearance-window-noise-size']).toBe('256px')
		expect(vars['--appearance-noise-size']).toBe('64px')
		expect(vars['--appearance-window-tint']).toBe('70%')
		expect(config.surfaces.tint).toBe(30)
		const inactive = effectVariables(config, true, false) as Record<string, string>
		expect(inactive['--appearance-window-tint']).toBe('0%')
		expect(inactive['--appearance-window-noise']).toBe('0')
	})
	it('does not replace the global hue when a background is disabled', () => {
		const config = defaultAppearance()
		config.hue = 38
		config.currentId = 'sample'
		config.media.push({ id: 'sample', name: 'sample', kind: 'image', extension: 'png', hueSource: 'custom', customHueSet: true, hue: 0 })
		expect(effectiveHue(config)).toBe(38)
		config.enabled = true
		expect(effectiveHue(config)).toBe(0)
		config.media[0].hueSource = 'follow'
		expect(effectiveHue(config)).toBe(38)
	})
	it('keeps modal edits independent from the settings-page draft', () => {
		const source = defaultAppearance()
		const draft = cloneAppearance(source)
		draft.image.blur = 42
		draft.surfaces.chrome = 0
		expect(source.image.blur).toBe(5)
		expect(source.surfaces.chrome).toBe(45)
	})
})
