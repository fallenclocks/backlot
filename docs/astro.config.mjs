import fs from 'node:fs';
import { defineConfig } from 'astro/config';
import starlight from '@astrojs/starlight';
import starlightLinksValidator from 'starlight-links-validator';
import remarkMermaid from './scripts/remark-mermaid.mjs';

const metrics = JSON.parse(
  fs.readFileSync(new URL('./src/data/metrics.json', import.meta.url), 'utf8'),
);

export default defineConfig({
  site: 'https://backlot-docs.clocks.workers.dev',
  markdown: {
    remarkPlugins: [remarkMermaid],
  },
  integrations: [
    starlight({
      title: 'Backlot',
      description:
        'Open-source single-player animation, biomechanics & living-world modding platform for Red Dead Redemption 2 (testbed) & GTA VI.',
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
            { label: 'Skyrim Preview in Story Mode', slug: 'start/skyrim-preview' },
            { label: 'Player Troubleshooting', slug: 'start/troubleshooting' },
            { label: 'Your First Mod in 5 Minutes', slug: 'start/quickstart-first-mod' },
            { label: 'Packaging & Publishing Your Mod', slug: 'start/packaging-your-mod' },
          ],
        },
        {
          label: 'Animators & Custom Bodies',
          items: [
            { label: 'Review your first pair', slug: 'animators/first-pair' },
            { label: '1. Animator & Pack Guide', slug: 'animators/animator-guide' },
            { label: '2. Blender, Overrides & Layers', slug: 'animators/blender-and-overrides' },
            { label: '3. Lint, Audit & Studio', slug: 'animators/lint-and-audit-reference' },
            { label: '4. Body & Wardrobe Profiles', slug: 'animators/body-wardrobe-override-guide' },
            { label: '5. Custom Body Framework (V2.1)', slug: 'animators/custom-body-framework-guide' },
            { label: '6. Custom Body & Morph Contract', slug: 'animators/custom-body-and-morph-contract' },
            { label: '7. Blender Rig & Export Spec', slug: 'animators/blender-rig-spec' },
          ],
        },
        {
          label: 'Plugins & Scripting',
          items: [
            {
              label: 'Plugin SDK Guide',
              slug: 'plugins/plugin-sdk-guide',
              badge: { text: metrics.abiVersion, variant: 'tip' },
            },
            {
              label: 'Lua 5.4 API Reference',
              slug: 'plugins/lua-api-reference',
              badge: { text: `${metrics.luaHostApis} APIs`, variant: 'note' },
            },
            {
              label: 'Lua 5.4 Modder Cookbook',
              slug: 'plugins/lua-cookbook',
              badge: { text: '14 Recipes', variant: 'success' },
            },
            { label: 'RAGE World Primitives SDK', slug: 'plugins/rage-world-primitives-sdk' },
          ],
        },
        {
          label: 'Reference',
          items: [
            { label: 'Project Status Matrix', slug: 'reference/status' },
            { label: 'Binary Formats (.bclip / .bsdf / .bmesh)', slug: 'reference/binary-formats' },
            { label: 'AI Agent Index & Schemas', slug: 'reference/ai-and-schemas' },
            { label: 'Glossary', slug: 'reference/glossary' },
          ],
        },
        {
          label: 'Architecture & Contributing',
          items: [
            { label: 'Contributor Guide & Crate Map', slug: 'contributing/getting-started' },
            { label: 'Live QA Guide (RDR2)', slug: 'start/live-qa-guide' },
            { label: 'Universal Architecture', slug: 'contributing/architecture' },
            { label: 'Roadmap & Stage Tracker', slug: 'contributing/roadmap' },
            { label: 'Discovery Playbook (RAGE 8/9)', slug: 'contributing/discovery-playbook' },
            { label: 'Native Deformation (VS2)', slug: 'contributing/native-deformation-and-rendering' },
            { label: 'Publishing & Release Plan', slug: 'contributing/publishing' },
          ],
        },
      ],
    }),
  ],
});
