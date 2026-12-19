# Maintaining this wiki

The wiki is the [MkDocs Material](https://squidfunk.github.io/mkdocs-material/)
site built from `docs/` and published at
<https://hunglo2020.github.io/Quasar/>. The
[Wiki Pages workflow](https://github.com/HungLo2020/Quasar/blob/main/.github/workflows/wiki-pages.yml)
checks, builds and deploys it whenever `main` changes a file under `docs/`, the
site configuration or the checker; it can also be started by hand from the
Actions tab. Every page also reads normally on GitHub.

## Check and preview

```sh
python3 tools/run_wiki.py check   # directory indexes and local links
python3 tools/run_wiki.py         # check, then preview at http://127.0.0.1:8000
python3 tools/run_wiki.py build   # check, then a strict build into site/
```

The first run creates `.venv-wiki/` with the packages in
`requirements-docs.txt`. Run `check` after every documentation change; run
`build` when you change `mkdocs.yml` or add a page to the navigation.

## Rules

- **Docs change with the code, always.** Every change that adds, changes or
  removes behaviour updates, in the same commit, the guide in `docs/`, the
  crate or example README and the top-level README that describe it, plus an
  entry under `## Unreleased` in the changelog. New examples go on the
  [examples](examples.md) page. A release is not cut while any doc describes
  something that is no longer true.
- **Every directory has one index.** `index.md` (or `README.md`, `home.md`, or
  a page named after the directory) links to every other page in that
  directory and to each child directory's index. `tools/check_docs.py` fails
  when one is missing.
- **Add new pages to the navigation.** Put a new guide in the right section of
  `nav` in `mkdocs.yml` and link it from the [home page](index.md) or its
  directory index, in the same change.
- **Link inside `docs/` relatively.** Link source code, examples and crate
  READMEs outside `docs/` with a full GitHub URL
  (`https://github.com/HungLo2020/Quasar/blob/main/...`); the published site
  only contains `docs/`.
- **Keep published URLs.** When you move or rename a page, update every
  incoming link and the navigation, and keep heading names stable where you
  can: other pages link to them.
- **Say what is current.** Guides describe `main`. Plans, audits and measured
  results go under [History](history/index.md), [Benchmarks](benchmarks/index.md)
  or [Measurements](measurements/index.md) with their date and version, and a
  guide that relies on them says so.
- **Write for someone building a game.** Lead with what the reader needs to
  do, give working commands and short examples, and explain constraints and
  pitfalls. Link to the code for implementation details instead of restating
  it.
- **Record releases in the changelog.** Every release has a section in
  [the changelog](changelog/CHANGELOG.md); see that page for the rules.
