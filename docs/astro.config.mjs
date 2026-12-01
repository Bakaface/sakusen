// @ts-check
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import starlightLinksValidator from 'starlight-links-validator';

export default defineConfig({
  site: 'https://sakusen.pages.dev',
  integrations: [
    starlight({
      title: 'Sakusen',
      // Starlight's own 404 route warns at build time whether or not a docs/404 entry exists.
      disable404Route: true,
      plugins: [starlightLinksValidator()],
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
