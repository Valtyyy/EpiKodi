---
version: 1
slug: "src-app-tsx"
primary_target: "src/App.tsx"
related_targets: []
---

# Surface brief: TV / desktop shell (ui/tv)

- Scope: the whole ui/tv redesign (Home, Films, Séries, Musique, détail, Sources, Réglages, assistant, lecture). ui/remote untouched.
- Mode: Experience (browse) with Operate screens (Sources, Réglages) kept in the same world.
- Audience and job: see PRODUCT.md. Inputs: remote, keyboard, mouse.
- Constraints: theme.json roles only (contrast 4.5:1), nothing under 20px, `focus:` rings, no network from the UI, fonts bundled locally.
- User steer (2026-12-16): sober, rounded corners, posters vertical in rows, « Reprendre » row 16:9; must not read as a Netflix clone; must stay legible at 3 m.

## Direction contract

THESIS: The library as the household's own shelf: works stand upright on ledges and the one you aim at is pulled out toward you. Refuses the category's floating dark-gradient-and-red streaming page.

OWN-WORLD: Warm dark wood-graphite ground (#1a1714), shelf ledge (#2b2520), matte paper text (#f0ebe3), muted warm grey (#b3aa9e), one sage accent (#8cc7b1, dark ink #0f241d) for the primary action and progress only. Albert Sans throughout. Radii 12px cards, 16px billboard, pills for nav and buttons. Focus = paper ring offset 4px plus lift above the ledge.

STORY: The viewer sees what they were watching, resumes in one press, or walks the shelves (Films ajoutés, Séries, Albums) and opens a work's detail, all with remote, keys or mouse.

FIRST VIEWPORT: Pill nav top left (Accueil, Films, Séries, Musique), tools top right. Rounded billboard: poster on the left, backdrop behind with a left scrim, title 64px, meta, two-line synopsis, primary pill « Reprendre · 1 h 12 » in sage. Below: « Reprendre » 16:9 cards with progress and captions, then a poster shelf whose ledge runs edge to edge.

FORM: Étagère (home video shelf), grounded list position 2 of the safer re-roll, seed:7f21e487ed031d5a.

FINISH: "unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance"
