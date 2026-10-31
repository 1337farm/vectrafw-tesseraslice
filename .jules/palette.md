## 2024-10-27 - [Missing label 'for' attributes in forms]
**Learning:** Found multiple form inputs (Nozzle, Bed, Ambient temperature inputs) in `viewer/index.html` missing explicit `for` attributes on their `<label>` elements. Explicit label associations are important for click-to-focus and screen reader accessibility, particularly for numeric inputs where context is vital.
**Action:** Always ensure `<label>` elements use the `for` attribute referencing the `id` of their target `<input>`, or wrap the `<input>` directly inside the `<label>`. This ensures robust accessibility for assistive technology and improves the hit area for mouse users.

## 2024-10-28 - [Accessible Focus Indicators & ARIA labels]
**Learning:** Adding `:focus-visible` outline styles with design tokens (`--accent`) significantly improves keyboard navigation accessibility across all interactive components in the design system, and providing descriptive `aria-label` attributes to icon-only SVG buttons gives necessary context for screen reader users.
**Action:** Use `:focus-visible` with a uniform design token color (e.g. `var(--accent)`) as a global pattern for outline visibility, and always provide an `aria-label` attribute corresponding to the `title` tooltip for icon-only `<button>` elements.

## 2024-11-20 - [Accessible Custom Dropdowns]
**Learning:** Custom interactive elements behaving as dropdown triggers (like `#hud-header`) need explicit keyboard and screen reader support. Merely relying on `click` listeners prevents keyboard users from expanding the content.
**Action:** When creating custom dropdown toggles, always apply `role="button"`, `tabindex="0"`, `aria-expanded`, and `aria-controls` to the toggle element. Ensure JavaScript adds `keydown` listeners for 'Enter' and ' ' (Space) to activate the toggle, and actively synchronize the `aria-expanded` state on both toggle activation and external click-to-close events.
## 2025-02-18 - Nested Interactive Elements in Toggles
**Learning:** Custom UI dropdown toggles with `role="button"` that contain nested interactive elements (like `<button>`) violate a11y standards because interactive controls cannot be nested. Furthermore, merely adding `role="button"` to a `div` does not automatically make it accessible; it requires explicit keyboard event listeners (`Enter`, `Space`) and dynamic synchronization of the `aria-expanded` state.
**Action:** When implementing custom interactive elements like collapsible headers, remove any nested `<button>` or `<a>` tags and replace them with decorative elements like `<span aria-hidden="true">`. Additionally, always attach both `click` and `keydown` event handlers to properly synchronize state across modalities.
