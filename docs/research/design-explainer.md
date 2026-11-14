# Research: a clickable design explainer

Researched 2026-11-14 against the tools' own docs, repos, LICENSE files and release notes (D2 v0.9.0 of 2026-09-07, LikeC4 v1.61.0 of 2026-11-14, Structurizr v2026.10.26, Mermaid as of 2026-11-13), plus this repo's `docs/architecture.html`, `docs/phase-4.html` and `docs/diagrams/`. Anything not stated by a source is marked **[inference]**. Where a source didn't confirm a fact, the note says so.

## 1. Question and short answer

**Question:** what is the best tool and approach to build one HTML explainer where a reader can click through the design: start at the big picture, click into a part, follow one request step by step, and jump to the ADR or code behind a box?

**Short answer:**

- **Use LikeC4** (MIT). You write one model of the system as text (`.c4` files). It builds a static site, or **one self-contained HTML file**, where clicking a box opens that box's inside view, and a "dynamic view" plays one request as numbered steps with a note per step. Boxes can carry links to ADRs and code. It has light and dark modes.
- **Runner-up: a hand-built page on top of the D2 sources we already have**: D2 `layers` for drill-down, SVGs inlined in the page so links work, and ~100–200 lines of our own JS for a step-by-step mode. Best reuse and full control of the look, but we build and maintain the clicking ourselves.
- **Not Structurizr** as the main tool: the static export drops docs and ADRs, and the server needs a paid licence when run from the prebuilt binaries. **Not Mermaid**: clicks work, but C4 support lists links as unfinished and has no drill-down. **IcePanel and Ilograph** are proprietary; good references only.
- **Keep `architecture.html`** as the long, written design page. The explainer is a second, visual way in, and each links to the other **[inference]**.

## 2. What a reader needs from it

| # | Need | Why |
|---|---|---|
| N1 | **Big picture first**: one system-context view (people, Mattermost, Gitea, BookStack, Redmine, Keycloak, LLM, our platform). | Matches the C4 "context" level; today's `context.d2`. |
| N2 | **Drill-down**: click a part (gateway, job queue, agent worker) to see its insides, and get back. | The person's main ask. |
| N3 | **Step through one request**: "a question in Mattermost becomes an answer", one step at a time, with a short plain-language note on each step. | Today this is one tall sequence diagram (`seq-question.d2`, 16+ steps). |
| N4 | **Links out** from a box or step to its ADR (`docs/adr/`) and its code (`crates/...`). | Lets a reader check claims. |
| N5 | **Light and dark**, matching the existing pages. | Existing pages do both. |
| N6 | **Static and offline**: opens from disk; publishable as a single HTML file plus SVG/JPG files; external scripts only from cdnjs/jsdelivr/unpkg, pinned; no iframes of other sites. | Publishing constraint. |
| N7 | **Text in git**, open-source licence (MIT/Apache or similar). | Project practice. |
| N8 | **Plain language**: short labels, notes in sentences. | The person's ask. |

## 3. Candidates

### 3.1 LikeC4

**What it is.** A "model as code" tool for C4-style architecture: you describe elements and relations once, then define views that pick what to show ([likec4.dev/dsl/intro](https://likec4.dev/dsl/intro/)). Licence **MIT** (repo LICENSE, via [GitHub](https://github.com/likec4/likec4)). Very active: v1.61.0 released 2026-11-14 ([releases](https://github.com/likec4/likec4/releases)).

**Drill-down.** A view can be written *for* an element (`view gateway of platform.gateway { ... }`). That view "becomes the default for the element", and a click on the element navigates to it ([views](https://likec4.dev/dsl/views/)). You can also set a custom target per view: `include x with { navigateTo view3 }` ([predicates](https://likec4.dev/dsl/views/predicates/)); since v1.60.0 this also works in deployment views ([release v1.60.0](https://github.com/likec4/likec4/releases)).

**Step-through.** A `dynamic view` lists steps as arrows (`connector -> queue 'publish job'`). Each step can have `notes` in Markdown. Steps can be grouped in `parallel`, `alt`/`else`, `loop` and similar blocks (marked experimental). A view can render as a diagram or as a classic sequence diagram (`variant sequence`) ([dynamic views](https://likec4.dev/dsl/views/dynamic/)). The docs page doesn't describe the UI for stepping, but release notes show a **walkthrough** mode with a notes panel (v1.53.0 fixed "scroll in walkthrough notes panel"), clicking between steps (v1.59.3 fix), and a sequence outline panel during a walkthrough (v1.59.4) ([releases](https://github.com/likec4/likec4/releases)). An open PR proposes "story" views that chain several views as scenes ([PR #3172](https://github.com/likec4/likec4/pull/3172)); not in a release I could confirm.

**Links to ADRs and code.** Elements can have several `link`s with a label, e.g. `link https://... 'ADR 0009'`, and the docs show a relative link "to navigate to sources" (`link ../src/index.ts#L1-L10`). Descriptions can be Markdown, loaded from a file (`descriptionFile`), and can link to other elements and views with `[[view:index]]` ([model](https://likec4.dev/dsl/model/)). The docs don't explain how relative links resolve in a built site, so absolute links to the repo host are the safe choice **[inference]**.

**Static export.** `npx likec4 build -o ./dist` writes static files; `--output-single-file` "writes the whole website into one self-contained HTML file" with hash navigation, which you can "open from disk" ([publish](https://likec4.dev/guides/publish/), [CLI](https://likec4.dev/tooling/cli/)). v1.58.0 inlined the favicon so the single file "stays self-contained" ([releases](https://github.com/likec4/likec4/releases)). `--theme light|dark` sets the default; without it the app follows the system setting ([CLI](https://likec4.dev/tooling/cli/)). There is also a `<likec4-view>` web component in one JS file that "needs nothing else at runtime", with a `color-scheme` attribute and a views-browser popup ([web components](https://likec4.dev/tooling/web-components/)). Needs Node.js 22+ to build ([publish](https://likec4.dev/guides/publish/)).

**Fit with this repo.** No D2 reuse: the model is new text in a new language, and LikeC4 draws with its own look. It can *generate* D2 from its views (`likec4 gen d2`, [CLI](https://likec4.dev/tooling/cli/)), so the model could later feed the D2 pipeline, but our hand-tuned D2 styling would not carry over **[inference]**. The single-file output fits the "one HTML file" publishing rule with no external scripts at all **[inference]**.

**Gaps.** Look and layout are LikeC4's, not ours (colours are configurable but the page chrome is theirs). File size of the single HTML file is not documented; it bundles a React app, so expect a few MB **[inference]**. Walkthrough behaviour is documented in release notes, not the docs.

### 3.2 D2 (what we already use)

**What it is.** A diagram language and CLI by Terrastruct; licence **MPL-2.0** ([LICENSE.txt](https://github.com/terrastruct/d2/blob/master/LICENSE.txt)). MPL is a file-level copyleft: changes to D2's own files must be shared, but our diagrams and pages are not affected **[inference]**. We build with v0.9.0 (2026-09-07; [releases](https://github.com/terrastruct/d2/releases)).

**Clicking.** `tooltip` shows text on hover (plain HTML `title`, no Markdown); `link` makes a shape open a URL ([interactive](https://d2lang.com/tour/interactive)). Since v0.6.9 connections can have links too ([releases](https://github.com/terrastruct/d2/releases)).

**Drill-down and steps.** A file can hold several *boards*: `layers` (each a fresh board), `scenarios` (inherit from the base) and `steps` (each inherits from the previous one) ([composition](https://d2lang.com/tour/composition)). `x.link: layers.gateway` jumps to another board; `_` in a link means the parent board; a breadcrumb bar lets you go back up ([linking](https://d2lang.com/tour/linking)). The docs say the composition docs are "incomplete".

**Export.** By default a multi-board file becomes **several SVG files**, with board links "rewritten to point to those file paths, so they work if you open the SVG and just click on it". `--animate-interval=1200` makes **one animated SVG** that shows each board for 1.2 s; the docs advise it only for "a small number of Steps". PDF (one board per page, "the most suitable medium for layers currently"), PPTX and GIF also work. There is **no HTML export** ([export formats](https://d2lang.com/tour/composition-formats), [exports](https://d2lang.com/tour/exports)). `--dark-theme` makes one SVG that switches with the system setting ([themes](https://d2lang.com/tour/themes)).

**Fit.** Full reuse of `docs/diagrams/src/*.d2`, `build.js` and the palette. But our pages load SVGs with `<img>` (see `architecture.html`), and in an image context "JavaScript is disabled" ([MDN](https://developer.mozilla.org/en-US/docs/Web/SVG/Guides/SVG_as_an_image)); links in an `<img>` SVG are not clickable **[inference]**, so the SVGs must be inlined or opened directly. The auto-animated SVG has no pause or "next" button **[inference]**.

**Gaps.** No player, no per-step notes panel, no back button beyond the breadcrumb. Those are what a hand-built page adds (3.6).

### 3.3 Structurizr

**What it is.** The reference C4 tool by the C4 model's author, using the Structurizr DSL ([README](https://github.com/structurizr/structurizr)). Older repos (`lite`, `cli`, `onpremises`, `java`) are **archived**; work now lives in [structurizr/structurizr](https://github.com/structurizr/structurizr), **Apache-2.0**, v2026.10.26. Commands are free "except for server, which requires a license when using it via our prebuilt binaries" ([docs](https://docs.structurizr.com/)); server licences start at £300/month ([pricing](https://docs.structurizr.com/server/pricing)).

**Clicking and export.** `export -format static` makes a static site with "a subset" of features: double-click to navigate, zoom, tooltips, and **animation** of dynamic views with `,` and `.` ([static site](https://docs.structurizr.com/export/static-site)). But the export renders "diagrams only (i.e. no documentation or ADRS)". The docs don't say it is a single file.

**Fit.** No D2 reuse; needs Java or Docker to build **[inference]**. Strong modelling, weaker for our "jump to the ADR" need since docs and ADRs are stripped.

### 3.4 Mermaid

**What it is.** Text-to-diagram in the browser; **MIT** ([repo](https://github.com/mermaid-js/mermaid)). Loadable from jsdelivr.

**Clicking.** Flowcharts support `click id href "url" "tooltip"` or a JS callback, but only with `securityLevel='loose'`; subgraphs can start collapsed with `@{ view: collapsed }` ([flowchart](https://mermaid.js.org/syntax/flowchart.html)). C4 diagrams exist, but the page lists "link" among "unfinished features", and the layout "does not use a fully automated layout algorithm" ([C4](https://mermaid.js.org/syntax/c4.html)).

**Fit.** No drill-down between views or step player; we would build those by hand, as with D2, but with weaker layout than D2+ELK **[inference]**.

### 3.5 IcePanel and Ilograph (references only)

- **Ilograph**: diagrams with "perspectives" and **walkthroughs** (slides that select, highlight and hide parts, with text) ([walkthroughs](https://www.ilograph.com/docs/editing/walkthroughs/)). Proprietary ("All Rights Reserved"); self-contained HTML export is a paid Pro feature ([pricing](https://www.ilograph.com/pricing.html)). Its walkthrough idea is the model for our step mode.
- **IcePanel**: hosted C4 modelling with "flows"; free tier for one editor, HTML among export formats; no open-source or self-hosted option on the page ([pricing](https://icepanel.io/pricing)). SaaS, so out as the main tool.

### 3.6 Hand-built page on D2 (baseline)

**What it is.** Our own HTML page. `build.js` renders the D2 sources (with `layers` for drill-down and `steps` for one request); the page **inlines** the SVGs and adds a little JS:

- **Drill-down:** D2 `link`s to board files, or JS that swaps the shown SVG when a box is clicked.
- **Step mode:** "Back / Next" buttons and a notes panel; each step highlights the shapes and arrow for that step and dims the rest. D2 v0.9.0 SVGs mark each shape's group with its D2 id, base64-encoded, as a class (e.g. `bW0=` is `mm` in `context-light.svg`), so JS can find shapes by name (checked locally).
- **Links:** D2 `link` to ADRs and code, or a side panel filled from a small JSON map of shape id to ADR/code links.

**Fit.** Best reuse and matches `architecture.html` exactly. Fits publishing (HTML + SVG files, no external script needed). The CSS/JS is ours to test and maintain, and the class encoding is not a documented API, so a D2 upgrade could break it **[inference]**.

### 3.7 Others checked

- **C4-PlantUML** (MIT, v2.14.0, [repo](https://github.com/plantuml-stdlib/C4-PlantUML)): C4 macros for PlantUML. Static images; no drill-down or step player of its own. No gain over D2.
- **reveal.js** (MIT, 6.0.2, [repo](https://github.com/hakimel/reveal.js)): HTML slides. Could wrap D2 step SVGs as slides with notes, but a slide deck is linear, not a map you click into **[inference]**.
- **Scrollytelling, Excalidraw**: no primary source showed a ready drill-down/step tool; not pursued.

### 3.8 Comparison

| | LikeC4 | D2 alone | Hand-built on D2 | Structurizr | Mermaid | Ilograph / IcePanel |
|---|---|---|---|---|---|---|
| N1 big picture | ✓ | ✓ | ✓ | ✓ | ✓ | ✓ |
| N2 drill-down | ✓ click opens element's view | ~ `layers` + links, one SVG per board | ✓ we build it | ✓ double-click | ✗ (collapse only) | ✓ |
| N3 step-through with notes | ✓ dynamic view, walkthrough, notes | ~ `steps` as auto-animated SVG, no notes | ✓ we build it | ~ animation keys, no notes panel confirmed | ✗ | ✓ walkthroughs |
| N4 links to ADR/code | ✓ `link`, Markdown | ✓ `link` (inline SVG only) | ✓ | ✗ docs/ADRs stripped from export | ~ `click href` | ✓ |
| N5 light/dark | ✓ follows system | ✓ `--dark-theme` | ✓ (existing palette) | not confirmed | ~ themes | n/a |
| N6 static, offline, single file | ✓ `--output-single-file` | ✓ SVG files | ✓ | ~ static folder | ✓ (CDN script) | ✗ paid / SaaS |
| N7 licence | MIT | MPL-2.0 | ours + MPL tool | Apache-2.0; server paid binaries | MIT | proprietary |
| Reuse of our D2 | ✗ new model | ✓ | ✓ | ✗ | ✗ | ✗ |
| Work for us | low–medium | low | medium–high | medium | medium–high | n/a |

## 4. Recommended approach for this repo

**Build the explainer with LikeC4; keep `architecture.html` and the D2 diagrams as they are.**

**Files** **[inference]** (layout is a suggestion):

- `docs/explainer/model.c4`: the elements once, in plain words. People (requester, channel admin); external systems (Mattermost, Gitea, BookStack, Redmine, Keycloak, LLM, Langfuse); the platform with its parts (connector, NATS JetStream with `RUNS`/`REPLIES`/`AUDIT` streams, agent worker, gateway and run-token service, three MCP servers, setup, auditor, Postgres). Each part gets a one-line `summary`, a longer `description`, and `link`s to its ADRs (e.g. ADR 0009 for the queue, 0013 for the auditor) and its crate (`crates/gateway/`).
- `docs/explainer/views.c4`:
  - `view index`: system context (N1).
  - `view platform of platform`: the building blocks (N2), so clicking "platform" opens it.
  - `view gateway of platform.gateway`, `view queue of platform.queue`: insides of the two parts the person named.
  - `dynamic view question`: "a question in Mattermost becomes an answer", the 16 steps of `seq-question.d2`, each with a 1–2 sentence `notes` (N3). Later: `write` (approval, `seq-write.d2`) and `setup` (`seq-setup.d2`).
- `docs/explainer/likec4.config.json` (project name) and a pinned CLI version in `package.json` or the build script, as the docs advise for CI ([publish](https://likec4.dev/guides/publish/)).

**Build.** `npx likec4@<pinned> build --output-single-file -o docs/explainer/dist`, run from a small `node docs/explainer/build.js` or an `xtask` step next to the D2 build. Output: one `index.html`.

**Publish.** Publish that single HTML file as its own page. Link to it from the top of `architecture.html` ("Click through the design") and link back from each element's description to the matching section of `architecture.html`.

**Effort** **[inference]**: spike half a day; first full version (context, building blocks, 2–3 inside views, the question walkthrough, links) about 1–2 days; each extra flow about 1–2 hours.

**Spike first (2–3 hours):**

1. Write `index`, `platform` and the `question` dynamic view with notes on 5 steps, and links on 3 elements.
2. Build with `--output-single-file`; open the file from disk with the network off.
3. Check: clicking "platform" drills in and back works; the walkthrough steps forward and back and shows notes; links open the ADR; light and dark both look right; the file size.
4. Check the file publishes as a page under our constraints (no external scripts it needs).

If the spike fails on look, size or publishing, fall back to the **hand-built D2 page**: inline `context`, `containers` and `seq-question` SVGs with `--dark-theme`, add D2 `link`s, and write the small Back/Next/notes script.

## 5. Open questions

- How big is the single HTML file for a model of our size, and does it publish cleanly? Not documented.
- How do relative `link`s (to `docs/adr/...`, `crates/...`) resolve in a built single file? The docs show the syntax, not the behaviour. Absolute links to the repo host avoid the question; is there a stable public URL for the repo?
- Can LikeC4's colours be set close enough to our palette (`build.js`) that the two pages feel like one? ([styling](https://likec4.dev/dsl/styling/) not checked in depth.)
- Is the walkthrough usable on a phone width? Not documented.
- Should the D2 sequence diagrams later be generated from the LikeC4 model (`likec4 gen d2`) so there is one source of truth, or is the duplication fine for now?

## 5b. Spike result (2026-11-14)

Built in about an hour: `docs/explainer/model.c4` (3 element views, one 9-step walkthrough, links to 7 ADRs, 2 pages and 3 code files), built with `likec4@1.61.0` in a `node:22` container into `docs/explainer/dist/index.html`, then clicked through in a browser. How to build: `docs/explainer/README.md`.

| Check | Result |
|---|---|
| Model valid | Yes, first try (`likec4 validate`). |
| One file | Yes: `index.html`, 4.0 MB (1.2 MB gzipped), plus an identical `404.html`. The favicon was *not* inlined (the build says so) and isn't in `dist/`; cosmetic. |
| Works offline | Yes: the browser loaded only the file itself, no other host. |
| Click into a part | Yes: the big picture → building blocks → inside the gateway, with a back arrow. The "go inside" icon appears under a box once it is selected; a plain click on a box only selects it. |
| Step-through | Yes, and better than the docs say: **Start ▶** on a dynamic view gives Stop / Previous / *n of 9* / Next, a Notes panel (Markdown rendered), the view zoomed on the current step and later steps greyed out. There's also a Sequence variant of the same view. |
| Links to ADRs and code | Yes, in each box's details dialog (Links), opening in a new tab. Relative links resolve against the built page's URL: `../../adr/x.md` from `docs/explainer/dist/` reaches `docs/adr/x.md`. |
| Light and dark | Yes, a toggle; the default follows the system. |
| Phone width | Usable: compact toolbar; the walkthrough and its notes read well; whole-diagram views are tiny until you zoom. |
| Look | LikeC4's own look (blue and grey boxes, system fonts), not our palette. Not tuned in the spike. |

**Surprises:**
- Inside a container the CLI uses a Graphviz binary by default (`--use-dot` is on in containers) and fails with "unflatten not found"; `--no-use-dot` fixes it. Without a source path it reported "no views found"; passing the folder fixed it.
- The **Share** button only offers embed code for a script that the single-file build doesn't include, with a "localhost URL" warning. Harmless, but it may confuse a reader; hiding it was not tried.
- Publishing the 4 MB file as a page was **not tried**.

**Verdict [inference]:** the recommendation holds. LikeC4 gives drill-down, a real step-through with notes, and links, with almost no code of our own. Next: model the remaining parts and two more walkthroughs (setup with `/kraki create`; a refused question that ends in an alert), tune the colours to our palette, link the explainer and `architecture.html` both ways, and add a build step to `cargo xtask`.

## 6. Sources

- D2: [interactive](https://d2lang.com/tour/interactive), [composition](https://d2lang.com/tour/composition), [linking](https://d2lang.com/tour/linking), [layers](https://d2lang.com/tour/layers), [export formats for compositions](https://d2lang.com/tour/composition-formats), [exports](https://d2lang.com/tour/exports), [themes](https://d2lang.com/tour/themes), [docs source](https://github.com/terrastruct/d2-docs), [releases](https://github.com/terrastruct/d2/releases), [LICENSE](https://github.com/terrastruct/d2/blob/master/LICENSE.txt)
- LikeC4: [intro](https://likec4.dev/dsl/intro/), [model](https://likec4.dev/dsl/model/), [views](https://likec4.dev/dsl/views/), [view predicates](https://likec4.dev/dsl/views/predicates/), [dynamic views](https://likec4.dev/dsl/views/dynamic/), [publish](https://likec4.dev/guides/publish/), [CLI](https://likec4.dev/tooling/cli/), [embed](https://likec4.dev/tooling/embed/), [web components](https://likec4.dev/tooling/web-components/), [styling](https://likec4.dev/dsl/styling/), [repo and LICENSE](https://github.com/likec4/likec4), [releases](https://github.com/likec4/likec4/releases), [PR #3172 story views](https://github.com/likec4/likec4/pull/3172)
- Structurizr: [README and LICENSE](https://github.com/structurizr/structurizr), [docs](https://docs.structurizr.com/), [static site export](https://docs.structurizr.com/export/static-site), [server pricing](https://docs.structurizr.com/server/pricing), archived [lite](https://github.com/structurizr/lite), [cli](https://github.com/structurizr/cli), [onpremises](https://github.com/structurizr/onpremises)
- Mermaid: [flowchart interaction](https://mermaid.js.org/syntax/flowchart.html), [C4](https://mermaid.js.org/syntax/c4.html), [repo](https://github.com/mermaid-js/mermaid)
- Ilograph: [docs](https://www.ilograph.com/docs/), [walkthroughs](https://www.ilograph.com/docs/editing/walkthroughs/), [pricing](https://www.ilograph.com/pricing.html)
- IcePanel: [pricing](https://icepanel.io/pricing)
- Others: [C4-PlantUML](https://github.com/plantuml-stdlib/C4-PlantUML), [reveal.js](https://github.com/hakimel/reveal.js)
- Browser behaviour: [MDN, SVG as an image](https://developer.mozilla.org/en-US/docs/Web/SVG/Guides/SVG_as_an_image)
- This repo: `docs/architecture.html`, `docs/phase-4.html`, `docs/diagrams/build.js`, `docs/diagrams/src/*.d2`, `docs/diagrams/context-light.svg`
