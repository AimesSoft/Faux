# Building the docs

Needs mdBook 0.5.x and mdbook-mermaid:

    cargo install mdbook --version 0.5.4
    cargo install mdbook-mermaid

Build (from the repo root):

    mdbook build docs

The site goes to `docs/book/` and works straight from disk: open `docs/book/index.html`.
Nothing is fetched from the network.

Live preview while editing:

    mdbook serve docs --open

## Where things are

The content is the Markdown in `src/`, and `src/SUMMARY.md` is the page list. The theme
reads `SUMMARY.md` at build time, so the sidebar, breadcrumbs, previous/next links and
the home-page index all follow it automatically.

| File | What it does |
| --- | --- |
| `theme/index.hbs` | Page template (top bar, sidebar, content, outline rail, search dialog) |
| `theme/toc.js.hbs` | Navigation model built from SUMMARY.md, plus the code that runs before first paint (sidebar, breadcrumbs, code blocks, outline, home index) |
| `theme/book.js` | Interactive behaviour: theme switch, drawer, copy and wrap buttons, diagrams, search |
| `theme/fx-highlight.js` | Faux syntax highlighter. Update its keyword lists when the language changes |
| `theme/css/variables.css` | Colours, type and spacing for both light and dark themes |
| `theme/css/general.css` | Content typography, code, tables, callouts |
| `theme/css/chrome.css` | Layout, navigation, search, home page, print |
| `theme/vendor/mermaid.min.js` | Mermaid 11.6.0 (MIT). It only loads on pages that contain a diagram |

Search uses mdBook's generated `searchindex.js` but does its own substring matching,
because mdBook's tokenizer can't split Chinese text. Fenced code blocks tagged `fx` get the
Faux highlighter. Blocks tagged `text` (or left untagged) stay plain. Any other language
uses mdBook's bundled highlight.js.

Fonts come from the system: PingFang, Microsoft YaHei or Noto Sans CJK for Chinese, and
the platform's monospace font for code.
