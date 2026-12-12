---
name: Rho Docs
description: Install-first docs with a pixel mascot, navy dark mode and warm light mode.
colors:
  bg: "#161623"
  fg: "#fffaf3"
  accent: "#a8bcff"
  hot: "#ffca9c"
  surface: "#252537"
---

# Design System: Rho Docs

## Overview

Give visitors a command they can copy and a direct link to their first session.
Use the pixel mascot beside the name on the homepage and as a small home link
on guides. Keep the rest of the page free of decorative art.

The theme is shared. Both docs sites (rho and rho-ui) run Astro + Starlight
and look the same; only their content differs. rho holds the canonical theme
in `docs/src/theme/`; rho-ui copies that folder byte for byte (its
`docs/src/theme/SOURCE.md` names the rho commit, and a sync script refreshes
it). Nothing in the theme names a site. A site hands it data through
`docs/src/site.ts` (`SiteConfig` in `docs/src/theme/config.ts`): title, repo,
mark, top-bar links, the primary pill. Sidebars, homepage content, site config
and logos stay outside the theme.

## Colors and type

Use `docs/src/theme/tokens.css` for both sites. Dark mode pairs navy with
warm white. Light mode reverses the contrast on warm paper. Blue marks links
and primary actions. Use the warm accent for hover and selected install methods.
Use Inter for text and JetBrains Mono for code and commands.

## Components

### Top bar (`components/Header.astro`)
Keep search, mode, GitHub and the site action beside the section links. The
current section has an underline. Below 50rem, move sections to a second
row that scrolls horizontally. Leave space for Starlight's guide menu.
The home item uses an empty `href`; the other product uses an absolute URL.

### Theme
`ThemeProvider.astro` sets `data-theme` before first paint: the stored choice
if it is `light`, else dark. No flash, no system preference.

### Homepage frame (`landing/Landing.astro`)
A site's homepage is one `<Landing>`: it renders through Starlight's
`StarlightPage` with the splash template (top bar and search, no sidebar),
lets the content run full width, and styles plain links and inline code in
the page's own copy. Every landing component carries its own scoped styles,
so nothing homepage-specific loads on doc pages or leaks into Starlight's
own pages.

### Hero (`landing/Hero.astro`)
Pass a `pitch` and an `action` with `label` and `href`. Put `Install` in the
slot with the primary platforms, exact commands and optional per-tab hints.
Give each install group a unique `name`. Commands wrap without changing what
the copy button writes. On small screens, stack the install group below the pitch.
Keep version, licence, release links and other install methods below the capture.

Set `site.mark.light` and `site.mark.dark` to PNG paths under `public/`.
Keep transparent margins and scale with nearest-neighbour sampling.

### Captures (`landing/Shot.astro`, `landing/Split.astro`)
Real captures in a 12px frame with a hairline and one soft shadow. When a
light capture exists it swaps in with the mode. Captions are small, `fg-3`,
centred.

### Homepage blocks
`Section` (title, optional `lede` slot), `Points` of `Point` (bold
lead-in plus one or two sentences in the slot, two columns from 44rem),
`Install` (CSS-only tabs over copyable command panels, any number of tabs), `Paths` (hairline-separated guide rows with an arrow that
nudges on hover) and `SiteFooter` (link columns and a licence line).

### Doc chrome
Sidebar links are 0.875rem `fg-2` with a soft filled pill for the current
page; group labels use the label style. Links in content are blue with an
accent underline that strengthens on hover. Tables sit in a 12px panel with a
filled header row; a table wider than the column scrolls sideways inside its
panel. Each site registers the theme's `table-scroll.mjs` markdown plugin,
which adds that panel. Code blocks use Expressive Code with GitHub dark/light
themes on the theme's code background. Mermaid diagrams render in the browser
(`MarkdownContent.astro`), re-render on toggle, and `theme.css` repaints
nodes, labels and edges from the tokens so both modes match. A diagram
shrinks to fit down to 70% of its size, then its panel scrolls sideways, so
labels stay readable on phones. The diagram source stays out of search
excerpts (`data-pagefind-ignore`, set by the site's markdown plugin).

## Do's and Don'ts

### Do:
- **Do** keep everything shared in `docs/src/theme/` and pass site differences
  in through `SiteConfig`. Change the theme in rho, then sync rho-ui.
- **Do** keep dark as the default and make every change work in both modes.
- **Do** use real captures: regenerate the TUI plate with
  `scripts/check_docs_ui_demo.sh --write`.
- **Do** keep the top bar usable at 390px; check that nothing overflows.

### Don't:
- **Don't** add glows, per-site colours, gradient text or glass cards.
- **Don't** use monospace for headings or pitch lines.
- **Don't** name a site, its pages or its colours inside `docs/src/theme/`.
- **Don't** invent metrics, testimonials or claims in homepage copy.
