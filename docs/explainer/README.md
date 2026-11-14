# Clickable design explainer (LikeC4 spike)

`model.c4` describes the platform once; LikeC4 builds a clickable page from it:

- **The big picture** → click the platform → **Building blocks** → click the MCP gateway → **Inside the MCP gateway**. The back arrow goes up again.
- **A question becomes an answer**: press **Start ▶** and step through with Next / Previous; each step has a note.
- Each box's details (the icon in its top-right corner) list its links to ADRs, pages and code.

## Build

LikeC4 needs Node.js 22 or newer, so it runs in a container (nothing to install). From the repo root:

```sh
docker run --rm -v "$(pwd)/docs:/docs" -w /docs/explainer node:22 \
  npx --yes likec4@1.61.0 build --no-use-dot --output-single-file --base ./ -o /docs/explainer/dist /docs/explainer
```

On Windows Git Bash, prefix it with `MSYS_NO_PATHCONV=1` and use `$(pwd -W)`. `--no-use-dot` keeps LikeC4's built-in layout engine; without it, inside a container it looks for a Graphviz binary that the image doesn't have.

The result is `dist/index.html`, one self-contained file (about 4 MB). Open it from the repo, so the relative links to `docs/adr/`, the other pages and `crates/` resolve. `dist/` is a build output and isn't committed.

Check the model without building: the same command with `validate` instead of `build ...`.
