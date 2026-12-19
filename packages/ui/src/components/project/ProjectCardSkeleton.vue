<script setup lang="ts">
withDefaults(
	defineProps<{
		layout?: 'list' | 'grid'
	}>(),
	{
		layout: 'list',
	},
)
</script>

<template>
	<div class="project-card-skeleton w-full min-w-0" aria-hidden="true">
		<div class="overflow-hidden rounded-2xl border border-solid border-surface-4 bg-surface-3">
			<div v-if="layout === 'grid'" class="aspect-[2/1] bg-surface-4" />
			<div
				class="skeleton-content gap-3 p-4 motion-safe:animate-pulse"
				:class="layout === 'grid' ? 'skeleton-grid' : 'skeleton-list'"
			>
				<div class="skeleton-icon shrink-0 rounded-2xl bg-surface-4" />
				<div class="skeleton-info flex min-w-0 flex-col gap-2">
					<div class="h-6 w-3/5 rounded bg-surface-4" />
					<div class="h-4 w-full rounded bg-surface-4" />
					<div class="h-4 w-4/5 rounded bg-surface-4" />
				</div>
				<div class="skeleton-actions h-8 w-28 rounded-lg bg-surface-4" />
				<div class="skeleton-tags flex gap-2 overflow-hidden">
					<div class="h-5 w-16 shrink-0 rounded-full bg-surface-4" />
					<div class="h-5 w-20 shrink-0 rounded-full bg-surface-4" />
				</div>
				<div class="skeleton-stats flex gap-2">
					<div class="h-4 w-20 rounded bg-surface-4" />
					<div class="h-4 w-16 rounded bg-surface-4" />
				</div>
			</div>
		</div>
	</div>
</template>

<style scoped>
.project-card-skeleton {
	container-type: inline-size;
}

.skeleton-content {
	display: grid;
}

.skeleton-list {
	min-height: 100px;
	grid-template:
		'icon info actions' auto
		'icon info stats' 1fr
		'icon tags stats' auto / auto minmax(0, 1fr) auto;
}

.skeleton-icon {
	grid-area: icon;
	width: 100px;
	height: 100px;
}

.skeleton-info {
	grid-area: info;
}

.skeleton-actions {
	grid-area: actions;
}

.skeleton-tags {
	grid-area: tags;
}

.skeleton-stats {
	grid-area: stats;
}

.skeleton-list .skeleton-actions,
.skeleton-list .skeleton-stats {
	justify-self: end;
}

.skeleton-grid {
	grid-template:
		'icon info' 96px
		'actions actions' auto
		'tags tags' auto
		'stats stats' auto / auto minmax(0, 1fr);
}

.skeleton-grid .skeleton-icon {
	width: 96px;
	height: 96px;
}

@container (width < 850px) {
	.skeleton-icon,
	.skeleton-grid .skeleton-icon {
		width: 64px;
		height: 64px;
	}

	.skeleton-list {
		grid-template:
			'icon info actions' auto
			'icon info stats' 1fr
			'tags tags stats' auto / auto minmax(0, 1fr) auto;
	}
}

@container (width < 550px) {
	.skeleton-list {
		grid-template:
			'icon info' auto
			'tags tags' auto
			'stats stats' auto
			'actions actions' auto / auto minmax(0, 1fr);
	}

	.skeleton-list .skeleton-actions,
	.skeleton-list .skeleton-stats {
		justify-self: start;
	}
}
</style>
