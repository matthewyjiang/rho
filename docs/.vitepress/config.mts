import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { withMermaid } from 'vitepress-plugin-mermaid'
import type { DefaultTheme, UserConfig } from 'vitepress'
import type { Plugin as VitePlugin } from 'vite'

const configDir = path.dirname(fileURLToPath(import.meta.url))
const repoRoot = path.resolve(configDir, '../..')
const installScripts = ['install.sh', 'install.ps1'] as const

type MarkdownIt = Parameters<NonNullable<NonNullable<UserConfig['markdown']>['config']>>[0]

/**
 * Render raw HTML in the changelog pages as text. Release Please copies commit
 * prose such as `Vec<ContentBlock>` into the crate changelogs unescaped, and
 * Vue would otherwise compile it as an unclosed element and fail the build.
 */
function escapeChangelogHtml(md: MarkdownIt) {
  for (const rule of ['html_inline', 'html_block'] as const) {
    const render = md.renderer.rules[rule]
    md.renderer.rules[rule] = (tokens, idx, options, env, self) =>
      /(^|\/)changelog\.md$/.test(env.relativePath ?? '')
        ? md.utils.escapeHtml(tokens[idx].content)
        : render!(tokens, idx, options, env, self)
  }
}

/** Serve scripts/install.* at the docs site root (for example /rho/install.sh). */
function installScriptsPlugin(): VitePlugin {
  const scriptPath = (name: (typeof installScripts)[number]) =>
    path.join(repoRoot, 'scripts', name)

  const matchScript = (url: string | undefined) => {
    const pathname = (url ?? '').split('?')[0] ?? ''
    return installScripts.find(
      (name) => pathname === `/${name}` || pathname.endsWith(`/${name}`),
    )
  }

  return {
    name: 'rho-install-scripts',
    configureServer(server) {
      server.middlewares.use((req, res, next) => {
        const name = matchScript(req.url)
        if (!name) {
          next()
          return
        }

        res.statusCode = 200
        res.setHeader('Content-Type', 'text/plain; charset=utf-8')
        res.setHeader('Cache-Control', 'no-cache')
        res.end(fs.readFileSync(scriptPath(name)))
      })
    },
    writeBundle(options) {
      if (!options.dir) {
        return
      }

      for (const name of installScripts) {
        fs.copyFileSync(scriptPath(name), path.join(options.dir, name))
      }
    },
  }
}

const providerItems: DefaultTheme.SidebarItem[] = [
  { text: 'OpenAI', link: '/providers/openai' },
  { text: 'OpenAI (Codex OAuth)', link: '/providers/openai-codex' },
  { text: 'OpenAI-compatible hosts', link: '/providers/openai-compatible' },
  { text: 'Anthropic', link: '/providers/anthropic' },
  { text: 'Google Gemini', link: '/providers/google-gemini' },
  { text: 'GitHub Copilot', link: '/providers/github-copilot' },
  { text: 'Ollama', link: '/providers/ollama' },
  { text: 'Ollama Cloud', link: '/providers/ollama-cloud' },
  { text: 'OpenRouter', link: '/providers/openrouter' },
  { text: 'Poolside', link: '/providers/poolside' },
  { text: 'Moonshot and Kimi Code', link: '/providers/moonshot-kimi' },
  { text: 'Qwen Token Plan', link: '/providers/qwen-token-plan' },
  { text: 'Meta', link: '/providers/meta' },
  { text: 'MiniMax', link: '/providers/minimax' },
  { text: 'Mistral AI', link: '/providers/mistral' },
  { text: 'TypeSafe', link: '/providers/typesafe' },
  { text: 'OpenCode Go', link: '/providers/opencode-go' },
  { text: 'OpenCode Zen', link: '/providers/opencode-zen' },
  { text: 'SpaceXSI', link: '/providers/xai' },
]

const appSidebar: DefaultTheme.SidebarItem[] = [
  {
    text: 'Start',
    items: [
      { text: 'Overview', link: '/' },
      { text: 'Getting started', link: '/getting-started' },
      { text: 'Installation', link: '/installation' },
      { text: 'Upgrading to Rho 3', link: '/upgrading-to-3' },
      { text: 'Authentication and models', link: '/authentication-and-models' },
      {
        text: 'Providers',
        collapsed: true,
        items: [
          { text: 'Provider index', link: '/providers/' },
          ...providerItems,
        ],
      },
    ],
  },
  {
    text: 'Use Rho',
    items: [
      {
        text: 'Interactive TUI',
        collapsed: true,
        items: [
          { text: 'Overview', link: '/interactive-tui' },
          { text: 'Activity rail', link: '/interactive-tui/activity' },
          { text: 'Attachments', link: '/interactive-tui/attachments' },
          { text: 'Transcript display', link: '/interactive-tui/transcript' },
          { text: 'Theme', link: '/interactive-tui/theme' },
          { text: 'Mermaid diagrams', link: '/interactive-tui/mermaid' },
          { text: 'Math rendering', link: '/interactive-tui/math' },
        ],
      },
      { text: 'Inline shell', link: '/inline-shell' },
      { text: 'Automation and CLI', link: '/automation-cli' },
      {
        text: 'Workflows',
        collapsed: true,
        items: [
          { text: 'Overview', link: '/workflows' },
          { text: 'Authoring', link: '/workflows/authoring' },
          { text: 'Runtime', link: '/workflows/runtime' },
        ],
      },
      { text: 'Sessions', link: '/sessions' },
      {
        text: 'Daemon',
        collapsed: true,
        items: [
          { text: 'Overview', link: '/daemon' },
          { text: 'Bridge setup', link: '/bridge' },
          { text: 'Push notifications', link: '/push' },
          { text: 'MCP server', link: '/mcp-server' },
          { text: 'Protocol', link: '/protocol' },
        ],
      },
      {
        text: 'Integrations',
        collapsed: true,
        items: [
          { text: 'Overview', link: '/integrations' },
          { text: 'Herdr', link: '/integrations/herdr' },
          { text: 'RTK', link: '/integrations/rtk' },
          { text: 'Model Context Protocol', link: '/integrations/mcp' },
          { text: 'OpenAPI', link: '/integrations/openapi' },
          {
            text: 'Agent Client Protocol',
            collapsed: true,
            items: [
              { text: 'Overview', link: '/integrations/acp' },
              { text: 'T3 Code', link: '/integrations/acp/t3-code' },
              { text: 'Host reference', link: '/integrations/acp/reference' },
            ],
          },
          { text: 'Agent Plugins', link: '/integrations/plugins' },
          { text: 'Grok Bot', link: '/integrations/grok-bot' },
          { text: 'Community', link: '/integrations/community' },
        ],
      },
    ],
  },
  {
    text: 'Customize',
    items: [
      {
        text: 'Configuration',
        collapsed: true,
        items: [
          { text: 'Overview', link: '/configuration' },
          { text: 'Permission modes', link: '/configuration/permissions' },
          { text: 'Advisor mode', link: '/configuration/advisor-mode' },
          { text: 'Model prompts', link: '/configuration/model-prompts' },
          { text: 'Web search', link: '/configuration/web-search' },
          { text: 'Auto compaction', link: '/configuration/compaction' },
          { text: 'Full example', link: '/configuration/full-example' },
        ],
      },
      {
        text: 'Tools and workspace',
        collapsed: true,
        items: [
          { text: 'Overview', link: '/tools-workspace' },
          { text: 'Edit formats', link: '/tools-workspace/edit-format' },
          { text: 'Search tools', link: '/tools-workspace/search' },
          { text: 'Documents and images', link: '/tools-workspace/documents-and-images' },
          { text: 'Web access', link: '/tools-workspace/web-access' },
          { text: 'Browser', link: '/tools-workspace/browser' },
          { text: 'Background processes', link: '/tools-workspace/background-processes' },
          { text: 'Codemode', link: '/tools-workspace/codemode' },
        ],
      },
      { text: 'Skills', link: '/skills' },
      {
        text: 'Hooks',
        collapsed: true,
        items: [
          { text: 'Overview', link: '/hooks' },
          { text: 'Protocol', link: '/hooks/protocol' },
        ],
      },
      {
        text: 'Subagents',
        collapsed: true,
        items: [
          { text: 'Overview', link: '/subagents' },
          { text: 'Definition schema', link: '/subagents/definition-schema' },
          { text: 'Binding and security', link: '/subagents/binding-and-security' },
          { text: 'Claude Code runtime', link: '/subagents/claude-cli' },
          { text: 'Antigravity runtime', link: '/subagents/antigravity' },
          { text: 'Attachment and artifacts', link: '/subagents/attachment-and-artifacts' },
        ],
      },
      { text: 'Usage ledger', link: '/usage-ledger' },
    ],
  },
  {
    text: 'Project',
    items: [
      { text: 'Development', link: '/development' },
      { text: 'App changelog', link: '/changelog' },
      { text: 'Rust SDK', link: '/sdk/' },
    ],
  },
]

const sdkSidebar: DefaultTheme.SidebarItem[] = [
  {
    text: 'SDK guide',
    items: [
      { text: 'Overview', link: '/sdk/' },
      { text: 'Installation and support', link: '/sdk/installation' },
      { text: 'Concepts and ownership', link: '/sdk/concepts' },
      { text: 'Providers', link: '/sdk/providers' },
      { text: 'Tools and capabilities', link: '/sdk/tools' },
      { text: 'Hooks', link: '/sdk/hooks' },
      { text: 'Decisions', link: '/sdk/decisions' },
      { text: 'Sessions and persistence', link: '/sdk/sessions-and-persistence' },
      { text: 'Events and cancellation', link: '/sdk/events-and-cancellation' },
      { text: 'Runtime boundary inputs', link: '/sdk/boundary-inputs' },
    ],
  },
  {
    text: 'Security',
    items: [
      { text: 'Security model', link: '/sdk/security' },
      { text: 'Threat model', link: '/sdk/threat-model' },
      { text: 'Redaction audit', link: '/sdk/redaction-audit' },
    ],
  },
  {
    text: 'Reference',
    collapsed: true,
    items: [
      { text: 'Compatibility contracts', link: '/sdk/compatibility' },
      { text: 'SDK changelog', link: '/sdk/changelog' },
    ],
  },
  {
    text: 'Rho app docs',
    items: [
      { text: 'Getting started', link: '/getting-started' },
      { text: 'Interactive TUI', link: '/interactive-tui' },
      { text: 'Automation and CLI', link: '/automation-cli' },
    ],
  },
]

export default withMermaid({
  title: 'Rho',
  description: 'A fast Rust agent harness with a small footprint and opinionated defaults.',
  base: '/rho/',
  cleanUrls: true,
  lastUpdated: true,
  appearance: true,
  mermaid: {
    securityLevel: 'strict',
    theme: 'neutral',
  },
  mermaidPlugin: {
    class: 'rho-mermaid',
  },
  markdown: {
    config: (md) => escapeChangelogHtml(md),
  },
  vite: {
    plugins: [installScriptsPlugin()],
    // mermaid >= 11.17 imports the CJS-only fastdom modules, which
    // vitepress-plugin-mermaid does not pre-bundle. Without this the dev
    // server serves raw CJS and the app fails to mount (blank page).
    optimizeDeps: {
      include: [
        'mermaid > fastdom',
        'mermaid > fastdom/extensions/fastdom-promised.js',
      ],
    },
  },
  themeConfig: {
    nav: [
      { text: 'Getting started', link: '/getting-started' },
      {
        text: 'Guide',
        items: [
          { text: 'Interactive TUI', link: '/interactive-tui' },
          { text: 'Automation and CLI', link: '/automation-cli' },
          { text: 'Workflows', link: '/workflows' },
          { text: 'Configuration', link: '/configuration' },
          { text: 'Tools and workspace', link: '/tools-workspace' },
          { text: 'Subagents', link: '/subagents' },
          { text: 'Sessions', link: '/sessions' },
          { text: 'Integrations', link: '/integrations' },
        ],
      },
      {
        text: 'Providers',
        items: [
          { text: 'Authentication and models', link: '/authentication-and-models' },
          { text: 'Provider index', link: '/providers/' },
          ...providerItems,
        ],
      },
      { text: 'Rust SDK', link: '/sdk/' },
      {
        text: 'Changelog',
        items: [
          { text: 'App changelog', link: '/changelog' },
          { text: 'SDK changelog', link: '/sdk/changelog' },
        ],
      },
    ],
    sidebar: {
      '/sdk/': sdkSidebar,
      '/': appSidebar,
    },
    socialLinks: [
      { icon: 'github', link: 'https://github.com/matthewyjiang/rho' },
    ],
    search: {
      provider: 'local',
    },
    editLink: {
      pattern: 'https://github.com/matthewyjiang/rho/edit/main/docs/:path',
      text: 'Edit this page on GitHub',
    },
    outline: {
      level: [2, 3],
    },
  },
})
