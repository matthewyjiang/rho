// The data a site hands the shared theme. Each site defines one `SiteConfig`
// in `docs/src/site.ts`; theme components import it from there and never name
// a site themselves. Paths are site paths without the base (`getting-started`,
// `sdk/`); absolute `https:` URLs pass through unchanged.

export type NavItem = {
  label: string
  href: string
  /**
   * Page id prefixes (`sdk`, `sdk/changelog`) that mark this item current.
   * `''` matches every page. The item with the longest matching prefix wins.
   */
  match: string[]
  /** Opens another site; shows an outbound arrow. */
  external?: boolean
}

export type SiteMark =
  /** An image shown as drawn, such as an app icon: a site path under `public/`. */
  | { image: string }
  /**
   * SVG markup inlined in the tile. Its elements with class `mark-tile` and
   * `mark-ink` take the theme's mark colours, so the mark follows the mode.
   */
  | { svg: string }

export type SiteConfig = {
  title: string
  /** One-line pitch: the homepage hero and the site's meta description. */
  description: string
  repo: string
  /** Tile beside the name in the top bar and above the homepage wordmark. */
  mark: SiteMark
  /** Top bar section links, left to right. */
  nav: NavItem[]
  /** The one primary pill at the right of the top bar. */
  cta: { label: string; href: string }
}

/** Site base with a trailing slash, such as `/docs/`. */
export const base = import.meta.env.BASE_URL.replace(/\/?$/, '/')

/** Resolve a site path against the base; leave absolute URLs alone. */
export const siteHref = (href: string) => (/^https?:/.test(href) ? href : base + href)

/** The nav item a page belongs to, by longest matching id prefix. */
export function currentNavItem(nav: NavItem[], pageId: string): NavItem | undefined {
  let best: { item: NavItem; length: number } | undefined
  for (const item of nav) {
    for (const prefix of item.match) {
      const hit = prefix === '' || pageId === prefix || pageId.startsWith(`${prefix}/`)
      if (hit && (!best || prefix.length > best.length)) best = { item, length: prefix.length }
    }
  }
  return best?.item
}
