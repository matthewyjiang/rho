// Remark plugins that keep the markdown written for the old VitePress site
// rendering the same way, so pages, anchors and links did not have to change.
import fs from 'node:fs'
import path from 'node:path'
import { toString } from 'mdast-util-to-string'
import { visit } from 'unist-util-visit'

const UNSAFE_SCHEME = /^\s*(javascript|vbscript|file|data):/i
const INCLUDE = /^<!--\s*@include:\s*(.+?)(?:\{(\d*),(\d*)\})?\s*-->$/

/**
 * Expand VitePress `<!--@include: path{start,end}-->` lines (1-based, end
 * optional) into parsed markdown. Raw HTML in the included file renders as
 * text: the includes are the crate changelogs, where Release Please copies
 * commit prose such as `Vec<ContentBlock>` unescaped, and a browser would read
 * it as a tag.
 */
export function remarkIncludes() {
  const processor = this
  return (tree, file) => {
    visit(tree, 'html', (node, index, parent) => {
      const match = node.value.trim().match(INCLUDE)
      if (!match || !parent) return
      const [, target, start, end] = match
      const source = path.resolve(path.dirname(file.path), target.trim())
      const lines = fs.readFileSync(source, 'utf8').split('\n')
      const text = lines.slice(start ? Number(start) - 1 : 0, end ? Number(end) : undefined).join('\n')
      const included = processor.parse(text)
      visit(included, 'html', (html) => {
        html.type = 'text'
      })
      parent.children.splice(index, 1, ...included.children)
      return index + included.children.length
    })
  }
}

/** VitePress (`@mdit-vue/shared`) heading slug, so existing `#anchor` links keep working. */
function vitepressSlug(text) {
  return text
    .normalize('NFKD')
    .replace(/[\u0300-\u036F]/g, '')
    .replace(/[\u0000-\u001f]/g, '')
    .replace(/[\s~`!@#$%^&*()\-_+=[\]{}|\\;:"'“”‘’<>,.?/]+/g, '-')
    .replace(/-{2,}/g, '-')
    .replace(/^-+|-+$/g, '')
    .replace(/^(\d)/, '_$1')
    .toLowerCase()
}

/**
 * Give headings the ids VitePress gave them: its slug, `-1`, `-2` suffixes for
 * repeats, and an explicit `{#custom-id}` suffix when the heading has one.
 */
export function remarkHeadingIds() {
  return (tree) => {
    const seen = new Map()
    visit(tree, 'heading', (node) => {
      let id
      const last = node.children.at(-1)
      const custom = last?.type === 'text' && last.value.match(/\s*\{#([\w-]+)\}\s*$/)
      if (custom) {
        last.value = last.value.slice(0, custom.index)
        id = custom[1]
      } else {
        const base = vitepressSlug(toString(node))
        const count = seen.get(base) ?? 0
        seen.set(base, count + 1)
        id = count === 0 ? base : `${base}-${count}`
      }
      node.data = { ...node.data, hProperties: { ...node.data?.hProperties, id } }
    })
  }
}

/** Turn ```mermaid fences into `<pre class="mermaid">` for the client-side renderer. */
export function remarkMermaid() {
  return (tree) => {
    visit(tree, 'code', (node, index, parent) => {
      if (node.lang !== 'mermaid' || !parent) return
      // A `code` node always renders as <pre><code>, so swap in a node that
      // renders only from its hast data.
      parent.children[index] = {
        type: 'mermaid',
        data: {
          hName: 'pre',
          // Keep diagram source out of search excerpts.
          hProperties: { className: ['mermaid'], dataPagefindIgnore: true },
          hChildren: [{ type: 'text', value: node.value }],
        },
      }
    })
  }
}

/**
 * Resolve site links the way VitePress did: `/page` and `./page.md` are
 * relative to the site root and the current page, and gain the site base.
 * Pages render at extensionless URLs (`/rho/installation`), index pages at
 * their folder (`/rho/providers/`).
 *
 * @param {{ base: string, contentDir: string }} options base like `/rho`;
 *   contentDir is the absolute folder the pages live in.
 */
export function remarkSiteLinks({ base, contentDir }) {
  const origin = 'https://site.invalid'
  return (tree, file) => {
    const page = path.relative(contentDir, file.path).split(path.sep).join('/')
    const pageDir = `${origin}/${path.posix.dirname(page)}/`.replace(/\/\.\/$/, '/')
    visit(tree, ['link', 'definition', 'image'], (node, index, parent) => {
      const href = node.url
      // Drop script-running targets, as markdown-it did: the changelog pages
      // include commit prose nobody reviews as markup.
      if (UNSAFE_SCHEME.test(href ?? '')) {
        if (node.type === 'link' && parent) {
          parent.children.splice(index, 1, ...node.children)
          return index
        }
        node.url = ''
        return
      }
      if (!href || href.startsWith('#') || /^[a-z][a-z\d+.-]*:/i.test(href) || href.startsWith('//')) return
      // Astro bundles relative images itself; only root paths need the base.
      if (node.type === 'image' && !href.startsWith('/')) return
      const url = new URL(href, pageDir)
      const pathname = url.pathname.replace(/\.(md|html)$/, '').replace(/\/index$/, '/')
      node.url = `${base}${pathname}${url.search}${url.hash}`
    })
  }
}
