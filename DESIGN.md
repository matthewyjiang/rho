---
name: Rho Docs
description: Aurora - a dark-led docs theme with a soft colour glow behind a big centred wordmark, shared by the rho and rho-ui sites.
colors:
  bg: "#0c0b0f"
  bg-raised: "#17161c"
  fg: "#f5f3f0"
  fg-body: "#d9d6d2"
  fg-2: "#aaa6a1"
  fg-3: "#8a8681"
  line: "rgba(255, 255, 255, 0.08)"
  line-strong: "rgba(255, 255, 255, 0.16)"
  surface: "rgba(255, 255, 255, 0.05)"
  accent: "#ff6b5e"
  accent-hover: "#ff8579"
  accent-ink: "#1f0906"
  accent-text: "#ff9086"
  glow-coral: "#ff6b5e"
  glow-violet: "#6d5dfc"
  glow-amber: "#ffb36b"
  topbar: "rgba(12, 11, 15, 0.55)"
  mark-tile: "#f5f3f0"
  proof-plate: "#0d1117"
  light-bg: "#faf8f5"
  light-bg-raised: "#ffffff"
  light-fg: "#16141a"
  light-fg-body: "#2e2b33"
  light-fg-2: "#5a5660"
  light-fg-3: "#6d6973"
  light-accent: "#cf3a2f"
  light-accent-hover: "#b8322a"
  light-accent-ink: "#ffffff"
  light-accent-text: "#c3362b"
  light-glow-coral: "#e5463a"
  light-glow-violet: "#8c80ff"
  light-glow-amber: "#ffc38a"
  light-topbar: "rgba(250, 248, 245, 0.62)"
  light-mark-tile: "#16141a"
  light-proof-plate: "#ffffff"
typography:
  wordmark:
    fontFamily: "Inter Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "clamp(4.75rem, 14vw, 9.5rem)"
    fontWeight: 640
    letterSpacing: "-0.04em"
    lineHeight: 0.95
  section-title:
    fontFamily: "Inter Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "clamp(1.6rem, 3vw, 2.2rem)"
    fontWeight: 650
    letterSpacing: "-0.03em"
    lineHeight: 1.15
  doc-h1:
    fontFamily: "Inter Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "clamp(2rem, 3.4vw, 2.6rem)"
    fontWeight: 680
    letterSpacing: "-0.035em"
  doc-h2:
    fontFamily: "Inter Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "1.5rem"
    fontWeight: 640
    letterSpacing: "-0.02em"
  body:
    fontFamily: "Inter Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "1rem"
    fontWeight: 400
    lineHeight: 1.7
    fontFeature: "'cv11', 'ss01', 'ss03'"
  pitch:
    fontFamily: "Inter Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "clamp(1.02rem, 1.6vw, 1.15rem)"
    lineHeight: 1.55
  nav:
    fontFamily: "Inter Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "0.875rem"
    fontWeight: 500
  label:
    fontFamily: "Inter Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "0.75rem"
    fontWeight: 600
  meta:
    fontFamily: "Inter Variable, ui-sans-serif, system-ui, sans-serif"
    fontSize: "0.8rem"
  mono:
    fontFamily: "JetBrains Mono Variable, ui-monospace, monospace"
    fontSize: "0.86em"
rounded:
  pill: "999px"
  panel: "14px"
  tile: "18px"
  chip: "0.35rem"
spacing:
  topbar: "3.75rem"
  topbar-row-mobile: "3.5rem"
  content: "46rem"
  sidebar: "17.5rem"
  home-max: "64rem"
  section-y: "7rem"
components:
  pill-primary:
    backgroundColor: "{colors.accent}"
    textColor: "{colors.accent-ink}"
    rounded: "{rounded.pill}"
    height: "2.5rem"
    padding: "0 1.15rem"
  pill-primary-hover:
    backgroundColor: "{colors.accent-hover}"
    textColor: "{colors.accent-ink}"
  pill-ghost:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.fg}"
    rounded: "{rounded.pill}"
    height: "2.5rem"
  pill-small:
    rounded: "{rounded.pill}"
    height: "2rem"
    padding: "0 0.9rem"
  topbar:
    backgroundColor: "{colors.topbar}"
    height: "{spacing.topbar}"
  topbar-link:
    textColor: "{colors.fg-2}"
    typography: "{typography.nav}"
    rounded: "{rounded.pill}"
    padding: "0.375rem 0.625rem"
  mark-tile:
    backgroundColor: "{colors.mark-tile}"
    textColor: "{colors.bg}"
    rounded: "{rounded.tile}"
    size: "4.25rem"
  copy-command:
    backgroundColor: "{colors.surface}"
    textColor: "{colors.fg}"
    rounded: "{rounded.pill}"
  panel:
    backgroundColor: "{colors.surface}"
    rounded: "{rounded.panel}"
  proof-frame:
    backgroundColor: "{colors.proof-plate}"
    rounded: "{rounded.panel}"
---

# Design System: Rho Docs

## Overview

**Creative North Star: "Aurora"**

A dark room with a soft light behind the name. The homepage opens on a big
centred wordmark with three blurred colour blobs (the accent, a violet, an
amber) drifting slowly behind it, a one-line pitch, two small pill buttons and
a quiet meta line (version, platforms, licence). The real product sits right
under the fold: the terminal UI captured from the PTY test harness, in a
rounded frame that the glow spills onto. Doc pages keep only a faint wash of
the same light under a frosted top bar, so long reading stays calm.

Dark leads. A first-time visitor gets dark mode whatever their system says;
the toggle in the top bar switches to light and remembers it. Light mode keeps
the same geometry on warm paper, with a weaker glow.

The theme is shared. Both docs sites (rho and rho-ui) run Astro + Starlight
and look the same; only their content differs. rho holds the canonical theme
in `docs/src/theme/`; rho-ui copies that folder byte for byte (its
`docs/src/theme/SOURCE.md` names the rho commit, and a sync script refreshes
it). Nothing in the theme names a site. A site hands it data through
`docs/src/site.ts` (`SiteConfig` in `docs/src/theme/config.ts`): title, repo,
mark, top-bar links, the primary pill. Sidebars, homepage content, site config
and logos stay outside the theme.

**Key Characteristics:**
- Near-black ground, one coral accent, glow in three hues behind the hero only
- Inter for everything readable, JetBrains Mono for code and commands
- Pills for actions and links in the top bar; 14px panels for code, tables, captures
- Frosted, translucent top bar on every page, homepage included
- Proof by real captures (PTY harness SVGs, screenshots), never illustrations
- Same accent on both sites; rho-ui has no colour of its own

## Colors

Warm near-black and warm off-white grounds, soft text greys, and one coral
accent. Glow colours exist only to light the hero.

### Primary
- **Coral** (`#ff6b5e` dark / `#cf3a2f` light): primary pill, focus rings,
  hovered link underlines. Light mode runs darker so white pill text passes AA
  (4.88:1, hover `#b8322a` 5.95:1). Resting link underlines and the selection
  tint use the coral at 50% / 16% in dark; light mode builds them from the
  lighter `#e5463a` at 45% / 12%.
- **Coral text** (`#ff9086` / `#c3362b`): the `$` prompt, current
  table-of-contents entry and other accent text on the ground, where the fill
  colour would fail contrast or sit too near 4.5:1 to carry text.

### Glow
- **Coral** (`#ff6b5e` / `#e5463a`), **Violet** (`#6d5dfc` / `#8c80ff`) and
  **Amber** (`#ffb36b` / `#ffc38a`): the three hero blobs. Opacity 0.55 in
  dark, 0.32 in light; amber runs at a little over half that. In light mode the
  glow coral is lighter than the button accent.

### Neutral
- **Ground** (`#0c0b0f` / `#faf8f5`) and **Raised** (`#17161c` / `#ffffff`):
  page and dialogs.
- **Text** in four steps: `fg` for headings and current items, `fg-body` for
  reading copy, `fg-2` for secondary text and nav, `fg-3` for labels and meta.
  On the hero's glow, secondary text and meta step up to `fg-body` (see
  Typography).
- **Lines and surfaces** are white (dark) or ink (light) at low alpha, so they
  sit on the glow without muddy boxes.
- **Proof plate** (`#0d1117` / `#ffffff`): the frame behind the terminal
  capture, matching the SVG's own background.

### Named Rules
**The One Accent Rule.** Coral is the only brand colour on chrome and actions,
on both sites. Do not add a second brand hue, per-site accents or rainbow
badges.

**The Glow Lives Up Top Rule.** Full glow belongs to the homepage hero and the
capture under it. Doc pages get one faint, fixed wash (two radial gradients at
about 20%) under the top bar. No glow on cards, buttons, text or sidebars.

## Typography

**Sans:** Inter Variable (self-hosted via fontsource), features `cv11`,
`ss01`, `ss03`.
**Mono:** JetBrains Mono Variable, for code, inline code, the install command
and kbd keys.

### Hierarchy
- **Wordmark** (640, up to 9.5rem, -0.04em, line-height 0.95): the site name
  on the homepage, under the mark tile.
- **Section title** (650, up to 2.2rem, -0.03em, balanced wrap): homepage
  sections, centred.
- **Doc H1** (680, up to 2.6rem, -0.035em), **H2** (640, 1.5rem, -0.02em),
  **H3** (1.2rem).
- **Body** (400, 1rem, line-height 1.7, 46rem column).
- **Pitch** (up to 1.15rem, `fg-body`, max 34rem, balanced wrap).
- **Label** (600, 0.75rem, `fg-3`, sentence case): sidebar groups, "On this
  page", footer column heads.
- **Meta** (0.8rem, `fg-body`, dot separators; the version leads in 600 `fg`
  with tabular numbers).

Hero text sits on full glow, where `fg-2` drops to about 3:1, so the hero
raises its secondary text one step to `fg-body`.

### Named Rules
**The Mono Is For Code Rule.** Monospace marks things you type or read from a
terminal. Never use it for headings or marketing lines.

## Layout

- Top bar: 3.75rem, full width. Brand, section links, then search, toggle,
  GitHub and the primary pill on the right. Below 50rem it becomes two rows:
  brand, icons and the pill on a 3.5rem first row, the section links on a
  second row that scrolls sideways if a site ever has too many. Every link
  stays reachable at 390px. `--sl-nav-height` grows to match, so Starlight's
  sidebar, mobile table of contents and page offset follow.
- Homepage: hero at least `min(56rem, 92vh)` tall, content centred; the proof
  capture overlaps the hero by 5rem, max 68rem wide. Sections are max 64rem,
  7rem apart, titles centred (a `wide` section starts left for text beside a
  capture).
- Doc pages: Starlight's three columns. 17.5rem sidebar, 46rem content, table
  of contents on the right from Starlight's breakpoints.

## Elevation & Depth

Depth comes from light and translucency, not stacked shadows.
- The top bar and mobile table of contents are translucent ground with
  `backdrop-filter: blur(18px) saturate(1.5)` and a hairline under them.
- The proof capture and the hero mark tile carry one long soft shadow each;
  nothing else does. Cards, pagination and code blocks are flat with hairlines.
- The glow is a separate layer behind content (`z-index: -1` on the hero; a
  fixed `body::before` on doc pages under the page frame).

## Shapes

- **Pills** (fully round) for actions, top-bar links, the search box, the
  install command, install tabs and the toggle.
- **Panels** (14px) for code blocks, tables, Mermaid diagrams, captures,
  pagination links and the search dialog.
- **Tiles** (18px; about 8px at top-bar size) for the site mark. An image
  mark at top-bar size gets a hairline ring so a pale tile keeps its edge.
- **Chips** (0.35rem) for inline code and `<kbd>` keys (keys add a 2px
  bottom edge).
- Borders are 1px hairlines at low alpha.

## Components

### Top bar (`components/Header.astro`)
Starlight Header override used on every page. Section links are pills that
fill faintly on hover; the current section (longest matching page-id prefix
from the site config) keeps that fill. Search is Starlight's own Pagefind
search, restyled as a pill with its shortcut, shrinking to an icon below
60rem, where the one-row bar runs out of room. The theme toggle is a two-state moon/sun button (`ThemeToggle.astro`,
replacing Starlight's three-way select). One primary pill ends the bar.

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
Optional notice pill (accent tag plus a short line; the tag sits on an opaque
8% accent fill, with light-mode text darkened to `#a93128`, 5.6:1), mark tile,
wordmark, pitch, pill actions, meta line, then the copyable install command
(mono, `$` prompt in accent, copy button). A command too long for the pill fades at the
edge it scrolls toward. Copy buttons show a check for a moment and announce
"Copied" to screen readers. The glow blobs drift over 26 seconds and stop
under `prefers-reduced-motion`.

### Captures (`landing/Shot.astro`, `landing/Split.astro`)
Real captures in a 14px frame with a hairline and one soft shadow. When a
light capture exists it swaps in with the mode. Captions are small, `fg-3`,
centred.

### Homepage blocks
`Section` (title, optional `lede` slot), `Points` of `Point` (bold
lead-in plus one or two sentences in the slot, two columns from 44rem),
`Install` (CSS-only tabs over copyable command panels, any number of tabs), `Paths` (hairline-separated guide rows with an arrow that
nudges on hover) and `SiteFooter` (link columns and a licence line).

### Doc chrome
Sidebar links are 0.875rem `fg-2` with a soft filled pill for the current
page; group labels use the label style. Links in content are `fg` with an
accent underline that strengthens on hover. Tables sit in a 14px panel with a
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
- **Don't** put glow anywhere but the hero and the faint doc-page wash.
- **Don't** add a second accent, per-site colours, gradient text or glass cards.
- **Don't** use monospace for headings or pitch lines.
- **Don't** name a site, its pages or its colours inside `docs/src/theme/`.
- **Don't** invent metrics, testimonials or claims in homepage copy.
