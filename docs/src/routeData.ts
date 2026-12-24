import { spawnSync } from 'node:child_process'
import path from 'node:path'
import { defineRouteMiddleware, type StarlightRouteData } from '@astrojs/starlight/route-data'
import { sectionSidebar } from './nav'

type Entry = StarlightRouteData['sidebar'][number]
type Link = Extract<Entry, { type: 'link' }>
type PrevNext = StarlightRouteData['entry']['data']['prev']

/** Link entries in sidebar order, for prev/next. */
function links(entries: Entry[]): Link[] {
  return entries.flatMap((entry) => (entry.type === 'link' ? [entry] : links(entry.entries)))
}

/**
 * Copy of `entries` with only the first link to `href` current. Starlight marks
 * one link current across all section sidebars, and a page can sit in more
 * than one (`/changelog` is in Docs and Changelog), so it can pick a link in
 * a sidebar the page does not show.
 */
function markCurrent(entries: Entry[], href: string | undefined): Entry[] {
  let found = false
  const mark = (list: Entry[]): Entry[] =>
    list.map((entry) => {
      if (entry.type === 'group') return { ...entry, entries: mark(entry.entries) }
      const isCurrent = !found && entry.href === href
      found ||= isCurrent
      return { ...entry, isCurrent }
    })
  return mark(entries)
}

/** Apply a page's `prev`/`next` frontmatter to a sidebar neighbour, as Starlight does. */
function withFrontmatter(link: Link | undefined, config: PrevNext): Link | undefined {
  if (config === false) return undefined
  if (typeof config === 'string') return link && { ...link, label: config }
  if (typeof config === 'object') {
    const href = config.link ?? link?.href
    const label = config.label ?? link?.label
    return href && label ? { type: 'link', href, label, isCurrent: false, badge: undefined, attrs: {} } : undefined
  }
  return link
}

/**
 * Last commit date of a page file (path relative to docs/). Starlight only
 * looks up dates for files under src/content/docs.
 */
function lastCommitDate(filePath: string): Date | undefined {
  const file = path.resolve(import.meta.env.RHO_DOCS_DIR, filePath)
  const out = spawnSync('git', ['log', '-1', '--format=%ct', '--', path.basename(file)], {
    cwd: path.dirname(file),
    encoding: 'utf8',
  }).stdout?.trim()
  return out ? new Date(Number(out) * 1000) : undefined
}

export const onRequest = defineRouteMiddleware((context) => {
  const route = context.locals.starlightRoute
  const { data, filePath } = route.entry

  // Astro's preserved build reports `.html` here, while GitHub Pages serves
  // extensionless pages and the build moves folder indexes into directories.
  if (context.site && filePath && context.url.pathname.endsWith('.html')) {
    const generated = new URL(context.url.pathname, context.site)
    const canonical = new URL(generated)
    const folderIndex = path.basename(filePath, path.extname(filePath)) === 'index'
    canonical.pathname = canonical.pathname.slice(0, -'.html'.length) + (folderIndex ? '/' : '')
    const defaultUrl = `${generated.href}/`
    for (const { tag, attrs } of route.head) {
      if (tag === 'link' && attrs?.rel === 'canonical' && attrs.href === defaultUrl) {
        attrs.href = canonical.href
      }
      if (tag === 'meta' && attrs?.property === 'og:url' && attrs.content === defaultUrl) {
        attrs.content = canonical.href
      }
    }
  }

  const currentHref = links(route.sidebar).find((entry) => entry.isCurrent)?.href
  route.sidebar = markCurrent(sectionSidebar(route.sidebar, route.id), currentHref)
  const pages = links(route.sidebar)
  const current = pages.findIndex((entry) => entry.isCurrent)
  route.pagination = {
    prev: withFrontmatter(current > 0 ? pages[current - 1] : undefined, data.prev),
    next: withFrontmatter(current > -1 ? pages[current + 1] : undefined, data.next),
  }

  if (data.lastUpdated !== false) route.lastUpdated ??= lastCommitDate(filePath)
})
