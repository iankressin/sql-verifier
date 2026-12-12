---
version: 1
slug: "site-index-html"
primary_target: "site/index.html"
related_targets: []
---

# Landing page

Scope: site/index.html, the sqlws home page. Mode: Persuade.
Audience: developers who write SQL (backend, data, database people), curious and skeptical.
Job: understand what sqlws does in seconds, watch it catch a real bug in the page, then install it.
Proof: the in-page check (a small browser search over values -1, 0, 1, labeled as such) and the README's real CLI behaviour. No testimonials, numbers of users or benchmarks.
Constraints: asof family sibling (PRODUCT.md). Static HTML, CSS and JS, no build step, self-hosted fonts. User feedback on the last round: too many small labels, too many boxes, too much content.
Open decisions: final domain.

## Direction contract

THESIS: The page is the code review sqlws leaves on your query. It refuses the category default of a slogan over a row of feature cards: the product proves itself in the first viewport.

OWN-WORLD: Sibling of blockjuice. Pure black ground, Martian Mono 800 uppercase headlines ending in a violet (#b9a3ff) full stop, Space Mono 11px uppercase for nav and buttons, Geist body at 62% white with one clause in full white. White pill primary, outlined pill secondary. One 16px-radius hairline container per viewport; everything else separated by space or single hairlines. Data as hairline rows, fail red only on the breaking rows, pass green only on proofs. No eyebrows, tags, chips, section numbers or nested boxes.

STORY: The visitor sees a query with a law, watches sqlws check it right there and comment with the three rows that break it, applies the fix and sees it hold for every small database. Then they see why (one order, two payments), scan the seven laws, and copy the install command.

FIRST VIEWPORT: 1440x900. Nav 64px. Left five columns: headline "A REVIEWER THAT TRIES EVERY SMALL DATABASE." at about 64px, one body line. Right seven columns: the review panel, top-aligned with the headline: file name line, four-line diff with the LEFT JOIN line highlighted, then sqlws's comment with PAYMENTS and OUTPUT tables and two pills, APPLY THE FIX (primary) and SEE WHY. The check runs on load; signature interaction: the review lands (database count ticks, the comment unfolds), and applying the fix strikes the join and re-checks to a pass.

FORM: Dealt structure, position 3 of the decision page ("sqlws reviews the diff"), seed:0e0ccb3565d3a00e.

FINISH: "unreviewed and undocumented is unfinished; this build ends with the finish review, the verdict, DESIGN.md, and every shipping raster carrying its provenance"
