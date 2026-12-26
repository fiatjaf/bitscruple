# Agent notes

Documentation map (one owner per fact): [`docs/README.md`](docs/README.md).
When the task area is unclear, [`docs/ORIENT.md`](docs/ORIENT.md) routes.
Open the one row that matches the change. This file is the harness-injected
hard-rule contract. It points. Design and procedures stay in the owner doc.
Do not paste them here.

## Where to read

| You are about to | Open |
|------------------|------|
| Edit Rust | [`CONTRIBUTING.md`](CONTRIBUTING.md) principles 7–11 and [`docs/code-shape.md`](docs/code-shape.md) |
| Write or consolidate tests | [`TESTING.md`](TESTING.md) (Canonical shared fixtures) |
| Edit `crates/<name>/` | `crates/<name>/AGENTS.md` when it exists, then its one read-first row |
| Touch store, IBD, schema, or IO | The matching row in [`docs/ORIENT.md`](docs/ORIENT.md) |
| Write an issue, review, or PR body | [`CONTRIBUTING.md`](CONTRIBUTING.md#issues-and-reviews) |

## Hard stops

These wreck a session if you skip them. The owner has the procedure.

- No production change without a test that fails first. Docs, comments, and formatting need no tests. Do not open a mainnet datadir here. Perf A/B is operator-host only.
- Do not leave a second path beside the one a change adds. Delete the old branch in the same change. [`docs/code-shape.md`](docs/code-shape.md) rule 9.
- Do not load `cargo test`, clippy, or rustc stdout into the session. Redirect to `/tmp`; read the exit code, failure names, and at most ~80 lines of tail.
- Do not merge unless asked. Never commit the plan onto `master`.
- Issue, review, and pull-request text follows [`CONTRIBUTING.md`](CONTRIBUTING.md#issues-and-reviews).

Ask before the changes listed in [`docs/ORIENT.md`](docs/ORIENT.md) (Ask first).
