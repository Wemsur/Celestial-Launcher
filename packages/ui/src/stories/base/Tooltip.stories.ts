import type { Meta, StoryObj } from '@storybook/vue3-vite'
import { ref } from 'vue'

import Tooltip from '../../components/floating/Tooltip.vue'
import TooltipDirective from '../../components/floating/TooltipDirective.vue'

const meta = {
	title: 'Base/Tooltip',
	component: Tooltip,
	render: () => ({
		components: { Tooltip, TooltipDirective },
		setup() {
			const expanded = ref(false)
			let closeTimer: ReturnType<typeof setTimeout> | undefined

			function open() {
				clearTimeout(closeTimer)
				expanded.value = true
			}

			function closeLater() {
				clearTimeout(closeTimer)
				closeTimer = setTimeout(() => {
					expanded.value = false
				}, 150)
			}

			return { expanded, open, closeLater }
		},
		template: /* html */ `
			<div class="tooltip-transition-story">
				<TooltipDirective />
				<Tooltip placement="right" text="A shared hint, ready to travel">
					<button type="button">Hover for a hint</button>
				</Tooltip>
				<Tooltip
					:delay="0"
					:open="expanded"
					placement="right-start"
					panel-class="tooltip-transition-story-panel"
					interactive
					transition-size
					animate-long-moves
				>
					<button type="button" @mouseenter="open" @mouseleave="closeLater">
						More features
					</button>
					<template #popper>
						<div class="tooltip-transition-story-content" @mouseenter="open" @mouseleave="closeLater">
							<strong>More features</strong>
							<p>Move here from the hint to watch the same surface reposition and expand.</p>
							<button type="button">Example action</button>
					</div>
					</template>
				</Tooltip>
			</div>
		`,
	}),
} satisfies Meta<typeof Tooltip>

export default meta
type Story = StoryObj<typeof meta>

export const SharedSurfaceExpansion: Story = {}
