// What rho's site hands the shared theme (docs/src/theme/config.ts has the type).
import type { SiteConfig } from './theme/config'

export const site: SiteConfig = {
  title: 'Rho',
  description: 'A fast Rust agent harness with a small footprint and opinionated defaults.',
  repo: 'https://github.com/matthewyjiang/rho',
  mark: { glyph: 'ρ' },
  nav: [
    { label: 'Docs', href: 'getting-started', match: [''] },
    { label: 'Providers', href: 'providers/', match: ['providers'] },
    { label: 'Rust SDK', href: 'sdk/', match: ['sdk'] },
    { label: 'Changelog', href: 'changelog', match: ['changelog', 'sdk/changelog'] },
  ],
  cta: { label: 'Install', href: 'installation' },
}
