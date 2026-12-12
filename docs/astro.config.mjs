// @ts-check
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import starlightLinksValidator from 'starlight-links-validator';
import starlightLlmsTxt from 'starlight-llms-txt';
import { artifactDark, artifactLight } from './src/styles/code-themes.mjs';

export default defineConfig({
  site: 'https://sakusen.cc',
  integrations: [
    starlight({
      title: 'Sakusen',
      logo: { light: './src/assets/logo-light.svg', dark: './src/assets/logo-dark.svg', alt: 'Sakusen' },
      favicon: '/favicon.svg',
      // Starlight's own 404 route warns at build time whether or not a docs/404 entry exists.
      disable404Route: true,
      customCss: ['./src/styles/artifact.css'],
      expressiveCode: {
        themes: [artifactDark, artifactLight],
        useStarlightUiThemeColors: true,
        styleOverrides: {
          borderRadius: '6px',
          borderColor: 'var(--a-rule)',
          codePaddingBlock: '0.9rem',
          codePaddingInline: '1.1rem',
          codeLineHeight: '1.55',
        },
      },
      plugins: [
        starlightLinksValidator(),
        starlightLlmsTxt({
          description:
            'Sakusen is a local-first orchestrator for coding agents: it runs the agent CLI you bring on your own machine, gives each task its own git worktree and branch, and drives it through the workflow you define in .sakusen.yml.',
          details:
            'Every page is also available as Markdown: replace the trailing slash of its URL with `.md`, for example https://sakusen.cc/guides/tracks.md (the home page is /index.md).',
          // Page ids drop a trailing `/index`, and `dir/**` also matches `dir` itself.
          customSets: [
            {
              label: 'Getting started and concepts',
              paths: ['start/**', 'concepts/**'],
              description:
                'installing Sakusen, running a first task and a first workflow, and how Sakusen works: task lifecycle, workflows and steps, agents and sessions, worktrees and branches, tracks and routines, config resolution and design principles',
            },
            {
              label: 'Guides',
              paths: ['guides/**'],
              description:
                'task-focused how-to recipes: configuring agents (Claude Code, other agent CLIs, variants and aliases), workflows (loops, human gates, step output, fanout, best-of-N, dynamic workflows), worktrees, task branches, merging, chaining tasks, agents spawning tasks, tracks, routines, multiple projects, notifications and troubleshooting',
            },
            {
              label: 'Configuration reference',
              paths: ['reference/config/**'],
              description:
                'every `.sakusen.yml` key (agents, workflows, git, retry, tracks, routines, notify, summarizer, removed keys) with its type, default, effect and an example',
            },
            {
              label: 'CLI, MCP and runtime reference',
              paths: [
                'reference',
                'reference/cli/**',
                'reference/mcp-tools',
                'reference/agent-environment',
                'reference/template-variables',
                'reference/task-statuses',
                'reference/tui-keys',
                'reference/files-and-paths',
              ],
              description:
                'every `sakusen` CLI command and its flags, the MCP tools agents call, the environment variables an agent step receives, template variables, task statuses, TUI keys, and the files and paths Sakusen reads and writes',
            },
          ],
        }),
      ],
      sidebar: [
        { label: 'Tutorials', items: [{ autogenerate: { directory: 'start' } }] },
        { label: 'Guides', items: [{ autogenerate: { directory: 'guides' } }] },
        { label: 'Concepts', items: [{ autogenerate: { directory: 'concepts' } }] },
        { label: 'Reference', items: [{ autogenerate: { directory: 'reference' } }] },
        { label: 'Project', items: [{ autogenerate: { directory: 'project' } }] },
      ],
    }),
  ],
});
