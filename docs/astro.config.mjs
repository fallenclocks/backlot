import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import starlightLinksValidator from 'starlight-links-validator';
import remarkMermaid from './scripts/remark-mermaid.mjs';

export default defineConfig({
  site: 'https://backlot-docs.clocks.workers.dev',
  markdown: {
    remarkPlugins: [remarkMermaid],
  },
  integrations: [
    starlight({
      title: 'Backlot',
      description:
        'Open-source single-player animation, biomechanics & living-world modding platform for RAGE 8 / GTA VI (RAGE 9).',
      customCss: ['./src/styles/custom.css'],
      editLink: {
        baseUrl: 'https://github.com/fallenclocks/backlot/edit/main/docs/',
      },
      social: [
        {
          icon: 'github',
          label: 'GitHub',
          href: 'https://github.com/fallenclocks/backlot',
        },
      ],
      components: {
        Footer: './src/components/FooterWithMermaid.astro',
      },
      plugins: [
        starlightLinksValidator({
          exclude: ['/llms.txt', '/llms-full.txt', '/schemas/*'],
        }),
      ],
      sidebar: [
        {
          label: 'Start Here',
          items: [
            { label: 'Player & Modpack Guide', slug: 'start/player-guide' },
            { label: 'Your First Mod in 5 Minutes', slug: 'start/quickstart-first-mod' },
            { label: 'Live QA Guide', slug: 'start/live-qa-guide' },
            { label: 'Troubleshooting', slug: 'start/troubleshooting' },
          ],
        },
        {
          label: 'Animators & Custom Bodies',
          items: [
            { label: 'Animator & Pack Guide', slug: 'animators/animator-guide' },
            { label: 'Blender, Overrides & Layers', slug: 'animators/blender-and-overrides' },
            { label: 'Lint & Audit Reference', slug: 'animators/lint-and-audit-reference' },
            { label: 'Body & Wardrobe Overrides', slug: 'animators/body-wardrobe-override-guide' },
            { label: 'Custom Body Framework (V2.1)', slug: 'animators/custom-body-framework-guide' },
            { label: 'Blender Rig & Export Spec', slug: 'animators/blender-rig-spec' },
            { label: 'Custom Body & Morph Contract', slug: 'animators/custom-body-and-morph-contract' },
          ],
        },
        {
          label: 'Plugins & Scripting',
          items: [
            {
              label: 'Plugin SDK Guide',
              slug: 'plugins/plugin-sdk-guide',
              badge: { text: 'v0.12', variant: 'tip' },
            },
            {
              label: 'Lua 5.4 API Reference',
              slug: 'plugins/lua-api-reference',
              badge: { text: '93 APIs', variant: 'note' },
            },
            {
              label: 'Lua 5.4 Modder Cookbook',
              slug: 'plugins/lua-cookbook',
              badge: { text: '11 Recipes', variant: 'success' },
            },
            { label: 'RAGE World Primitives SDK', slug: 'plugins/rage-world-primitives-sdk' },
          ],
        },
        {
          label: 'Reference',
          items: [
            { label: 'Project Status Matrix', slug: 'reference/status' },
            { label: 'AI Agent Index & Schemas', slug: 'reference/ai-and-schemas' },
            { label: 'Glossary', slug: 'reference/glossary' },
          ],
        },
        {
          label: 'Architecture & Contributing',
          items: [
            { label: 'Universal Architecture', slug: 'contributing/architecture' },
            { label: 'Discovery Playbook (RAGE 8/9)', slug: 'contributing/discovery-playbook' },
            { label: 'Native Deformation (VS2)', slug: 'contributing/native-deformation-and-rendering' },
            { label: 'Roadmap & Stage Tracker', slug: 'contributing/roadmap' },
            { label: 'Publishing & Release Plan', slug: 'contributing/publishing' },
          ],
        },
      ],
    }),
  ],
});
