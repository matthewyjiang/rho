// Rho's site sections: each top bar link and the sidebar its pages show.
// Links are site paths without the `/rho` base.
//
// Starlight has one sidebar, but each section here has its own. All of them go
// to Starlight as one list (`sidebar`); `src/routeData.ts` keeps the part
// `sectionSidebar` picks. A page belongs to the section whose top bar item
// marks itself current there, so the top bar and the sidebar always agree.
// A page may appear in more than one sidebar; it shows its own section's.

import { currentNavItem, type NavItem } from './theme/config'

type Link = { label: string; link: string }
type Group = { label: string; collapsed?: boolean; items: SidebarItem[] }
type SidebarItem = Link | Group

/** A top bar item and the sidebar its pages show. */
type Section = NavItem & { sidebar: SidebarItem[] }

const docsSidebar: Group[] = [
  {
    label: 'Start',
    items: [
      { label: 'Getting started', link: '/getting-started' },
      { label: 'Installation', link: '/installation' },
      { label: 'Authentication and models', link: '/authentication-and-models' },
      {
        label: 'Moving to 4.0',
        collapsed: true,
        items: [
          { label: 'For everyone', link: '/moving-to-4' },
          { label: 'Files you wrote', link: '/moving-to-4/files' },
          { label: 'Scripts and services', link: '/moving-to-4/scripts' },
          { label: 'Rust crates and protocol', link: '/moving-to-4/crates' },
          { label: 'Renamed in the crates', link: '/moving-to-4/renamed' },
        ],
      },
      { label: 'Upgrading to Rho 3', link: '/upgrading-to-3' },
    ],
  },
  {
    label: 'Interactive TUI',
    collapsed: true,
    items: [
      { label: 'Overview', link: '/interactive-tui' },
      { label: 'Inline shell', link: '/inline-shell' },
      { label: 'Activity rail', link: '/interactive-tui/activity' },
      { label: 'Attachments', link: '/interactive-tui/attachments' },
      { label: 'Transcript display', link: '/interactive-tui/transcript' },
      { label: 'Theme', link: '/interactive-tui/theme' },
      { label: 'Mermaid diagrams', link: '/interactive-tui/mermaid' },
      { label: 'Math rendering', link: '/interactive-tui/math' },
    ],
  },
  {
    label: 'Run and automate',
    collapsed: true,
    items: [
      { label: 'Automation and CLI', link: '/automation-cli' },
      { label: 'Workflows', link: '/workflows' },
      { label: 'Workflow authoring', link: '/workflows/authoring' },
      { label: 'Workflow runtime', link: '/workflows/runtime' },
      { label: 'Sessions', link: '/sessions' },
      { label: 'The bot', link: '/bot' },
      { label: 'Usage ledger', link: '/usage-ledger' },
    ],
  },
  {
    label: 'Daemon',
    collapsed: true,
    items: [
      { label: 'Overview', link: '/daemon' },
      { label: 'Bridge setup', link: '/bridge' },
      { label: 'Push notifications', link: '/push' },
      { label: 'Machines', link: '/mesh' },
      { label: 'MCP server', link: '/mcp-server' },
      { label: 'Protocol', link: '/protocol' },
    ],
  },
  {
    label: 'Agents',
    collapsed: true,
    items: [
      { label: 'Subagents', link: '/subagents' },
      { label: 'Definition schema', link: '/subagents/definition-schema' },
      { label: 'Binding and security', link: '/subagents/binding-and-security' },
      { label: 'Claude Code runtime', link: '/subagents/claude-cli' },
      { label: 'Antigravity runtime', link: '/subagents/antigravity' },
      { label: 'Devin runtime (preview)', link: '/subagents/devin' },
      { label: 'Kiro runtime (preview)', link: '/subagents/kiro' },
      { label: 'Attachment and artifacts', link: '/subagents/attachment-and-artifacts' },
      { label: 'Advisor mode', link: '/configuration/advisor-mode' },
    ],
  },
  {
    label: 'Configure',
    collapsed: true,
    items: [
      { label: 'Configuration', link: '/configuration' },
      { label: 'Permission modes', link: '/configuration/permissions' },
      { label: 'Model prompts', link: '/configuration/model-prompts' },
      { label: 'Web search', link: '/configuration/web-search' },
      { label: 'Auto compaction', link: '/configuration/compaction' },
      { label: 'Full example', link: '/configuration/full-example' },
      { label: 'Skills', link: '/skills' },
      { label: 'Hooks', link: '/hooks' },
      { label: 'Hook protocol', link: '/hooks/protocol' },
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
      { label: 'Triggers', link: '/tools-workspace/triggers' },
      { label: 'Codemode', link: '/tools-workspace/codemode' },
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
      { label: 'Forge adapters', link: '/integrations/forge-adapters' },
      {
        label: 'Agent Client Protocol',
        collapsed: true,
        items: [
          { label: 'Overview', link: '/integrations/acp' },
          { label: 'T3 Code', link: '/integrations/acp/t3-code' },
          { label: 'Host reference', link: '/integrations/acp/reference' },
        ],
      },
      { label: 'Experimental extensions', link: '/integrations/extensions' },
      { label: 'Extension reference', link: '/integrations/extension-reference' },
      { label: 'Agent Plugins', link: '/integrations/plugins' },
      { label: 'Grok Bot', link: '/integrations/grok-bot' },
      { label: 'Community', link: '/integrations/community' },
    ],
  },
  {
    label: 'Project',
    collapsed: true,
    items: [
      { label: 'Development', link: '/development' },
      { label: 'App changelog', link: '/changelog' },
    ],
  },
]

const providersSidebar: Group[] = [
  {
    label: 'Setup',
    items: [
      { label: 'Authentication and models', link: '/authentication-and-models' },
      { label: 'Provider index', link: '/providers/' },
      { label: 'OpenAI-compatible hosts', link: '/providers/openai-compatible' },
      { label: 'Request compression', link: '/providers/request-compression' },
    ],
  },
  {
    label: 'Providers',
    items: [
      { label: 'OpenAI', link: '/providers/openai' },
      { label: 'OpenAI (Codex OAuth)', link: '/providers/openai-codex' },
      { label: 'Anthropic', link: '/providers/anthropic' },
      { label: 'AWS Bedrock', link: '/providers/aws-bedrock' },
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
    ],
  },
]

const sdkSidebar: Group[] = [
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
]

const changelogSidebar: Link[] = [
  { label: 'App changelog', link: '/changelog' },
  { label: 'SDK changelog', link: '/sdk/changelog' },
]

/**
 * Top bar items, left to right. `match` lists page id prefixes; the longest
 * match wins, so `/sdk/changelog` is a Changelog page, not a Rust SDK one.
 */
const sections: Section[] = [
  { label: 'Docs', href: 'getting-started', match: [''], sidebar: docsSidebar },
  {
    label: 'Providers',
    href: 'providers/',
    match: ['providers', 'authentication-and-models'],
    sidebar: providersSidebar,
  },
  { label: 'Rust SDK', href: 'sdk/', match: ['sdk'], sidebar: sdkSidebar },
  {
    label: 'Changelog',
    href: 'changelog',
    match: ['changelog', 'sdk/changelog'],
    sidebar: changelogSidebar,
  },
]

/** The top bar's section links (src/site.ts hands them to the theme). */
export const nav: NavItem[] = sections.map(({ sidebar: _, ...item }) => item)

/** Every section's sidebar, in section order, as Starlight's `sidebar` config. */
export const sidebar: SidebarItem[] = sections.flatMap((section) => section.sidebar)

/**
 * The entries of Starlight's built `sidebar` that a page shows, by the page's
 * content id (`sdk`, `sdk/installation`, `installation`). Starlight builds one
 * entry per config item, so section offsets carry over.
 */
export function sectionSidebar<T>(entries: T[], pageId: string): T[] {
  if (entries.length !== sidebar.length) {
    throw new Error(`Starlight built ${entries.length} sidebar entries; nav.ts has ${sidebar.length}`)
  }
  const current = currentNavItem(sections, pageId)
  const index = sections.findIndex((section) => section === current)
  if (index === -1) throw new Error(`no top bar section matches page "${pageId}"`)
  const start = sections
    .slice(0, index)
    .reduce((offset, { sidebar }) => offset + sidebar.length, 0)
  return entries.slice(start, start + sections[index].sidebar.length)
}
