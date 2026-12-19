<script setup lang="ts">
import { arrow, autoUpdate, flip, offset, shift, useFloating } from '@floating-ui/vue'
import {
	computed,
	defineComponent,
	nextTick,
	onBeforeUnmount,
	type PropType,
	ref,
	useSlots,
	useTemplateRef,
	watch,
} from 'vue'

import {
	bindTooltipSource,
	type TooltipContent,
	tooltipEnter,
	tooltipFocusIn,
	tooltipFocusOut,
	tooltipLeave,
	tooltipPanelEnter,
	tooltipPanelLeave,
	type TooltipPlacement,
	unbindTooltipSource,
} from '../../providers/tooltip'

defineOptions({ inheritAttrs: false })

const TooltipSlot = defineComponent({
	props: {
		render: { type: Function as PropType<TooltipContent>, required: true },
	},
	setup(props) {
		return () => props.render()
	},
})

const SIDES = {
	top: { origin: 'center bottom', arrow: 'bottom', rotate: 45 },
	right: { origin: 'left center', arrow: 'left', rotate: 135 },
	bottom: { origin: 'center top', arrow: 'top', rotate: 225 },
	left: { origin: 'right center', arrow: 'right', rotate: 315 },
} as const

const props = withDefaults(
	defineProps<{
		delay?: number
		disabled?: boolean
		animated?: boolean
		showArrow?: boolean
		open?: boolean
		theme?: string
		placement?: TooltipPlacement
		reference?: HTMLElement | null
		text?: string | null
		content?: TooltipContent | null
		panelClass?: string
		interactive?: boolean
		transitionSize?: boolean
		animateLongMoves?: boolean
		exclusive?: boolean
	}>(),
	{
		disabled: false,
		animated: true,
		showArrow: true,
		theme: 'tooltip',
		placement: 'top',
		transitionSize: false,
		animateLongMoves: false,
		exclusive: false,
	},
)

const slots = useSlots()
const renderPopper = () => slots.popper?.()
const trigger = useTemplateRef<HTMLElement>('trigger')
const floating = useTemplateRef<HTMLElement>('floating')
const arrowEl = useTemplateRef<HTMLElement>('arrowEl')
const hosted = computed(() => props.reference !== undefined)
const isOpen = computed(
	() => props.reference != null && (!!props.text || props.content != null) && !props.disabled,
)
const referenceEl = computed(() => props.reference ?? null)
const teleportTarget = computed(
	() =>
		referenceEl.value?.ownerDocument.body ??
		(typeof document !== 'undefined' ? document.body : 'body'),
)
const moving = ref(false)
const resizing = ref(false)
const jumpKey = ref(0)
let sizeAnimation: Animation | undefined
let addedTabIndex = false

const { floatingStyles, middlewareData, placement, update } = useFloating(referenceEl, floating, {
	placement: () => props.placement,
	strategy: 'fixed',
	transform: false,
	whileElementsMounted: autoUpdate,
	open: isOpen,
	middleware: [offset(8), flip(), shift({ padding: 8 }), arrow({ element: arrowEl })],
})

watch(
	[referenceEl, () => props.placement, isOpen],
	() => {
		if (isOpen.value) {
			update()
		}
	},
	{ flush: 'post' },
)

watch(
	[referenceEl, () => props.content, () => props.panelClass, () => props.transitionSize],
	([el], [prev], onCleanup) => {
		const panel = floating.value
		const oldSize =
			props.transitionSize && panel && isOpen.value ? panel.getBoundingClientRect() : null
		if (!el || !prev || !isOpen.value) return
		const from = panel?.getBoundingClientRect() ?? prev.getBoundingClientRect()
		const to = el.getBoundingClientRect()
		const dx = from.left + from.width / 2 - (to.left + to.width / 2)
		const dy = from.top + from.height / 2 - (to.top + to.height / 2)
		if (Math.hypot(dx, dy) > 300 && !props.animateLongMoves) {
			moving.value = false
			jumpKey.value++
			return
		}
		moving.value = true
		const timer = setTimeout(() => {
			moving.value = false
		}, 150)
		onCleanup(() => clearTimeout(timer))

		if (!oldSize || !panel) return
		const width = oldSize.width
		const height = oldSize.height
		void nextTick()
			.then(
				() =>
					new Promise<void>((resolve) => {
						requestAnimationFrame(() => resolve())
					}),
			)
			.then(() => {
				if (!panel.isConnected) return
				const nextSize = panel.getBoundingClientRect()
				if (Math.abs(nextSize.width - width) < 1 && Math.abs(nextSize.height - height) < 1) return
				resizing.value = true
				sizeAnimation?.cancel()
				sizeAnimation = panel.animate(
					[
						{ width: `${width}px`, height: `${height}px` },
						{ width: `${nextSize.width}px`, height: `${nextSize.height}px` },
					],
					{
						duration: window.matchMedia('(prefers-reduced-motion: reduce)').matches ? 0 : 180,
						easing: 'cubic-bezier(0.22, 1, 0.36, 1)',
					},
				)
				sizeAnimation.onfinish = () => {
					resizing.value = false
				}
				sizeAnimation.oncancel = () => {
					resizing.value = false
				}
			})
	},
	{ flush: 'sync' },
)

watch(
	[
		trigger,
		() => props.disabled,
		() => props.delay,
		() => props.open,
		() => props.placement,
		() => props.theme,
		() => props.text,
		() => props.panelClass,
		() => props.interactive,
		() => props.transitionSize,
		() => props.animateLongMoves,
		() => props.exclusive,
		() => slots.popper,
	],
	() => {
		syncSource()
		syncFocusable()
	},
	{ flush: 'post', immediate: true },
)

onBeforeUnmount(() => {
	sizeAnimation?.cancel()
	if (trigger.value) {
		unbindTooltipSource(trigger.value)
	}
})

const side = computed(() => (placement.value.split('-')[0] ?? 'top') as keyof typeof SIDES)
const transformOrigin = computed(() => SIDES[side.value].origin)
const arrowStyles = computed(() => {
	const { arrow: edge, rotate } = SIDES[side.value]
	const { x, y } = middlewareData.value.arrow ?? {}
	return {
		left: x != null ? `${x}px` : undefined,
		top: y != null ? `${y}px` : undefined,
		[edge]: '-5px',
		transform: `rotate(${rotate}deg)`,
	}
})

function syncSource() {
	if (hosted.value) {
		return
	}
	const el = trigger.value
	if (!el) {
		return
	}
	if (props.disabled) {
		unbindTooltipSource(el)
		return
	}
	bindTooltipSource(el, {
		delay: props.delay,
		placement: props.placement,
		theme: props.theme,
		getText: () => props.text ?? null,
		render: slots.popper ? renderPopper : undefined,
		pinned: !!props.open,
		panelClass: props.panelClass,
		interactive: props.interactive,
		transitionSize: props.transitionSize,
		animateLongMoves: props.animateLongMoves,
		exclusive: props.exclusive,
	})
}

function syncFocusable() {
	if (hosted.value) {
		return
	}
	const el = trigger.value
	if (!el) {
		return
	}
	const needsTabIndex =
		!props.disabled &&
		!el.querySelector(
			'a[href], button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
		)
	if (needsTabIndex) {
		if (!el.hasAttribute('tabindex')) {
			el.tabIndex = 0
			addedTabIndex = true
		}
		return
	}
	if (!addedTabIndex) {
		return
	}
	el.removeAttribute('tabindex')
	addedTabIndex = false
}

function onEnter() {
	syncSource()
	if (props.disabled || !trigger.value) {
		return
	}
	tooltipEnter(trigger.value)
}

function onLeave() {
	if (trigger.value) {
		tooltipLeave(trigger.value)
	}
}

function onFocusIn() {
	syncSource()
	if (props.disabled || !trigger.value) {
		return
	}
	tooltipFocusIn(trigger.value)
}

function onFocusOut(event: FocusEvent) {
	const el = trigger.value
	if (!el) {
		return
	}
	if (event.relatedTarget instanceof Node && el.contains(event.relatedTarget)) {
		return
	}
	tooltipFocusOut(el)
}
</script>
<template>
	<div
		v-if="!hosted"
		ref="trigger"
		v-bind="$attrs"
		@mouseenter="onEnter"
		@mouseleave="onLeave"
		@focusin="onFocusIn"
		@focusout="onFocusOut"
	>
		<slot />
	</div>
	<Teleport v-if="hosted" :to="teleportTarget">
		<Transition name="tooltip" :css="animated">
			<div
				v-if="isOpen"
				:key="jumpKey"
				ref="floating"
				class="v-popper__inner z-[100010] rounded-lg border border-solid border-surface-5 bg-surface-3 px-3 py-1.5 text-sm font-medium text-contrast card-shadow"
				:class="[
					`v-popper--theme-${theme}`,
					moving && 'tooltip-moving',
					resizing && 'tooltip-resizing',
					!interactive && 'pointer-events-none',
					panelClass,
				]"
				:style="[floatingStyles, { transformOrigin }]"
				@mouseenter="tooltipPanelEnter"
				@mouseleave="tooltipPanelLeave"
			>
				<TooltipSlot v-if="content" :render="content" />
				<template v-else>{{ text }}</template>
				<div
					v-if="showArrow"
					ref="arrowEl"
					class="tooltip-arrow absolute size-2 border-b border-r border-0 border-solid border-surface-5 bg-surface-3"
					:style="arrowStyles"
				/>
			</div>
		</Transition>
	</Teleport>
</template>
<style scoped>
.tooltip-resizing {
	clip-path: inset(0 -12px 0 -12px round 0.75rem);
}

@media (prefers-reduced-motion: reduce) {
	.tooltip-moving,
	.tooltip-moving .tooltip-arrow {
		transition: none;
	}
}

.tooltip-moving,
.tooltip-moving .tooltip-arrow {
	transition:
		left 0.15s var(--ease-out-expo),
		top 0.15s var(--ease-out-expo);
}
</style>
