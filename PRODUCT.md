# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

Primary readers of the docs site are developers evaluating Rho for the first time (install, auth, first run), then daily Rho users looking up configuration, TUI behavior, tools, and workflows, then Rust embedders integrating `rho-sdk`. The homepage lands evaluators; interior pages serve all three.

## Product Purpose

Rho is a lightning-fast home for your coding agents, written in Rust. Run as many as you like, across all your machines and with any model, from the terminal, the desktop app or Discord. It gives developers a terminal-native agent UI, one-shot automation CLI, and deterministic workflows.

Success for the docs site: a visitor understands what Rho is, can install and run it quickly, and can find the right guide (TUI, CLI, workflows, config, SDK) without marketing noise.

## Positioning

Rho comes with the developer tools you already use, integrated with no configuration. Under Herdr it reports agent state, supports pane attach, and handles image paste. When `rtk` is on PATH, Rho rewrites shell commands with no `rtk init` and no host hooks.

## Operating Context

- Developers work in terminals, editors, CI, and local git worktrees.
- Primary product surfaces: interactive TUI (`rho`), automation (`rho run`), workflows, configuration under `~/.rho`, and Rust host embedding via `rho-sdk`.
- Docs ship as an Astro + Starlight site (`docs/`, base `/rho/`) with Pagefind search, Mermaid diagrams, and install scripts served from the site root.
- rho-ui's site (https://matthewyjiang.github.io/rho-ui/) uses the same stack and the same look; only content differs.
- Real product imagery is terminal-dark (GitHub-adjacent charcoal, cyan/green status accents), so the site leads with dark.

## Capabilities and Constraints

- Stack is fixed: Astro + Starlight. The shared theme lives in `docs/src/theme/`; rho holds the canonical copy and rho-ui copies it byte for byte. Site-specific data (title, mark, top-bar links, primary pill) comes from `docs/src/site.ts`.
- Dark is the default for a first visit; light must stay fully usable behind the toggle.
- Do not invent customers, benchmarks, pricing, or unverified claims. Existing proof assets may be used and restyled.
- Navigation may be rewritten; product facts in markdown pages remain authoritative unless deliberately edited.
- Install paths, GitHub links, and provider lists are product truth.

## Brand Commitments

- Name: **Rho**
- Voice: direct, technical, concise. No hype, no playful mascot tone.
- Both sites use the same blue links, warm highlights and pixel mascot style.
- Explicit anti-goals for visual work: generic AI-startup marketing look; heavy chrome that slows reading; bright playful branding; dropping light mode.

## Evidence on Hand

- `docs/assets/rho-ui-demo.svg`, `docs/public/assets/rho-ui-demo.svg` and `docs/public/assets/rho-ui-demo-light.svg` - terminal UI proof plates (dark for README and site, light for the site; regenerated from the PTY harness with `scripts/check_docs_ui_demo.sh --write`)
- `docs/assets/subagent-panel.png` - subagent panel screenshot
- README and full guide corpus under `docs/`
- Live site: https://matthewyjiang.github.io/rho/
- Repo: https://github.com/matthewyjiang/rho

Do not fabricate testimonials, adoption metrics, or competitor claims beyond what existing assets already show.

## Product Principles

1. **Clarity over theater** - reading and install paths beat spectacle.
2. **Prove, don't pitch** - show the actual TUI instead of slogans.
3. **Fast path to first run** - homepage and start docs optimize for install → auth → `rho`.
4. **Serve three depths** - evaluator, operator, embedder without burying any of them.
5. **Dark leads, light stays first-class** - terminal identity by default without abandoning light-mode readers.
