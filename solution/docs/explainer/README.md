# The clickable explainer

[`docs/explainer.html`](../explainer.html) is one self-contained page that explains the system three ways, plus walkthroughs. Open it from the repo (a browser, no server needed), so its links into `docs/adr/`, `docs/tickets/` and `crates/` work. The menu at the top left lists every view:

1. **Structure:** the big picture → building blocks → inside the agent, the run token service, the gateway, the MCP servers and NATS; and the quality tools. Click a box, then the small icon under it, to go inside; the back arrow goes up.
2. **Decisions:** all ADRs, grouped by theme, with the arrows where one changes another; one view per theme with the parts each decision shapes.
3. **Build story:** the phases in order; each phase view shows the system after it, with that phase's new parts in amber, its tickets and its results.
4. **Walkthroughs:** press **Start ▶** and step through: a question becomes an answer, an eval run, a poisoned wiki page, three refused questions become an alert, `/kraki create`, a write with approval. Each step's note links its ADR and ticket.

Every box's details (the icon in its top-right corner) list its links: ADRs, tickets, pages, code.

## How it's made

- **By hand**, in `src/`: `model.c4` (the parts and how they connect), `views-structure.c4`, `decisions.c4` (how decisions change each other), `build-story.c4`, `walkthroughs.c4`, `spec.c4` (kinds, colours, phase tags). The language is [LikeC4](https://likec4.dev) (MIT).
- **Generated** by `cargo xtask explainer`:
  - a part names its ADRs and tickets with a comment line, `// refs: 0001 0006 P1-03`, which becomes links on the part and an arrow from each ADR box to it;
  - notes and descriptions cite with `{{adr 0001}}` and `{{ticket P1-03}}`, which become links;
  - the ADR boxes (number, title, status, the "We decided" sentence) and the decision views come from `docs/adr/*.md`; ticket titles and states from `docs/tickets/README.md`.
- **Checked** on every build: every id must exist, and every ADR and every finished ticket must appear somewhere. `cargo xtask explainer --check` runs only the check.

The plan behind it: [PLAN.md](PLAN.md). The research and the spike: [design-explainer.md](../research/design-explainer.md).

## Build

```sh
cargo xtask explainer
```

It writes the expanded sources to `build/` (ignored), runs `likec4@1.61.0 build --output-single-file` in a `node:22` container (LikeC4 needs Node 22; nothing is installed on the host), and copies the result to `docs/explainer.html`, which is committed so nobody needs to build it. Docker must be running. Inside the container `--no-use-dot` is needed: otherwise LikeC4 looks for a Graphviz binary the image doesn't have.

## Known quirks

- The **Share** button offers code to embed the views on another site; it doesn't apply to a local file.
- A plain click on a box selects it; the "go inside" icon appears under it.
- The page is about 5 MB, almost all of it the LikeC4 app itself.
