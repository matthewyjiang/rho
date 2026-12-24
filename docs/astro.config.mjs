import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { defineConfig } from 'astro/config'
import starlight from '@astrojs/starlight'
import { unified } from '@astrojs/markdown-remark'
import { sidebar } from './src/nav.ts'
import { site } from './src/site.ts'
import {
  remarkHeadingIds,
  remarkIncludes,
  remarkMermaid,
  remarkSiteLinks,
} from './src/markdown/vitepress-compat.mjs'
import { rehypeTableScroll } from './src/theme/table-scroll.mjs'

const docsDir = path.dirname(fileURLToPath(import.meta.url))
const repoRoot = path.resolve(docsDir, '..')
const base = '/rho'
const installScripts = ['install.sh', 'install.ps1']

/** Serve scripts/install.* at the site root (for example /rho/install.sh), byte for byte. */
function installScriptsIntegration() {
  const scriptPath = (name) => path.join(repoRoot, 'scripts', name)
  return {
    name: 'rho-install-scripts',
    hooks: {
      'astro:server:setup': ({ server }) => {
        server.middlewares.use((req, res, next) => {
          // Vite may strip the base before this runs, so accept both forms.
          const pathname = (req.url ?? '').split('?')[0]
          const name = installScripts.find((script) =>
            [`/${script}`, `${base}/${script}`].includes(pathname),
          )
          if (!name) return next()
          res.setHeader('Content-Type', 'text/plain; charset=utf-8')
          res.setHeader('Cache-Control', 'no-cache')
          res.end(fs.readFileSync(scriptPath(name)))
        })
      },
      'astro:build:done': ({ dir }) => {
        for (const name of installScripts) {
          fs.copyFileSync(scriptPath(name), path.join(fileURLToPath(dir), name))
        }
      },
    },
  }
}

/**
 * Move folder index pages (`providers/index.md`, built as `providers.html`)
 * to `providers/index.html`, where VitePress served them as `/rho/providers/`.
 * Runs before Starlight's Pagefind step so search indexes the final paths.
 */
function indexPagesIntegration() {
  return {
    name: 'rho-index-pages',
    hooks: {
      'astro:build:done': ({ dir }) => {
        const dist = fileURLToPath(dir)
        const pages = fs.globSync('*/**/index.md', { cwd: docsDir, exclude: ['src/**', 'dist/**', 'public/**', 'node_modules/**'] })
        for (const page of pages) {
          const folder = path.dirname(page)
          fs.renameSync(path.join(dist, `${folder}.html`), path.join(dist, folder, 'index.html'))
        }
      },
    },
  }
}

export default defineConfig({
  site: 'https://matthewyjiang.github.io',
  base,
  // Pages render to `installation.html` and link as `/rho/installation`, the
  // URLs the old VitePress build (`cleanUrls`) served. GitHub Pages answers
  // both forms from the one file. Folder index pages: see indexPagesIntegration.
  trailingSlash: 'ignore',
  build: { format: 'preserve' },
  markdown: {
    processor: unified({
      // VitePress left quotes and dashes as written.
      smartypants: false,
      remarkPlugins: [
        remarkIncludes,
        remarkHeadingIds,
        remarkMermaid,
        [remarkSiteLinks, { base, contentDir: docsDir }],
      ],
      rehypePlugins: [rehypeTableScroll],
    }),
  },
  // Lets src/routeData.ts find page files for their git dates and the
  // homepage read crates/rho/Cargo.toml.
  vite: { define: { 'import.meta.env.RHO_DOCS_DIR': JSON.stringify(docsDir) } },
  integrations: [
    installScriptsIntegration(),
    indexPagesIntegration(),
    starlight({
      title: site.title,
      favicon: `/${site.mark.light}`,
      description: site.description,
      // The top bar draws its own GitHub link; this one shows in the mobile menu.
      social: [{ icon: 'github', label: 'GitHub', href: site.repo }],
      editLink: { baseUrl: `${site.repo}/edit/main/docs/` },
      lastUpdated: true,
      expressiveCode: {
        // Keep a leading `# file` comment in the code, as VitePress did.
        frames: { extractFileNameFromCode: false },
        themes: ['github-dark-default', 'github-light-default'],
        styleOverrides: {
          borderRadius: 'var(--r-panel)',
          codeFontFamily: 'var(--font-mono)',
          uiFontFamily: 'var(--font-sans)',
        },
      },
      tableOfContents: { minHeadingLevel: 2, maxHeadingLevel: 3 },
      // Pages live in docs/ itself, not src/content/docs, so Starlight's
      // asides and heading links must be told to process them.
      markdown: { processedDirs: ['.'] },
      sidebar,
      routeMiddleware: './src/routeData.ts',
      // The shared theme (docs/src/theme/, see DESIGN.md).
      customCss: [
        './src/theme/fonts.css',
        './src/theme/tokens.css',
        './src/theme/theme.css',
      ],
      components: {
        Header: './src/theme/components/Header.astro',
        MarkdownContent: './src/theme/components/MarkdownContent.astro',
        PageTitle: './src/theme/components/PageTitle.astro',
        ThemeProvider: './src/theme/components/ThemeProvider.astro',
        ThemeSelect: './src/theme/components/ThemeToggle.astro',
      },
    }),
  ],
})
