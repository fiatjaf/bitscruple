# Documentation map

**One audience, one start file. One fact, one owner. Everyone else links.**

This is the only index. Do not add a second table of contents in `README.md`,
`AGENTS.md`, or a new `docs/INDEX.md`. When a fact already has an owner,
update that file — do not paste a parallel spec.

| Audience | Start | Owns |
|----------|-------|------|
| Operator / new human | [`README.md`](../README.md) → [`OPERATOR.md`](../OPERATOR.md) | Task routes into setup, operations, storage/indexes, client interfaces, and field notes |
| Product / interop | [`COMPAT.md`](../COMPAT.md) | Intentional differences, Electrum/RPC surface |
| Contributor (human) | [`CONTRIBUTING.md`](../CONTRIBUTING.md) | Getting started, principles, when to open an issue, issue and review text, review checklist |
| Agent | [`AGENTS.md`](../AGENTS.md) | Short hard rules + pointers (not a second design book) |
| On-disk | [`SCHEMA.md`](../SCHEMA.md) | Current bytes; what forces a version bump |
| Confirm / store implementer | [`invariants.md`](./invariants.md) + [`concurrency.md`](./concurrency.md) | Stage IO, leftover union, roles, tip commit |
| Tests | [`TESTING.md`](../TESTING.md) | How to run, budgets, fixtures, scenario catalog |

Workspace crate roles and dependency orientation: [`CRATES.md`](./CRATES.md).
Home-node overlays and seqsigwit-window prune: [`operator/operations.md`](./operator/operations.md).

Agent task router (not a second fact index): [`ORIENT.md`](./ORIENT.md).

[`sidechain.md`](./sidechain.md) owns everything that differs from upstream
rbitcoin. [`consensus-tests.md`](./consensus-tests.md) compares upstream with Bitcoin
Core. What it says about testnets, signet, and activation heights isn't true of
this fork, and the fuzzing and functional test harnesses that it mentions were
removed.

---

## `docs/` (this directory)

| Doc | Owns |
|-----|------|
| [`ORIENT.md`](./ORIENT.md) | Agent task router and read-first links. Open one matching row. Not a second index of facts. |
| [`CRATES.md`](./CRATES.md) | Workspace crate roles and dependency orientation. |
| [`operator/`](./operator/) | Flags, config keys, and the task guides linked from `OPERATOR.md`: setup, node operations, storage/indexes, client interfaces, and field notes. |
| [`architecture.md`](./architecture.md) | Why this node is different (Core / Fulcrum contrasts). No stage-IO table copy. |
| [`concurrency.md`](./concurrency.md) | Writer roles, publish order, body-queue, pins. Links invariants for leftover union. |
| [`invariants.md`](./invariants.md) | Confirm stage IO (the **only** copy), leftover union, store start states S0–S4, no silent fallbacks. |
| [`crash-recovery.md`](./crash-recovery.md) | Store integrity guarantee and its limits, tip-as-commit write order, kill-9, open repair, mempool sidecar 5 s lag. |
| [`ibd-memory.md`](./ibd-memory.md) | Process RAM vs page cache; body-queue soft assign; production evict APIs. |
| [`io-modality.md`](./io-modality.md) | `RBITCOIN_IO`, fd vs uring, TLS harvest, do-not-flatten machines, host A/B. |
| [`heads.md`](./heads.md) | Which head file / module (tx / header / SH). |
| [`env-knobs.md`](./env-knobs.md) | Residual `RBITCOIN_*` inventory. |
| [`operator/mainnet.md`](./operator/mainnet.md) | Mainnet runbook: catch-up, milestone, wallets after tip. |
| [`experimental-mainnet.md`](./experimental-mainnet.md) | Pointer. The runbook moved to `operator/mainnet.md`. |
| [`sidechain.md`](./sidechain.md) | The scruple sidechain: running it, wallets, pegging in and out, mining, and every rule that differs from Bitcoin. |
| [`rpc.md`](./rpc.md) | Core-class JSON-RPC subset. |
| [`consensus-tests.md`](./consensus-tests.md) | Rules we own vs Core corpora. |
| [`code-shape.md`](./code-shape.md) | Control flow, types, naming, composition (CONTRIBUTING principle 10). First cause is rule 10. Clippy: no workspace `allow` list; leftover lints are site-local with a reason. |
| [`rust-bitcoin-limitations.md`](./rust-bitcoin-limitations.md) | rust-bitcoin workarounds, and the upstream issue queue (user-facing bugs, node-only gaps, performance). |
| [`mempool-fee-estimation.md`](./mempool-fee-estimation.md) | Fee estimator notes. |
| [`errata.md`](./errata.md) | Known one-off store/confirm quirks. |
| [`wallets.md`](./wallets.md) | Which on-chain wallets connect, and the server string or RPC cookie for each. |
| [`esplora-openapi.yaml`](./esplora-openapi.yaml) | OpenAPI 3.1 shapes for the Esplora REST surface, including `?asof=`. Behavior stays owned by COMPAT.md. |

## Root (stay at root)

| Doc | Owns |
|-----|------|
| [`README.md`](../README.md) | Product pitch + short pointer table (this map is the rest). |
| [`OPERATOR.md`](../OPERATOR.md) | Task index into [`operator/`](./operator/). |
| [`CONTRIBUTING.md`](../CONTRIBUTING.md) | Getting started, principles, opening a change, issue and review text, checklist. |
| [`AGENTS.md`](../AGENTS.md) | Harness-injected agent contract (hard rules + pointers; not a second design book). |
| `crates/*/AGENTS.md` | Crate index: neighbors, read-first owners, verify command. Owns no facts. |
| [`COMPAT.md`](../COMPAT.md) | Product surface. |
| [`SECURITY.md`](../SECURITY.md) | Vulnerability reporting (email or a private GitHub security advisory), including remote denial of service. |
| [`SCHEMA.md`](../SCHEMA.md) | Current on-disk schema (`SCHEMA_VERSION` home). Any other version is refused. |
| [`TESTING.md`](../TESTING.md) | Suite, budgets, fixtures, scenario catalog. |

## Confirm stage IO (one table)

**Owner:** [`invariants.md`](./invariants.md) (“Direct IBD stage table”).

`concurrency.md`, `heads.md`, `architecture.md`, and `ORIENT.md` **link** that
table. Do not paste a second Allowed/Forbidden IO copy, including into
`AGENTS.md`.

`crash-recovery.md` owns write-order / tip-as-commit (different fact).
`ibd-memory.md` owns RAM caps (different fact).

## Adding or changing a doc

1. Find the owner in the tables above. Edit that file.
2. If the fact has no owner, add a row here in the same commit as the new file.
3. Do not resurrect `docs/future-features/`, `docs/store-format.md`,
   `docs/startup-states.md`, `docs/design-ibd-most-work-reorg.md`,
   `docs/algo-review.md`, or `COVERAGE.md`. Their content lives in SCHEMA /
   invariants / architecture / TESTING.
