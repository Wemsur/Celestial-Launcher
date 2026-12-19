import type { Meta, StoryObj } from '@storybook/vue3-vite'

import ProjectCardList from '../../components/project/ProjectCardList.vue'
import ProjectCardSkeleton from '../../components/project/ProjectCardSkeleton.vue'
import { useVIntl } from '../../composables/i18n'
import { commonMessages } from '../../utils/common-messages'

const meta = {
	title: 'Base/ProjectCardSkeleton',
	component: ProjectCardSkeleton,
	argTypes: {
		layout: { control: 'radio', options: ['list', 'grid'] },
	},
	args: {
		layout: 'list',
	},
	render: (args) => ({
		components: { ProjectCardList, ProjectCardSkeleton },
		setup() {
			const { formatMessage } = useVIntl()
			return { args, commonMessages, formatMessage }
		},
		template: `
			<section aria-busy="true">
				<span class="sr-only" role="status">{{ formatMessage(commonMessages.loadingLabel) }}</span>
				<ProjectCardList :layout="args.layout" aria-hidden="true">
					<ProjectCardSkeleton v-for="index in 6" :key="index" v-bind="args" />
				</ProjectCardList>
			</section>
		`,
	}),
} satisfies Meta<typeof ProjectCardSkeleton>

export default meta
type Story = StoryObj<typeof meta>

export const List: Story = {}

export const Grid: Story = {
	args: {
		layout: 'grid',
	},
}

export const NarrowList: Story = {
	decorators: [
		(story) => ({
			components: { story },
			template: '<div class="w-full max-w-[28rem]"><story /></div>',
		}),
	],
}
