// What rho's site hands the shared theme (docs/src/theme/config.ts has the type).
import type { SiteConfig } from './theme/config'
import { nav } from './nav'

export const site: SiteConfig = {
  title: 'Rho',
  description: 'A fast Rust agent harness with a small footprint and opinionated defaults.',
  repo: 'https://github.com/matthewyjiang/rho',
  mark: { glyph: 'ρ' },
  nav,
  cta: { label: 'Install', href: 'installation' },
}
