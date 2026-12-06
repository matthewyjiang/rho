// Rho's sidebar and top nav. Links are site paths without the `/rho` base.
//
// Starlight has one sidebar, but the site shows two: the SDK sidebar on
// `/sdk/` pages and the app sidebar everywhere else. Both go to Starlight as
// one list (`sidebar`); `src/routeData.ts` keeps the half `sidebarHalf` picks.

type Link = { label: string; link: string }
type Group = { label: string; collapsed?: boolean; items: SidebarItem[] }
type SidebarItem = Link | Group

const providerItems: Link[] = [
  { label: 'OpenAI', link: '/providers/openai' },
  { label: 'OpenAI (Codex OAuth)', link: '/providers/openai-codex' },
  { label: 'OpenAI-compatible hosts', link: '/providers/openai-compatible' },
  { label: 'Anthropic', link: '/providers/anthropic' },
  { label: 'Google Gemini', link: '/providers/google-gemini' },
  { label: 'GitHub Copilot', link: '/providers/github-copilot' },
  { label: 'Ollama', link: '/providers/ollama' },
  { label: 'Ollama Cloud', link: '/providers/ollama-cloud' },
  { label: 'OpenRouter', link: '/providers/openrouter' },
  { label: 'Poolside', link: '/providers/poolside' },
  { label: 'Moonshot and Kimi Code', link: '/providers/moonshot-kimi' },
  { label: 'Qwen Token Plan', link: '/providers/qwen-token-plan' },
  { label: 'Meta', link: '/providers/meta' },
  { label: 'MiniMax', link: '/providers/minimax' },
  { label: 'Mistral AI', link: '/providers/mistral' },
  { label: 'TypeSafe', link: '/providers/typesafe' },
  { label: 'OpenCode Go', link: '/providers/opencode-go' },
  { label: 'OpenCode Zen', link: '/providers/opencode-zen' },
  { label: 'SpaceXSI', link: '/providers/xai' },
]

export const appSidebar: Group[] = [
  {
    label: 'Start',
    items: [
      { label: 'Overview', link: '/' },
      { label: 'Getting started', link: '/getting-started' },
      { label: 'Installation', link: '/installation' },
      { label: 'Upgrading to Rho 3', link: '/upgrading-to-3' },
      { label: 'Authentication and models', link: '/authentication-and-models' },
      {
        label: 'Providers',
        collapsed: true,
        items: [{ label: 'Provider index', link: '/providers/' }, ...providerItems],
      },
    ],
  },
  {
    label: 'Use Rho',
    items: [
      {
        label: 'Interactive TUI',
        collapsed: true,
        items: [
          { label: 'Overview', link: '/interactive-tui' },
          { label: 'Activity rail', link: '/interactive-tui/activity' },
          { label: 'Attachments', link: '/interactive-tui/attachments' },
          { label: 'Transcript display', link: '/interactive-tui/transcript' },
          { label: 'Theme', link: '/interactive-tui/theme' },
          { label: 'Mermaid diagrams', link: '/interactive-tui/mermaid' },
          { label: 'Math rendering', link: '/interactive-tui/math' },
        ],
      },
      { label: 'Inline shell', link: '/inline-shell' },
      { label: 'Automation and CLI', link: '/automation-cli' },
      {
        label: 'Workflows',
        collapsed: true,
        items: [
          { label: 'Overview', link: '/workflows' },
          { label: 'Authoring', link: '/workflows/authoring' },
          { label: 'Runtime', link: '/workflows/runtime' },
        ],
      },
      { label: 'Sessions', link: '/sessions' },
      {
        label: 'Daemon',
        collapsed: true,
        items: [
          { label: 'Overview', link: '/daemon' },
          { label: 'Bridge setup', link: '/bridge' },
          { label: 'Push notifications', link: '/push' },
          { label: 'MCP server', link: '/mcp-server' },
          { label: 'Protocol', link: '/protocol' },
        ],
      },
      {
        label: 'Integrations',
        collapsed: true,
        items: [
          { label: 'Overview', link: '/integrations' },
          { label: 'Herdr', link: '/integrations/herdr' },
          { label: 'RTK', link: '/integrations/rtk' },
          { label: 'Model Context Protocol', link: '/integrations/mcp' },
          { label: 'OpenAPI', link: '/integrations/openapi' },
          {
            label: 'Agent Client Protocol',
            collapsed: true,
            items: [
              { label: 'Overview', link: '/integrations/acp' },
              { label: 'T3 Code', link: '/integrations/acp/t3-code' },
              { label: 'Host reference', link: '/integrations/acp/reference' },
            ],
          },
          { label: 'Agent Plugins', link: '/integrations/plugins' },
          { label: 'Grok Bot', link: '/integrations/grok-bot' },
          { label: 'Community', link: '/integrations/community' },
        ],
      },
    ],
  },
  {
    label: 'Customize',
    items: [
      {
        label: 'Configuration',
        collapsed: true,
        items: [
          { label: 'Overview', link: '/configuration' },
          { label: 'Permission modes', link: '/configuration/permissions' },
          { label: 'Advisor mode', link: '/configuration/advisor-mode' },
          { label: 'Model prompts', link: '/configuration/model-prompts' },
          { label: 'Web search', link: '/configuration/web-search' },
          { label: 'Auto compaction', link: '/configuration/compaction' },
          { label: 'Full example', link: '/configuration/full-example' },
        ],
      },
      {
        label: 'Tools and workspace',
        collapsed: true,
        items: [
          { label: 'Overview', link: '/tools-workspace' },
          { label: 'Edit formats', link: '/tools-workspace/edit-format' },
          { label: 'Search tools', link: '/tools-workspace/search' },
          { label: 'Documents and images', link: '/tools-workspace/documents-and-images' },
          { label: 'Web access', link: '/tools-workspace/web-access' },
          { label: 'Browser', link: '/tools-workspace/browser' },
          { label: 'Background processes', link: '/tools-workspace/background-processes' },
          { label: 'Codemode', link: '/tools-workspace/codemode' },
        ],
      },
      { label: 'Skills', link: '/skills' },
      {
        label: 'Hooks',
        collapsed: true,
        items: [
          { label: 'Overview', link: '/hooks' },
          { label: 'Protocol', link: '/hooks/protocol' },
        ],
      },
      {
        label: 'Subagents',
        collapsed: true,
        items: [
          { label: 'Overview', link: '/subagents' },
          { label: 'Definition schema', link: '/subagents/definition-schema' },
          { label: 'Binding and security', link: '/subagents/binding-and-security' },
          { label: 'Claude Code runtime', link: '/subagents/claude-cli' },
          { label: 'Antigravity runtime', link: '/subagents/antigravity' },
          { label: 'Attachment and artifacts', link: '/subagents/attachment-and-artifacts' },
        ],
      },
      { label: 'Usage ledger', link: '/usage-ledger' },
    ],
  },
  {
    label: 'Project',
    items: [
      { label: 'Development', link: '/development' },
      { label: 'App changelog', link: '/changelog' },
      { label: 'Rust SDK', link: '/sdk/' },
    ],
  },
]

export const sdkSidebar: Group[] = [
  {
    label: 'SDK guide',
    items: [
      { label: 'Overview', link: '/sdk/' },
      { label: 'Installation and support', link: '/sdk/installation' },
      { label: 'Concepts and ownership', link: '/sdk/concepts' },
      { label: 'Providers', link: '/sdk/providers' },
      { label: 'Tools and capabilities', link: '/sdk/tools' },
      { label: 'Hooks', link: '/sdk/hooks' },
      { label: 'Decisions', link: '/sdk/decisions' },
      { label: 'Sessions and persistence', link: '/sdk/sessions-and-persistence' },
      { label: 'Events and cancellation', link: '/sdk/events-and-cancellation' },
      { label: 'Runtime boundary inputs', link: '/sdk/boundary-inputs' },
    ],
  },
  {
    label: 'Security',
    items: [
      { label: 'Security model', link: '/sdk/security' },
      { label: 'Threat model', link: '/sdk/threat-model' },
      { label: 'Redaction audit', link: '/sdk/redaction-audit' },
    ],
  },
  {
    label: 'Reference',
    collapsed: true,
    items: [
      { label: 'Compatibility contracts', link: '/sdk/compatibility' },
      { label: 'SDK changelog', link: '/sdk/changelog' },
    ],
  },
  {
    label: 'Rho app docs',
    items: [
      { label: 'Getting started', link: '/getting-started' },
      { label: 'Interactive TUI', link: '/interactive-tui' },
      { label: 'Automation and CLI', link: '/automation-cli' },
    ],
  },
]

/** Both sidebars, app first, as Starlight's `sidebar` config. */
export const sidebar = [...appSidebar, ...sdkSidebar]

/**
 * The entries of Starlight's built `sidebar` that a page shows, by the page's
 * content id (`sdk`, `sdk/installation`, `installation`).
 */
export function sidebarHalf<T>(entries: T[], pageId: string): T[] {
  const sdk = pageId === 'sdk' || pageId.startsWith('sdk/')
  return sdk ? entries.slice(appSidebar.length) : entries.slice(0, appSidebar.length)
}

export type NavItem = Link | { label: string; items: Link[] }

export const topNav: NavItem[] = [
  { label: 'Getting started', link: '/getting-started' },
  {
    label: 'Guide',
    items: [
      { label: 'Interactive TUI', link: '/interactive-tui' },
      { label: 'Automation and CLI', link: '/automation-cli' },
      { label: 'Workflows', link: '/workflows' },
      { label: 'Configuration', link: '/configuration' },
      { label: 'Tools and workspace', link: '/tools-workspace' },
      { label: 'Subagents', link: '/subagents' },
      { label: 'Sessions', link: '/sessions' },
      { label: 'Integrations', link: '/integrations' },
    ],
  },
  {
    label: 'Providers',
    items: [
      { label: 'Authentication and models', link: '/authentication-and-models' },
      { label: 'Provider index', link: '/providers/' },
      ...providerItems,
    ],
  },
  { label: 'Rust SDK', link: '/sdk/' },
  {
    label: 'Changelog',
    items: [
      { label: 'App changelog', link: '/changelog' },
      { label: 'SDK changelog', link: '/sdk/changelog' },
    ],
  },
]
