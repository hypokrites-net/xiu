# HTML pages

How to open a page and which keys it takes is in the [guide](GUIDE.md#html-pages). This page is for people who write
pages for Xiu, or wonder why one looks different than in a browser.

Pages run no scripts and use no network. They are meant for files that you trust. They are the Cargo feature `page`, on by
default; a Xiu built with `--no-default-features` shows none.

## What a page can use

| Part | What is allowed |
| --- | --- |
| Document | HTML in UTF-8, in a file that ends in `.html`, `.htm` or `.xhtml`. Up to 512 levels of nesting |
| Files | Only from the folder of the page and below it, by relative address, and `data:` addresses. No `..`, no other drive, no network folder. Up to 64 MiB for a file and 256 MiB for a page |
| Styles | CSS, up to 256 sheets and 8 levels of `@import` |
| Pictures | PNG, JPEG, SVG, and the first picture of a GIF. Up to 64 MiB of pixels |
| Fonts | WOFF, WOFF2, TrueType, OpenType |
| Movement | Animations of `opacity`, `filter` and `backdrop-filter`. Others jump from their start to their end. When the system asks for less motion, or Xiu's own is off, the page stands still as at the end |
| Links | To another page in the same folder, as `name.html` or `./name.html`, or to a place in the page. A web address opens in the browser after a question |
| Elements of its own | `lm-tabs`, `lm-menu`, `lm-side`, `lm-api-cards`, `lm-icon` and `lm-theme` work without scripts. [An example](../crates/xiu-draw/tests/fixtures/pages/custom-elements.html) |
| Forms | Fields, check boxes, radio buttons, lists and sliders can be used. Nothing is sent |

What is missing or not allowed is left out, and the rest is shown. If the page itself cannot be read, the window says why
and stays as it was. A fault in the drawing of a page ends that page and not the window.

A page is read again only when you ask for it (`Ctrl+Shift+R`). Xiu keeps the place and the opened `details`, and forgets
what was typed into fields. It does not remember pages after the window is closed.

## Known faults of pages

- Text in a field cannot be selected, and the mouse does not move the caret there.
- Text can be selected by dragging and as a whole, not by word, by keyboard or by touch, and not where it runs from top to
  bottom. The page does not scroll by itself at the edge of a drag.
- On a page that has `lm-` tabs or menus, `Tab` does not reach links in running text.
- There is no bar for scrolling a page.
- A menu that is opened from a bar with `position: fixed` after scrolling can stand in the wrong place, and a label in
  such a bar that lies over other text does not reach its field.
- Clicks inside a document of a frameset, and `iframe`, do not work.
- Screen readers get paragraphs, links and fields with their values, but no headings or tables, no caret in a field and
  nothing of a frameset. Up to 4,096 texts and links are told.
- A password field shows dots. A screen reader hears that it is one, and not whether it is empty.
