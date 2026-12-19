<script setup lang="ts">
import { activeTooltip } from '../../providers/tooltip'
import Tooltip from './Tooltip.vue'
</script>
<template>
	<Tooltip
		:reference="activeTooltip.reference"
		:text="activeTooltip.text"
		:content="activeTooltip.content"
		:placement="activeTooltip.placement"
		:theme="activeTooltip.theme"
		:panel-class="activeTooltip.panelClass"
		:interactive="activeTooltip.interactive"
		:transition-size="activeTooltip.transitionSize"
		:animate-long-moves="activeTooltip.animateLongMoves"
		:exclusive="activeTooltip.exclusive"
	/>
</template>
