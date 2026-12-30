# Writing documentation

The [published site](https://hunglo2020.github.io/Quasar/) is built from
`docs/` with [MkDocs Material](https://squidfunk.github.io/mkdocs-material/)
whenever `main` changes. Docs are updated in the same commit as the code they
describe.

## Check and preview

```sh
python3 tools/run_wiki.py check         # links and page indexes
python3 tools/check_doc_samples.py      # compile every Rust sample
python3 tools/run_wiki.py               # preview at http://127.0.0.1:8000
```

The sample checker puts each sample in a function with `quasar::prelude` in
scope. When a sample needs more than that, a comment on the line above it
provides the missing code or skips the sample; the comment at the top of
[`check_doc_samples.py`](https://github.com/HungLo2020/Quasar/blob/main/tools/check_doc_samples.py)
shows how.

## What goes where

- **`docs/`** has one page per topic, for someone making a game. If a library
  can be used with and without components, its page covers components first and
  the library after that.
- **Crate READMEs** say what the crate is, show one example, list its features
  and link the guide. Keep them under a screen.
- **API docs** in the source describe individual types, fields and functions.
  Guides link to them and don't repeat them.
- **[Changelog](changelog/CHANGELOG.md)** entries go under `## Unreleased` in
  the newest month's page: one or two sentences on what a game can now do or
  what was fixed, plus what to change for a breaking change.
- **Issues and commits** hold the work history: audits, test logs, benchmark
  runs and acceptance criteria. Put durable conclusions in the relevant guide,
  not the run-by-run history. A guide can include a measured comparison when
  it helps a reader choose, with its workload and measurement limitations.

Every page must be linked from [the home page](index.md), or from the index of
its folder, and listed under `nav` in `mkdocs.yml` unless the configuration
intentionally excludes it (such as monthly changelog pages reached from their
index). Inside `docs/`, use relative links. For source code and examples, link
to GitHub with the full URL.

When reorganizing a guide, preserve existing paths and heading anchors where
possible; update incoming links with any move. A long reference can have a
short task-oriented section index rather than repeating the same material in
several guides. Keep platform and toolchain requirements in
[Getting started](getting-started.md#platforms-and-toolchains) and link back to
that section from specialized guides.

## Style

Write for a programmer who has made a game before and doesn't know Quasar.

- Say what the thing does in the first sentence. Then show the smallest example
  that works, then the options, then the limits.
- Use the normal technical word: *spawn*, *velocity*, *chunk*, *texture*,
  *client*. Don't paraphrase it ("things that move", "what is drawn"), and don't
  use words only the engine's authors know.
- Prefer "you" and active verbs. Keep sentences short, but let them connect;
  a page of clipped fragments is as hard to read as a page of long ones.
- Describe how it works now. No history, no "formerly", no comparison with an
  earlier version, no issue numbers.
- Don't sell. Leave out "optional", "independent", "caller-owned", "explicit"
  and "bounded" unless the reader must act on them. Don't list what a crate
  doesn't depend on.
- Give a performance number only if it helps someone decide something, and say
  what it was measured on.
- State limits plainly where the reader will run into them.
- Write headings as plain topics ("Saving a level"). Use tables for things you
  look up, not for prose.
