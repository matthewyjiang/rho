import { defineCollection } from 'astro:content'
import { glob } from 'astro/loaders'
import { docsSchema } from '@astrojs/starlight/schema'

// Pages stay at their repo paths (docs/*.md, docs/<section>/*.md) instead of
// Starlight's src/content/docs, because code, scripts and AGENTS.md files link
// to those paths. The id is the path itself, so `sdk/release-notes-1.0.md`
// keeps its dot (the default id would slugify it to `release-notes-10`).
export const collections = {
  docs: defineCollection({
    loader: glob({
      base: '.',
      pattern: ['**/*.md', '!src/**', '!dist/**', '!public/**', '!node_modules/**'],
      generateId: ({ entry }) => entry.replace(/\.md$/, '').replace(/\/index$/, ''),
    }),
    schema: docsSchema(),
  }),
}
