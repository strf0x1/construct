# Construct branding

The faceted diamond echoes Construct's terminal icon. The default palette is
lavender and silver; blue and jade are alternatives.

| File | Palette |
| --- | --- |
| `logo.png` | Lavender / silver (primary) |
| `logo_blue.png` | Ocean / ice |
| `logo_jade.png` | Jade / mint |

All three logos are transparent PNGs generated with OpenAI's built-in image
tool. The accompanying `*.prompt.txt` files record their generation prompts.
They were recolored from the same amber diamond reference.

## Landing page

[The landing page](../site/index.html) adapts the TUI splash wordmark and diamond alongside an
isometric network drawn in SVG by `site/network.js`. The diagram respects
reduced motion and has a pause button. The peer sessions in `site/demo.js`
are illustrative and run entirely in the browser.

Preview with `python3 -m http.server 8193 --directory site --bind 127.0.0.1`.
The /docs/ routes require the separate [docs build](../docs-site/README.md).
