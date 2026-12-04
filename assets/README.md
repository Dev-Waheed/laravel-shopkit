# Brand assets

Every image comes in a light and a dark variant. The README and docs pick the right one with `<picture>` and `prefers-color-scheme`, and the backgrounds match GitHub's page colours (`#FFFFFF`, `#0D1117`) so the art sits directly on the page.

| File | Use |
| --- | --- |
| `logo.svg`, `logo.png` | Project logo (hexagon nut holding an open kit box) |
| `hero-light.png`, `hero-dark.png` | README and docs header |
| `social-preview.png` | GitHub social preview: Settings → General → Social preview (1280×640) |
| `icons/<name>-light.png`, `icons/<name>-dark.png` | Feature icons (transparent): auth, tokens, webhooks, billing, extensions, testing |
| `architecture.svg`, `auth-flow.svg`, `webhook-flow.svg`, `billing-flow.svg`, `token-lifecycle.svg` | Diagrams, each with a `-dark.svg` twin and PNG copies for the wiki |
| `art/hero-*.png`, `art/icons-*.png` | Source artwork with no text (ChatGPT image generation, prompts below) |

## Rebuilding

```shell
python3 assets/generate.py      # logo and diagrams (SVG, light and dark)
python3 assets/compose.py       # hero, social preview and icons from art/
rsvg-convert -w 512 assets/logo.svg -o assets/logo.png
for f in architecture auth-flow webhook-flow billing-flow token-lifecycle; do
  rsvg-convert -w 2000 assets/$f.svg -o assets/$f.png
  rsvg-convert -w 2000 assets/$f-dark.svg -o assets/$f-dark.png
done
python3 scripts/build-wiki.py --repo Dev-Waheed/laravel-shopkit
```

`compose.py` draws all text (wordmark, headline, install command) on top of the art, so changing the wording never needs new art. It also lifts the subject off the generated background and cuts the icons out to transparent PNGs.

Palette: amber `#F59E0B`, indigo `#4F46E5`, teal `#0D9488`, ink `#0F172A`. Font: Inter.

**Trademarks.** Keep Shopify's logo, its green, and the Laravel logo out of ShopKit's artwork. The hero uses a generic faceted shopping bag in amber; never recolour it green, never put an "S" or any letter on it, and never use the bag on its own as the project's logo or avatar (use `logo.svg`). The names Shopify and Laravel appear in text only to describe compatibility.

## Artwork prompts

All four files in `art/` came from one ChatGPT conversation, in this order. Asking for the dark versions in the same conversation keeps the composition identical.

1. **`hero-light.png`:** "Generate an image, wide landscape 3:2. Minimal, premium, modern 3D illustration for an open-source developer tool's GitHub README (think Linear / Vercel / Raycast marketing style). Subject: a single small cluster on the RIGHT third of the frame: a softly glowing amber (#F59E0B) faceted shopping bag resting on a thin rounded glass platform, with three small floating rounded glass cubes around it in indigo (#6366F1) and teal (#14B8A6), each cube holding a simple white glyph: a link/node graph, a card, and code brackets </>. Thin smooth light trails connect the bag to the cubes. Soft studio lighting, subtle reflections, gentle depth of field. Background: perfectly flat, solid, uniform pure white #FFFFFF, no gradient, no vignette, no floor texture, no grid, no shadows reaching the edges. The left two thirds must be completely empty white space. Absolutely no text, no letters, no numbers, no logos."
2. **`hero-dark.png`:** "Now generate the exact same scene, same composition, same camera, same objects and positions, but as a dark-mode version: background perfectly flat, solid, uniform #0D1117, no gradient, no vignette, no grid, no floor texture. Make the amber bag glow a bit more and the light trails slightly brighter so it pops on the dark background. Absolutely no text, letters, numbers or logos."
3. **`icons-light.png`:** "Now a matching icon set in the exact same 3D glass + amber style. One wide 3:2 image, a 3 columns x 2 rows grid of six separate icons, each perfectly centered in its own equal cell, each icon the same size and filling about 55% of its cell, lots of even padding, nothing touching the cell edges, no grid lines or borders. Background: perfectly flat, solid, uniform pure white #FFFFFF, no shadows on the background, no gradient. Row 1: (1) an amber glass shield with a small keyhole (authentication), (2) a teal glass key with a circular refresh arrow around it (tokens), (3) an indigo glass bell with small signal arcs (webhooks). Row 2: (4) an indigo glass credit card in front of two amber coins (billing), (5) three stacked rounded glass blocks in indigo, teal and amber like puzzle pieces (extensions), (6) a teal glass lab flask with an amber check mark badge (testing). Absolutely no text, letters, numbers or logos."
4. **`icons-dark.png`:** "Now the exact same six icons, same layout, same positions and sizes, as a dark-mode version: background perfectly flat, solid, uniform #0D1117, no gradient, no shadows on the background. Slightly stronger glow and rim light so the glass reads well on dark. Absolutely no text, letters, numbers or logos."

Keep the art text-free and the icon order the same, and `compose.py` keeps working. Check any new art for anything resembling Shopify's or Laravel's logos before using it.
