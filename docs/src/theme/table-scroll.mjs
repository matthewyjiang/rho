// Wrap each markdown table in `<div class="table-scroll">`. Tables keep
// `display: table` so their rows fill the column, but a table box can't
// scroll; theme.css draws the table's panel on this box and lets it scroll, so
// a table wider than the column never pushes the page sideways.
//
// Every site that uses the theme must register one of these in the markdown
// processor in its `astro.config.mjs`, or its tables lose their panel:
// `rehypeTableScroll` for `unified()` (`rehypePlugins`), `tableScroll` for
// `satteri()` (`hastPlugins`). The file imports nothing, so it works with
// either site's dependencies.

const wrapper = (children) => ({
  type: 'element',
  tagName: 'div',
  properties: { className: ['table-scroll'] },
  children,
})

/** Rehype plugin, for `@astrojs/markdown-remark`'s `unified()`. */
export function rehypeTableScroll() {
  const wrapTables = (node) => {
    if (!node.children) return
    node.children = node.children.map((child) => {
      if (child.type === 'element' && child.tagName === 'table') return wrapper([child])
      wrapTables(child)
      return child
    })
  }
  return wrapTables
}

/** Sätteri hast plugin, for `@astrojs/markdown-satteri`'s `satteri()`. */
export const tableScroll = {
  name: 'table-scroll',
  element: [{ filter: ['table'], visit: (node, ctx) => ctx.wrapNode(node, wrapper([])) }],
}
