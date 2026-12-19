<template>
	<div aria-hidden="true" class="flex flex-col gap-6 motion-safe:animate-pulse">
		<div v-for="section in 3" :key="section" class="flex flex-col gap-2">
			<div class="h-7 w-40 rounded bg-surface-3" />
			<div class="grid grid-cols-3 gap-3 min-[1300px]:grid-cols-4 min-[1750px]:grid-cols-5 min-[2050px]:grid-cols-6">
				<div
					v-for="card in 6"
					:key="card"
					class="aspect-[31/40] w-full rounded-[20px] bg-surface-3"
				/>
			</div>
		</div>
	</div>
</template>
