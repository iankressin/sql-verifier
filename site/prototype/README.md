# sqlws site: PROTOTYPE, throw me away

**Question:** what should the sqlws landing page and articles page look like?

**Plan:** four landing variants and three articles-page variants, all static HTML in this throwaway folder. Each page has a floating bar at the bottom to switch between variants. This is a new page with nowhere existing to host it (sub-shape B of the prototype skill).

## Run it

```sh
just prototype-site
```

Then open <http://localhost:8000/>. You can also open `site/prototype/index.html` straight from disk.

`index.html?variant=B` opens landing variant B. `articles/index.html?variant=C` opens articles variant C. You can also use the ← and → keys or the arrows on the bar.

| Page | Key | Variant | File |
| :--- | :--- | :--- | :--- |
| Landing | A | Story scroll | `landing/a.html` |
| Landing | B | Playground first | `landing/b.html` |
| Landing | C | Step-through deck | `landing/c.html` |
| Landing | D | Spot the bug | `landing/d.html` |
| Articles | A | Docs reader, three columns | `articles/a.html` |
| Articles | B | Index, then focused reader | `articles/b.html` |
| Articles | C | Handbook, one long page | `articles/c.html` |

## Visual language

Round 2 matches the look of the asof family (asof.sh and blockjuice.asof.sh). It is dark only, with a dot-grid ground and Martian Mono for the interface, headlines and code. Prose is in Geist. Panels have hairline borders, file-name tabs and status bars. sqlws takes lavender as its accent; asof uses coral and blockjuice uses red. PASS is mint and FAIL is red. All of it lives in `shared/family.css`.

## Shared pieces

* `shared/family.css`: the family tokens and a few primitives (eyebrow, panel, tabs, tag, chip, button, status bar, syntax colours).
* `shared/switcher.js`: the variant bar. It stays hidden on any page that carries `<meta name="sqlws-env" content="production">`.
* `shared/toy.js`: a brute-force checker for the `orders` and `payments` example. It tries every database with up to 3 rows per table, using the values -1, 0 and 1. sqlws itself does not enumerate like this: Z3 reasons about every value at once.
* `shared/examples.js`: real `sqlws` output copied from the README.
* `shared/articles.js` and `shared/article-render.js`: the article content and a small renderer.

## Verdict

Not picked yet. Once a variant wins, fold it into a real site, then keep this folder on a throwaway branch only.
