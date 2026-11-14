# Plan: a clickable explainer of the design and how it was built

One HTML file (`docs/explainer.html`), built with LikeC4 (spike result: `docs/research/design-explainer.md`, section 5b). Three ways in, each linking to the others:

1. **Structure, what it is.** The big picture → building blocks → inside the agent, run token service, gateway, MCP servers, NATS; plus the quality tools.
2. **Decisions, why.** All ADRs as boxes, grouped into four themes (access and identity, chat, config and setup, quality and safety), each linked to the parts it shapes; arrows where one ADR changes another.
3. **Build story, how.** A phases overview (0 → 1 → 2 → 3 → 3.1 → 4 → 5), one view per phase with its new parts highlighted, its tickets and results, and what was dropped.

Plus **walkthroughs** (Start ▶): a question becomes an answer; an eval run without Mattermost; a poisoned wiki page; three refused questions become an alert; `/kraki create`; a write with approval. Each step's note cites its ADR and ticket.

## Keeping it true

- **By hand** (`docs/explainer/src/*.c4`): parts, arrows, phases, walkthroughs. A part names its ADRs and tickets with a comment line, `// refs: 0001 0006 P1-03`; notes and descriptions cite with `{{adr 0001}}` and `{{ticket P1-03}}`.
- **Generated** (`cargo xtask explainer`): the ADR boxes (number, title, status, decision sentence, link) from `docs/adr/`, the "shapes" arrows from the refs, the decision views, and links for every ref and citation, from `docs/tickets/README.md`.
- **Checked on every build:** every id must exist; every ADR and every finished ticket must appear somewhere. Otherwise the build fails.

## Readability rules

At most about 12 boxes per view; a one-line description on every view; plain words on boxes, detail in the details dialog and links; notes of 1–3 sentences ending with their ADR and ticket; the palette of `architecture.html`.

## Milestones

| | What | Done when |
|---|---|---|
| M1 | Generator, decision map, id and coverage check | All ADRs on the map; an unknown id fails the build |
| M2 | Structure views | Big picture → blocks → inside 5 parts; every part tagged with its ADRs and tickets |
| M3 | Build story | Phases overview and 7 phase views with new parts highlighted and results |
| M4 | Walkthroughs | The 6 walkthroughs, every step citing ADR and ticket |
| M5 | Polish | Palette, links both ways with `architecture.html`, README, `cargo xtask explainer` |

The built file is committed so anyone can open it from a clone without Docker; the build check keeps it in step.
