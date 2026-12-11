# withsay.ai website

- `index.html`: the site. One self-contained file with seven hash-routed views (home, try it, examples, product, study, pricing, a receipt). It is built from `docs/source/website-mockup.html`; the copy is unchanged; the top "Mockup of withsay.ai" banner was removed at the owner's request, and the in-page specimen notes stay.
- `brand.html`: the brand style guide, copied from `docs/source/brand-style-guide.html` with one bug fix (item 12 below).

## View locally

Open `website/index.html` in a browser, or serve the folder:

    python3 -m http.server -d website

Then open http://localhost:8000/. The in-browser hash check needs a secure context (`file://` or `localhost`).

## Changes from the mockup

1. The header "Book a claim audit" button is now secondary, not primary. Rule: "One primary button per view". With it primary, Home and Try it each had two.
2. Primary button hover text uses `var(--paper)`, not `#fff`. Rule: five colours only. Bug: `#fff` on dark-theme blue was 2.3:1.
3. The receipt page shows `OK` in mono caps instead of the three ✓ glyphs. Rule: "Icons: none beyond the symbol. A label in mono caps does the work an icon would."
4. The ink band ("Start here") sets its own `--mute` and `--blue` per theme, and the hard-coded `#A3A8AF` was removed. Rule: Access, 4.5:1 for text and 3:1 for lines. In dark mode the label was 1.9:1, and the focus outline on the band was 1.9:1 in both themes.
5. Band button hover inverts instead of turning yellow. Rules: "Hover inverts" and "Never yellow as a highlight".
6. The hero receipt strike animates `transform: scaleX`, not `width`. Rule: Motion, "Allowed properties: transform, stroke offset and background colour".
7. Reduced motion: section content and the top rule no longer stay 22 px offset until scrolled into view. Rule: "every animation is skipped and the end state appears at once".
8. Added a `button:disabled` style, copied from the guide, so the walkthrough's Back button at step 1 no longer looks active. Bug.
9. Added `.chip[hidden]{display:none}`. Bug: `display:inline-flex` overrode `hidden`, so the claim chips showed at step 1 before any claim had been extracted.
10. "Request an audit" now adds its mockup message after "Proposed prices, not checked against the market." Before, it replaced that sentence. Requirement: keep the in-page disclaimers.
11. Copy buttons store their label once. Bug: a double click left the button reading "Copied".
12. Segmented and tab buttons (`.seg`, `.tabs`) invert on hover, in both pages. Bug: their `background:var(--paper)` came after the generic `button:hover` rule, so hovered text was paper on paper (1:1).

Noted and not changed, because they are design drift and not rule breaks: the receipt's top edge is solid where the guide shows it dashed, and some sizes and durations are slightly off the type and motion scales. In `brand.html`, mute on paper is stated as 6.6:1 but computes to 6.25:1 (it is 6.65:1 on sheet). It still passes 4.5:1, so the figure was left as it is.
