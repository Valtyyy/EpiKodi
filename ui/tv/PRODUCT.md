# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

(Tauri 2 window rendering React in WebKitGTK on Linux; same UI on a living-room TV and on a desktop monitor.)

## Users

A household in front of a Linux media center: on the sofa about 3 meters from a TV, driving it with the phone remote (`ui/remote`) or a keyboard; or at a desk in front of a monitor, with mouse and keyboard. Their job: find something in their own library (films, series, music) and start it in a few presses, resume what they left off, and occasionally manage sources and settings. Secondary audience: the Epitech jury at the final demo, including a screen-reader walkthrough with Orca.

## Product Purpose

Open Mosaik (EpiKodi) turns local folders and SMB shares into a browsable library, enriched offline-first with TMDB and MusicBrainz metadata, and plays it through libmpv under a transparent webview. Success: browsing feels like a commercial streaming service (Netflix-class browse UX: billboard, rows, resume) while everything shown is the user's own files.

## Positioning

A streaming-service browse experience over a personal library that works with the network down: no catalog, no recommendations engine, no account; every artwork and synopsis is cached locally, and an unreachable share is never shown as "deleted".

## Operating Context

- Inputs: one `InputAction` stream (`up/down/left/right/ok/back`) from the phone remote and keyboard, plus mouse (hover, click, wheel, horizontal row scrolling) on desktop. Focus is the real DOM focus, moved by the in-house spatial navigation (`ui/shared/src/focus`).
- Playback: video drawn by libmpv under the webview; the UI must become transparent over it (no `<video>`/`<audio>`).
- Screens today: first-run wizard, Movies, Series (+ detail with seasons/episodes), Music (artists/albums/tracks + album detail), Sources (SMB/local), Settings (typed, hot-applied, secrets write-only, virtual keyboard), Playback overlay.

## Capabilities and Constraints

- Data available after enrichment: title, original title, year, overview, runtime, genres, cast, poster (500×750), backdrop (1280×720), episode stills, album covers; resume position and watched flag. Decision (2026-12-16): expose backdrop, overview and resume progress on the movie and series list views (Rust view structs + `pnpm gen:types`).
- Images are local (`artwork://`), never fetched from the network by the UI; posters may be missing (no key, not yet enriched, low-confidence "À vérifier").
- Colors only through `themes/<name>/theme.json` semantic roles, validated by JSON Schema and a 4.5:1 contrast check; the theme stays independent of the code (subject requirement). New roles may be added through the schema.
- 10-foot type scale: nothing under 20px; focus uses `focus:` (not `focus-visible:`), always highly visible.
- Must stay usable without metadata (no TMDB key): titles from file names, no artwork.
- Scope of the redesign: `ui/tv` only; `ui/remote` keeps its current look.

## Brand Commitments

Name: Open Mosaik. UI copy in French. Netflix is cited as the UX reference for browsing (craft bar and interaction model), not as a visual identity to copy.

## Evidence on Hand

No screenshots, logo or brand assets. Real artwork exists only in a user's enriched library; demo content must be labeled as synthetic.

## Product Principles

1. The library is the interface: artwork leads, chrome recedes.
2. Three presses to play: from launch to playback, resume first.
3. Offline is normal: missing artwork or an absent share degrades gracefully, never as an error wall.
4. One interaction model, three inputs: remote, keyboard and mouse reach everything.
5. Accessible by construction: real focus, announced changes, contrast enforced by the theme.

## Accessibility & Inclusion

WCAG-level contrast (4.5:1 enforced by the theme loader), Orca support through AT-SPI in WebKitGTK, announcements via `AnnouncerProvider`, axe tests on components, large targets for 3-meter reading.
