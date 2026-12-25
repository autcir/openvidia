# OpenVidia site

One static page that opens on a switchboard to try with your hands, then explains
OpenVidia in words: how the rotation works, what the dashboard shows, and what
the licence allows. It is a Next.js
app with `output: 'export'`, a single route, self-hosted Inter, Funnel Display
and IBM Plex Mono, and no image pipeline. The build writes plain files to
`out/`, so the page can live behind any static host or a plain GitHub Pages
branch.

The copy follows the product. Any claim that the code cannot support is left
out, including numbers, model rankings and availability promises: the site
states what the binary does and links to the repository for the rest.

## Build

```bash
cd site
npm install
npm run build      # writes out/
npm run preview    # serves out/ on :4321
```

## The switchboard

`components/Switchboard.tsx` holds the words, the buttons and what is plugged
where. They work alone. The 3D board behind them is `scene/src`, drawn with
three.js: it follows the page through the `switchboard:state` event and answers
a click on a socket or a key with `switchboard:pick`.

The bundle is committed in `public/scene`, so the site has no 3D dependency.
After a change to `scene/src`, build it again:

```bash
THREE_MODULES=/path/to/node_modules site/scene/build.sh   # a folder with three 0.188
```

A browser without a graphics card, a data saver or a card that cannot keep up
shows a photograph instead, `still.webp` or `still-tall.webp`. `/?still=board`
draws the picture they are taken from, and `/?live` skips the check of the card.
Models and surfaces are CC0: their cards are beside the files.

## Checks

The page is verified in a real headless Chromium, not by reading the markup.
The harness starts a static server over `out/`, drives the page over the
Chrome DevTools Protocol and asserts what a reader would see:

- no horizontal overflow on the page, a column, a card, a code well or a
  diagram node at 1280, 700 and 375 px;
- four code wells, each with a head, one block and a copy button, and each
  scrolling its own content instead of pushing the page wide;
- the switchboard answers its buttons: a cord moves to another model, the next
  key answers when one is out, and a board without keys says so;
- ten sections with two-digit, visible, unclipped numbers, and a rail holding
  one numbered and visible entry per section in the same order;
- the rail marks exactly the section the reader is in, and marks none at the
  top of the documentation;
- anchoring leaves the section heading clear of the sticky header;
- both dashboard screenshots load and carry a real alt text;
- text contrast of at least 4.5:1 in both schemes, and 3:1 for the decorative
  layers that are `aria-hidden`, with computed colors normalized through a
  canvas before comparing;
- three type families at most and none of them a fallback serif, with the code
  in the mono family and body text at 16px;
- tap targets of at least 44px: the theme switch, the contents button, the
  rail entries, the copy buttons and the footer links;
- both schemes really run: the harness writes the storage key the page reads,
  presses the theme button, checks the accessible name against the shown word
  and reloads to prove the choice survives;
- the phone layout hides the rail and offers a contents panel that opens under
  the header, fits the screen and closes on Escape.

```bash
cd site
npm run build
node checks/verify.cjs      # exits non-zero on the first failed check
```

Environment overrides: `SITE_CHECK_ROOT` for the built directory and
`SITE_CHECK_PORT` for the static server. The harness starts Chromium with
`--headless=new` and `--mute-audio`, and kills it with the server when it ends.

Both schemes are checked with the theme the page would pick on its own: the
bootstrap writes `data-theme` on `<html>`, which is the only attribute the
stylesheet keys off, so a stored preference, the system setting and the
absence of storage all resolve the same way.

## Our other sites

The list at the bottom of the page and the hidden data that name the publisher
are generated: `lib/family-footer.ts` and `app/family-footer.css` come from
`packages/family-footer` of our `platform` repository. The site builds from the
committed files and never needs that repository. To refresh them, from there:

```bash
node packages/family-footer/bin/family-footer.js --site openvidia --lang en --format ts --out <site>/lib/family-footer.ts
node packages/family-footer/bin/family-footer.js --site openvidia --format css --out <site>/app/family-footer.css
```

## Publish

`main` publishes the site through `.github/workflows/pages.yml`: it installs
from `site/package-lock.json`, runs `npm run build` and pushes `site/out` to the
`pages` branch, which GitHub Pages serves. The workflow runs when `site/**` or
the workflow itself changes, and `workflow_dispatch` starts it by hand. The CI
`site` job builds the same tree on every pull request, so a branch cannot reach
`main` without a build.

The export is published as a branch rather than an Actions artifact on purpose:
the artifact storage of this account is capped, and a deployment that needs a
quota nobody controls is a deployment that stops without notice. Publishing the
branch keeps the pipeline inside what the account already pays for, and the
`pages` branch carries `.nojekyll`, because a Jekyll build would drop every
directory whose name starts with an underscore and `_next` is one of them.

Pages is configured in the repository settings, not in the workflow: the source
is the `pages` branch at the root, the build type is the plain page build rather
than the Actions deployment, and the custom domain comes from the `CNAME` file
the export carries. That file is how a build served from a branch learns the
domain: an Actions deployment takes it from the settings, a branch build takes
it from the branch, and a missing one drops the domain at the first build.

The published address is `https://openvidia.studiocentos.com`: a CNAME on the
`studiocentos.com` Cloudflare zone pointing at `autcir.github.io`, as the other
AutCir sites do, and the export publishes the `CNAME` file at the root instead
of configuring the domain by hand. The site is a single route, so the root of
that domain is the whole page and no
`basePath` is needed.