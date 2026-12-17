# Presentations

This directory contains a Quarto presentation explaining the `subparse` package.

## Files

- `subparse.qmd` — Quarto RevealJS presentation source
- `react-setup.html` — React, ReactDOM, and Babel CDN scripts plus styles used by the interactive React components in the deck

## Render or preview

From the repository root:

```bash
quarto preview presentations/subparse.qmd
```

Or render a standalone HTML file:

```bash
quarto render presentations/subparse.qmd
open presentations/subparse.html
```

## React.js components

The deck uses React components written with JSX in raw HTML blocks. `react-setup.html` loads:

- React 18 (UMD build)
- ReactDOM 18 (UMD build)
- Babel Standalone (to compile JSX in the browser)

Because these are loaded from CDNs, viewing the rendered presentation requires network access. To make it fully offline, download those scripts into this directory and update `react-setup.html` to reference local files.
