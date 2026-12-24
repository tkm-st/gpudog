# Writing documentation

This site is built with [Zensical](https://zensical.org/) from the Markdown
files in `docs/`. The configuration is `zensical.toml` in the repository
root.

## Requirements

Building the site needs only [uv](https://docs.astral.sh/uv/). `uvx`
downloads Zensical into a temporary environment, so nothing has to be
installed in the project. The full documentation check,
`scripts/check.sh docs`, also needs npx, python3 and git; see
[Running all checks](building.md#running-all-checks).

## Preview

```shell-session
$ uvx zensical serve
```

Open <http://localhost:8000/gpudog/>. The page reloads when a file changes.

## Build

```shell-session
$ uvx zensical build --clean
```

The static site is written to `site/`, which is ignored by Git.

## Adding a page

1.  Create the Markdown file under `docs/`.
2.  Add it to `nav` in `zensical.toml`.
3.  Lint it:

    ```shell-session
    $ npx --yes markdownlint-cli2@0.24.0 "docs/**/*.md"
    ```

## Theme

The palette (`primary` and `accent` both set to `custom`, so the colours come
from the stylesheet) and the header logo (`lucide/dog`) are set in `zensical.toml`.
Additional styling is in `docs/stylesheets/extra.css`, loaded through
`extra_css`:

*   black text, links, buttons and diagrams in the light scheme, and white
    ones in the dark scheme;
*   grey notes, while warnings keep the theme's colour so they stand out;
*   a thin neutral line under `h2` and a shaded table header row;
*   the centred introduction (`gd-hero`) and card widths of the home page.

The top-level `nav` entries are the tabs under the header.

## Components

*   **Tabs** hold alternatives of which a reader needs one, such as Docker or
    a package. Do not put headings that other pages link to inside them.
*   **Cards** are a list inside `/// html | div.grid.cards`, used on the home
    page.
*   **Admonitions** (`!!! warning "Title"`) are for what readers must not
    miss, one paragraph each.
*   **Diagrams** are `mermaid` code blocks. The reader's browser downloads
    Mermaid from a CDN, so the text must also make sense without them.

Tabs and cards use the `///` block syntax, whose content is not indented, so
markdownlint checks it like the rest of the page:

```markdown
/// tab | Docker

Text and code blocks.

///
```

## Style

*   Write in English.
*   Describe what the code does now, not what is planned. Check option names,
    defaults and messages against the source before documenting them.
*   Use `*` for bullets, followed by three spaces, and four-space
    indentation for nested content, as required by `.markdownlint.json`.
*   Use the terms defined in [Concepts](../concepts.md), such as **CUDA
    number** for client device numbers and **daemon GPU number** for the
    daemon's numbering.
*   Give every code block a language. Use `shell-session` for commands with a
    `$` prompt and any output they show, and `text` for output on its own.
    The copy button of a `shell-session` block leaves out the prompt and the
    output.

## Review

Review a documentation change against the style rules above and the docs
map in `AGENTS.md` ("Agent profile"): readability, concise but complete
wording, correctness against the code, and consistent terms. Then run
`scripts/check.sh docs`.
