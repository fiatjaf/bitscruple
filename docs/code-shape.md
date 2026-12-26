# Code shape

How production Rust in this tree should read. Principles 7–9
([`CONTRIBUTING.md`](../CONTRIBUTING.md)) still own comments, tests, and
RAM/CPU. This file owns **control flow, types, naming, and composition**.

Confirm stage IO, leftover union, and store roles stay in
[`invariants.md`](./invariants.md) / [`concurrency.md`](./concurrency.md) —
do not restate them here.

---

## Rules

1. **Early return.** Reject, `continue`, and `?` first. Do not nest four
   levels of `if` / `match` / `for` to reach the work.

2. **Session state is a type.** More than a handful of related `mut`
   parameters is a struct (`PeerFollowState`, `ElectrumConn`). Do not thread
   twelve booleans and maps through a dispatch function.

3. **Dispatch is a table.** `match method` / `match NetworkMessage` arms
   call named handlers. Help text, method lists, and dispatch share **one**
   catalog so they cannot drift.

4. **Boolean products become enums or methods.** `IndexMode` methods, not
   five independent flags at every call site. `PendingSendCmpct::{None, Lb, Hb}`,
   not `AtomicU8` 0/1/2. Four `bool`s in one orchestrator is an enum.

5. **Composition, not a 30-field god struct.** `ChainHub` *has* held bodies
   and mining knobs; `Query` *has* SH write-behind. Keep façade methods on
   the outer type so callers do not churn.

6. **One owner per algorithm.** Display-order 32-byte hex lives in
   `rbitcoin-primitives`. A mempool admit walk used by accept and
   test-accept is one helper. Do not copy reverse-then-hex or pin-view
   forks into each crate.

7. **Names say the pick rule.** `TxidResolveMode::TipOnly` versus
   `TxidResolveMode::TipThenAny`. In one crate, `hub` is not both `ChainHub`
   and `PeerHub` without a qualifier (`chain` / `peers`).

8. **Do not split to beat `wc -l`.** Bitcoin script's opcode `match`,
   io_uring machines, and MPHF construction stay dense on purpose. A peel
   needs a **named seam** (two stages, two protocols, two roles).

9. **One path.** A change that replaces a behavior deletes the old branch
   in the same change. Do not leave the old way behind a flag, a
   thread-local, a test-only wrapper, or a second function that does the
   same job. Confirm-stage IO has the same rule in
   [`invariants.md`](./invariants.md).

10. **First cause.** A wrong result is fixed in the type that already owns
    the fact. Do not add a downstream parser of that type's `Display`, or
    of any other rendered text, to recover a distinction the type already
    made. `ConsensusError` owns a header failure. `block_reject_reason` is
    the BIP22 text. A caller that needs the reason matches the error. A
    change that replaces a text parser deletes that parser in the same
    change (rule 9).

---

## Extract under tests

Behavior-preserving moves still follow Red → Green → Refactor: a
failing test first, then the change, then the cleanup. This is a **move**, not a second
implementation:

1. Find the existing production implementations and every caller.
2. Choose the crate that owns the concept (rule 6).
3. If an arm has no observable assert, add one **before** moving the code.
4. Green is the extract only — no new branches. Wrap the old API, switch one
   caller at a time, keep `cargo check -p <crate>` compiling.
5. Delete the old path, the unused flag, and restating comments.

Do not invent a failing test for a pure move that is already pinned.
Do not copy the helper into a test-friendly crate and leave the original
(Miri peels included).

---

## Lint

CI is `cargo clippy --workspace --all-targets -- -D warnings`.

`rbitcoin-log`, `rbitcoin-mempool`, `rbitcoin-rpc`, `rbitcoin-electrum`,
`rbitcoin-esplora`, and `rbitcoin-cli` are `#![forbid(unsafe_code)]` on
each crate root (`lib.rs`, and `rbitcoin-cli`'s `main.rs`). A new `unsafe`
block in those libraries fails the build. Integration tests are separate
crates and are not covered. Store, net, consensus, primitives, node, query,
and ibd stay open: they call FFI.

`unsafe_op_in_unsafe_fn` is workspace deny. An `unsafe fn` wraps each
unsafe operation in its own block. The four `loc_simd` helpers are a
site allow: the body is one target-feature intrinsic sequence, and the
contract is the function's `# Safety` section.

`undocumented_unsafe_blocks` is workspace deny. Each `unsafe` block and
`unsafe impl` has a `// SAFETY:` comment on the preceding line. A wrong
positive is a site `#[allow(clippy::undocumented_unsafe_blocks)]` with a
one-line reason. Do not allow it crate-wide.

Production code avoids bare `.unwrap()` / `.unwrap_err()`. Write
`.expect(reason)` or return the error.

When an integer `const` already names a value, write the name, not the `0x`
literal. A new opcode byte belongs in `script_opcode.rs`.

Store and mempool pages are written through the `TableFile` write door
(`write_at`, `write_at_pwrite`, `write_uncommitted`, `pwrite_all`,
`persist_hwm`, `persist_logical_len`, `write_trailer`), which does the
armed-page check. A new write of a live page that already holds committed
bytes goes through `page_guard`.

**Goal:** no `[workspace.lints.clippy]` `= "allow"`.
A lint that is wrong for one item is `#[allow(clippy::lint)]` on **that
item**, with a one-line reason (Core-faithful opcode loop, wire layout,
dispatch bag, `result_large_err` on a public error enum, …). Do not add a
new workspace or crate-wide allow. Do not flatten an
io_uring machine, or split `interpreter.rs` to silence a lint.

Complexity still drops because the types got better, not because clippy
denied a Core-faithful loop. That is a **site** allow on that function, not
a standing workspace `cognitive_complexity` allow.

Suite roots (`tests/suite.rs`) carry no `#![allow(...)]` either: the test
tree is linted like `src/`. Suite visibility and test-hook gating:
[`CONTRIBUTING.md`](../CONTRIBUTING.md) principle 11.

`cognitive_complexity` is workspace `warn` (nursery opt-in). A leftover
Core-faithful loop or dense surface test is a **site** allow — do not
flatten io_uring or split `interpreter.rs` to silence it.

---

## What this file is not

- Not confirm stage IO (that is [`invariants.md`](./invariants.md)).
- Not a license to flatten uring, `idx_body_pipeline`, or the IBD confirm
  OS pipeline.
