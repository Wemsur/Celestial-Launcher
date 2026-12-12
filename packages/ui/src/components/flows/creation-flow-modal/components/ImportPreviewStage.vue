<template>
	<div class="flex flex-col gap-4">
		<p class="m-0 text-secondary">以下为数据库中的全部实例，只读预览，不需要勾选。确认后逐项原地接入；异常项会在结果中报告，不会静默跳过。</p>
		<div v-for="source in sources" :key="source.sourceId" class="flex flex-col gap-3">
			<p class="m-0 break-all text-sm text-secondary">数据库：{{ source.databasePath }}<br />游戏数据根：{{ source.path }}<br />将注册并激活其 profiles 版本库。</p>
			<p v-if="!source.instances.length" class="m-0 text-secondary">数据库中没有实例。</p>
			<div v-for="(instance, index) in source.instances" :key="`${instance.id}-${index}`" class="rounded-2xl bg-surface-3 p-3">
				<span class="font-semibold text-contrast">{{ instance.name }}</span>
				<p class="m-0 text-sm text-secondary">{{ instance.gameVersion ?? '未知版本' }} · {{ instance.loader ?? '未知加载器' }} {{ instance.loaderVersion ?? '' }}</p>
				<p v-for="issue in instance.issues" :key="issue" class="m-0 text-sm" :class="instance.importable ? 'text-secondary' : 'text-red'">{{ issue }}</p>
				<span class="text-xs" :class="instance.importable ? 'text-green' : 'text-red'">{{ instance.importable ? '可原地接入' : '无法接入，将报告失败' }}</span>
			</div>
		</div>
		<p class="m-0 text-sm text-secondary">不复制、移动或重命名实例；仅新增 Celestial instance.json。保留现有兼容 sidecar 与有效整合包关联，不覆盖冲突文件。两个启动器共享这些实例，任意一方修改或删除都会影响另一方。</p>
	</div>
</template>

<script setup lang="ts">
import { computed } from 'vue'

import { injectCreationFlowContext } from '../creation-flow-context'

const ctx = injectCreationFlowContext()
const sources = computed(() => ctx.importLaunchers.value.filter((source) => source.launcherType === 'Modrinth'))
</script>
