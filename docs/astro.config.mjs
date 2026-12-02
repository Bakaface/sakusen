// @ts-check
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import starlightLinksValidator from 'starlight-links-validator';
import starlightLlmsTxt from 'starlight-llms-txt';
import { artifactDark, artifactLight } from './src/styles/code-themes.mjs';

export default defineConfig({
  site: 'https://sakusen.pages.dev',
  integrations: [
    starlight({
      title: 'Sakusen',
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
            'Every page is also available as Markdown: replace the trailing slash of its URL with `.md`, for example https://sakusen.pages.dev/guides/tracks.md (the home page is /index.md).',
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
