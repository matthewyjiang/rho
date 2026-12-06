import { spawnSync } from 'node:child_process'
import path from 'node:path'
import { defineRouteMiddleware, type StarlightRouteData } from '@astrojs/starlight/route-data'
import { appSidebar, sidebarFor } from './nav'

type Entry = StarlightRouteData['sidebar'][number]

/** Link entries in sidebar order, for prev/next. */
function links(entries: Entry[]): Extract<Entry, { type: 'link' }>[] {
  return entries.flatMap((entry) => (entry.type === 'link' ? [entry] : links(entry.entries)))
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
  const pathname = context.url.pathname.replace(/^\/rho/, '').replace(/\.html$/, '') || '/'

  // Keep the app or the SDK half of the combined sidebar (see nav.ts).
  route.sidebar =
    sidebarFor(pathname) === 'sdk'
      ? route.sidebar.slice(appSidebar.length)
      : route.sidebar.slice(0, appSidebar.length)
  const pages = links(route.sidebar)
  const current = pages.findIndex((entry) => entry.isCurrent)
  route.pagination = {
    prev: current > 0 ? pages[current - 1] : undefined,
    next: current > -1 ? pages[current + 1] : undefined,
  }

  route.lastUpdated ??= lastCommitDate(route.entry.filePath)
})
