<template>
	<div :aria-busy="!failed">
		<Teleport v-if="!splitViewActive" to="#sidebar-teleport-target">
			<div aria-hidden="true">
				<div
					v-for="section in 5"
					:key="section"
					class="flex flex-col gap-3 border-0 border-b border-solid border-surface-4 p-4"
				>
					<div class="h-5 w-28 rounded bg-surface-3" />
					<div class="h-4 w-full rounded bg-surface-3" />
					<div class="h-4 w-2/3 rounded bg-surface-3" />
				</div>
			</div>
		</Teleport>
		<div class="flex flex-col gap-6 p-6">
			<div v-if="failed" role="alert" class="flex flex-col items-start gap-4">
				<p class="m-0">{{ errorMessage }}</p>
				<Button native-type="button" @click="$emit('retry')">
					{{ formatMessage(commonMessages.retryButton) }}
				</Button>
			</div>
			<template v-else>
				<span role="status" class="sr-only">{{ formatMessage(commonMessages.loadingLabel) }}</span>
				<div aria-hidden="true" class="flex flex-col gap-6">
					<div class="flex flex-wrap gap-4">
						<div class="h-24 w-24 shrink-0 rounded-2xl bg-surface-3" />
						<div class="flex min-w-0 flex-1 flex-col gap-3">
							<div class="h-8 w-2/3 rounded bg-surface-3" />
							<div class="h-4 w-full rounded bg-surface-3" />
							<div class="h-4 w-1/2 rounded bg-surface-3" />
						</div>
					</div>
					<div class="h-12 w-40 rounded-xl bg-surface-3" />
					<div class="flex gap-3 border-0 border-b border-solid border-surface-4 pb-3">
						<div v-for="tab in 3" :key="tab" class="h-8 w-24 rounded-lg bg-surface-3" />
					</div>
					<div class="flex min-h-64 flex-col gap-4 rounded-2xl bg-surface-2 p-6">
						<div class="h-7 w-1/2 rounded bg-surface-3" />
						<div v-for="line in 6" :key="line" class="h-4 w-full rounded bg-surface-3" />
						<div class="h-4 w-2/3 rounded bg-surface-3" />
					</div>
				</div>
			</template>
		</div>
	</div>
</template>

<script setup lang="ts">
import { Button, commonMessages, useVIntl } from '@modrinth/ui'

const { formatMessage } = useVIntl()

defineProps<{
	splitViewActive: boolean
	failed: boolean
	errorMessage: string
}>()

defineEmits<{
	retry: []
}>()
</script>
