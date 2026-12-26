# Agent orientation

Open this when the task area is unclear.
Facts stay in the owner files in [`README.md`](./README.md). This page only routes.
Open the one row that matches the change. Leave the other owners closed.

## Crate graph

For workspace crate roles, see [`CRATES.md`](./CRATES.md). Crate-specific
read-first links are in `crates/<name>/AGENTS.md` when present. Those files
own no facts.

Before the first edit in a crate, read `crates/<name>/AGENTS.md` when that file exists.

## Read first

| Task | Read |
|------|------|
| Confirm stage IO, leftover union, pin identity, silent fallback | [`invariants.md`](./invariants.md) |
| Writer roles, publish order, body queue, pins | [`concurrency.md`](./concurrency.md) |
| On-disk bytes, schema bump / refuse | [`../SCHEMA.md`](../SCHEMA.md) |
| Process RAM, body-queue caps, production evict | [`ibd-memory.md`](./ibd-memory.md) |
| io_uring vs fd; do not flatten a purpose-built machine | [`io-modality.md`](./io-modality.md) |
| Which head file (tx / header / scripthash) | [`heads.md`](./heads.md) |
| Crash, store integrity, tip-as-commit, kill-9 | [`crash-recovery.md`](./crash-recovery.md) |
| Tests, budgets, fixtures | [`../TESTING.md`](../TESTING.md) |
| Intentional Core / Electrum / Esplora differences | [`../COMPAT.md`](../COMPAT.md) |
| JSON-RPC surface | [`rpc.md`](./rpc.md) |
| Which wallet connects | [`wallets.md`](./wallets.md) |

## Ask first

Hard stops in [`../AGENTS.md`](../AGENTS.md) are proceed-or-stop rules.

Ask before any of these, including when the change looks locally justified:

- Replace a purpose-built IO machine with batched `pread` / `pwrite`.
- Bump or wipe the schema, or add an `RBITCOIN_*` knob.
- Widen who is trusted beyond [`../SECURITY.md`](../SECURITY.md).
- Merge, force-push `master`, or `cargo clean` or delete another session's `target/`.
- Open a mainnet datadir, or treat an agent-VM run as a perf result.
