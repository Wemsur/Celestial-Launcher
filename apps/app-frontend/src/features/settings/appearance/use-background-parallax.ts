import { onBeforeUnmount, onMounted, watch, type Ref } from 'vue'

import { parallaxTransform } from './model'

export function useBackgroundParallax(
	viewport: Ref<HTMLElement | undefined>,
	layer: Ref<HTMLElement | undefined>,
	enabled: () => boolean,
	amount: () => number,
) {
	let width = 0
	let height = 0
	let left = 0
	let top = 0
	let x = 0
	let y = 0
	let targetX = 0
	let targetY = 0
	let frame = 0
	let previousTime = 0
	let dragging = false
	let focused = true
	let mounted = false
	let observer: ResizeObserver | undefined
	let reduced: MediaQueryList
	let fine: MediaQueryList

	function active() {
		return mounted && enabled() && amount() > 0 && !reduced.matches && fine.matches && !document.hidden
	}
	function render() {
		if (!layer.value) return
		const transform = parallaxTransform(width, height, active() ? amount() : 0, x, y)
		layer.value.style.transform = `translate3d(${transform.x}px, ${transform.y}px, 0) scale(${transform.scale})`
	}
	function stop() {
		cancelAnimationFrame(frame)
		frame = 0
		previousTime = 0
	}
	function tick(time: number) {
		frame = 0
		const blend = 1 - Math.exp(-Math.min(previousTime ? time - previousTime : 16, 64) / 90)
		previousTime = time
		x += (targetX - x) * blend
		y += (targetY - y) * blend
		if (Math.abs(targetX - x) + Math.abs(targetY - y) < 0.001) {
			x = targetX
			y = targetY
		}
		render()
		if (x !== targetX || y !== targetY) frame = requestAnimationFrame(tick)
		else previousTime = 0
	}
	function move(nx: number, ny: number) {
		targetX = nx
		targetY = ny
		if (!frame) frame = requestAnimationFrame(tick)
	}
	function reset() {
		stop()
		x = y = targetX = targetY = 0
		render()
	}
	function measure() {
		const rect = viewport.value?.getBoundingClientRect()
		if (!rect) return
		width = rect.width
		height = rect.height
		left = rect.left
		top = rect.top
		reset()
	}
	function pointerMove(event: PointerEvent) {
		if (!active() || !focused || event.pointerType !== 'mouse') return
		if (dragging || event.buttons || width <= 0 || height <= 0) return
		move(Math.max(-1, Math.min(1, (event.clientX - left) / width * 2 - 1)),
			Math.max(-1, Math.min(1, (event.clientY - top) / height * 2 - 1)))
	}
	function leave(event: PointerEvent) {
		if (!event.relatedTarget && active()) move(0, 0)
	}
	function pointerDown() { dragging = true; if (active()) move(0, 0) }
	function pointerUp() { dragging = false }
	function blur() { focused = false; dragging = false; if (active()) move(0, 0); else reset() }
	function focus() { focused = true; measure() }
	function visibility() { dragging = false; reset() }

	watch([enabled, amount], () => { if (mounted) reset() })
	onMounted(() => {
		mounted = true
		reduced = window.matchMedia('(prefers-reduced-motion: reduce)')
		fine = window.matchMedia('(hover: hover) and (pointer: fine)')
		focused = document.hasFocus()
		reduced.addEventListener('change', reset)
		fine.addEventListener('change', reset)
		observer = new ResizeObserver(measure)
		if (viewport.value) observer.observe(viewport.value)
		measure()
		window.addEventListener('pointermove', pointerMove, { passive: true })
		window.addEventListener('pointerout', leave)
		window.addEventListener('pointerdown', pointerDown, { passive: true })
		window.addEventListener('pointerup', pointerUp)
		window.addEventListener('pointercancel', pointerUp)
		window.addEventListener('dragend', pointerUp)
		window.addEventListener('blur', blur)
		window.addEventListener('focus', focus)
		document.addEventListener('visibilitychange', visibility)
	})
	onBeforeUnmount(() => {
		mounted = false
		stop()
		observer?.disconnect()
		reduced?.removeEventListener('change', reset)
		fine?.removeEventListener('change', reset)
		window.removeEventListener('pointermove', pointerMove)
		window.removeEventListener('pointerout', leave)
		window.removeEventListener('pointerdown', pointerDown)
		window.removeEventListener('pointerup', pointerUp)
		window.removeEventListener('pointercancel', pointerUp)
		window.removeEventListener('dragend', pointerUp)
		window.removeEventListener('blur', blur)
		window.removeEventListener('focus', focus)
		document.removeEventListener('visibilitychange', visibility)
	})
}
