# Plan: review details pane gets guaranteed 1/4–1/3 of the screen + resizable split

**Date**: 2026-12-07
**Status**: PLAN ONLY — no code changed, no claim staked. Awaiting user approval.
**User ask**: on the `/shots/view` review page the details column (Marks list, note
editor, frame identity actions) is squeezed under the preview; scrolling never
reaches the second half, so details are unreachable. Fix: the bottom/details
section takes guaranteed screen space from the start (≈1/4–1/3 of the pane), and
the preview/details split is resizable.

## Current state (measured, file:line pinned)

**CSS cascade on the view page (later wins), `tools/serve.py`:**
- `SHOTS_CSS8` (1504): `.review-grid{flex:1 1 auto;min-height:0;overflow:hidden}` — the
  grid fills the locked viewport column, page never scrolls (`body.shots-view{overflow:hidden}` + `#shots-app{overflow:hidden}`, 1462–1464).
- `SHOTS_CSS8` (1505–1507): `.review-frame{overflow:auto;display:flex}`,
  `.review-side{overflow-y:auto;max-height:100%}` — the **preview side scrolls internally**.
- (1512): `@media(max-width:720px)` the grid stacks (`display:block`) and the *grid*
  scrolls; (1513) gives `.review-frame` a 12px bottom margin. (`720px` is the only
  split-collapse breakpoint.)
- `SHOTS_CSS18` (1678): `grid{gap:10px}`, `.review-frame{padding:6px}`, `.review-side{padding:.5em .6em}`.
- `SHOTS_CSS21` (1777): `grid{gap:6px}`, `.review-frame{padding:4px}`, `.review-side{padding:.3em .5em}`.
- `SHOTS_CSS23` (1821–1829): h1 is screen-reader-only; identity + details + Copy id +
  Delete live inside `.review-side` (`.side-actions`, `.frame-meta`).
- `SHOTS_CSS25` (1855–1857): `.table-wrap{overflow-y:auto;max-height:38vh}` — the Marks
  list itself is a capped inner scroller (CLAIM-1077).
- `SHOTS_CSS_VER = 30` (1575); bundle concat at 2019 ends with `...+ self.SHOTS_CSS29`.

**Markup order in `.review-grid`, `tools/serve.py` 2237–2247:**
`section.review-frame` (`.frame` preview only) → `section.review-side` whose children
are, in order: `.side-actions` (name + Copy id) → `details.frame-meta` → `#draw-form`
(hidden) → … (per-mark scripts) → `h2#marks-list` → `.table-wrap` → `#mark-editor`
→ `.frame-bottom-del` (2813–2817).

**Fit JS pins the status quo, `tools/serve.py` 2540–2575 (`__shotsFit`):**
- Frame width = `__shotsFitSize(dw,dh,parentWidth,viewportHeight-top-12)` — the
  preview grabs **all remaining viewport height** and centers via `margin:auto`.
- `.review-side` gets `maxHeight = viewportHeight - side.top - 10` — i.e. the details
  column starts where the (unconstrained) preview *ends*, anywhere, sometimes
  off-screen. That is the exact trap the user reports: no guaranteed share, so
  the bottom half is unreachable.

**Grip-collision guard:** `.handle::before` (2890-odd/1510) gives rect grips a fat
hit zone; `.handle`/`mark-x` z-order is pinned by `shots_noscroll_test.js:190,215`.
A divider must not reuse `.handle`/`.rect`/`.mark-x`.

## Design (single row that stacks, no layout fork)

```
desktop (>720px):  [ preview 2/3 | details 1/3 ]  side-by-side, divider splits grid cols
phone   (<=720px): [ preview (top, ~2/3) ]        vertically stacked,
                   [ details (bottom, 1/3) + grabber ] draggable divider
```

1. **Grid guarantees the details share from the start.** New rules (not edits —
   old string fences stay green): desktop `.review-grid{grid-template-columns:
   minmax(0,2fr) minmax(0,1fr)}`; phone (<=720px) stays `display:block` stacked,
   but the frame becomes `max-height:64vh` (~2/3) and the side starts with
   `min-height:28vh` (~1/3 incl. gap/padding — the guaranteed share).
2. **Divider + drag.** A thin `.review-split` grabber between frame and side:
   in-row on desktop (ew-resize, col widths), full-width bar on phone (ns-resize,
   row heights). Pointer drag swaps the 2/3↔1/3 proportion live, clamped
   (details never < 20% nor > 60% width; preview never < 40vh, details never <
   24vh). Clamp = the user’s “take up space from the start” is structural, so a
   minimum persists even without touching the divider.
3. **Fit JS follows the divider.** `__shotsFit` reads the divider position (CSS var
   `--review-split`, e.g. `0.67`) and sizes the frame to the preview box, not the
   whole viewport (desktop: grid column width; phone: measured split heights —
   no `viewportHeight - top` guessing). Debounced `resize` path already exists
   (2694, 120ms); repaint after drag reuses `__shotsRepaintAll`.
4. **No-JS/phone fallback:** without the divider script the static 2/3→1/3 (or
   64vh/28vh stacked) split and the existing scrollers still show every section —
   it degrades to “guaranteed share, not resizable”.

Numbers are starting points for inspection images, not gospel — adjust after the
user confirms from the live render.

## Test plan (lean, before code)

- `viewer/tests/shots_review_test.js`: fences for `SHOTS_CSS3x` (split rule,
  `--review-split` var, grabber markup, divider script hook, `__shotsFit` reads
  the var, clamps). Static pins on `serve.py` strings.
- `viewer/tests/shots_noscroll_test.js`: served-page cascade assertion that the
  details side wins a bounded ≥24vh share + divider re-share does not re-lock the
  page or break grips/mark-x z-order (extends existing resolveDecls checks).
- New live test (or `shots_drag_ctl_test.js` extension): synthetic pointer drag on
  the divider moves the split within clamps and `__shotsFit` repaints.
- Manual phone pass over `/shots/view` (gates are host-blocked on
  `chrome-headless-shell-mac-x64` SIGILL — observed; document as blocked).

## Claim + gates

- Stake **CLAIM-1083** (`tools/claim.sh stake CLAIM-1083 "Review: guaranteed details share + resizable preview/details split" --files tools/serve.py,viewer/tests/shots_review_test.js,viewer/tests/shots_noscroll_test.js` — next free ID per `claim.sh prospect`) *before* touching code.
- `SHOTS_CSS_VER 30 → 31`, new `SHOTS_CSS30`, appended to the 2019 concat.
- Gates: `python3 -m py_compile tools/serve.py`, all 5 shots suites,
  `cargo test -p tessera-render -p vectra-layer-viz`, wasm check.
  Validate.sh remains red on the pre-existing fixture pins (CLAIM-915/2cff9c5) —
  same deliberate bypass precedent.

## Open questions for inspection (need images or live page, not decided unilaterally)

1. Desktop default 2/3↔1/3 vs. a wider details column for long note lists?
2. Divider default position vs. user-persisted (localStorage per frame)?
3. Whether `.frame-bottom-del` (Delete this frame) stays pinned under the side
   or moves into the preview header area.
