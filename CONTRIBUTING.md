# Contributing

## Getting started

[`rust-toolchain.toml`](./rust-toolchain.toml) pins **rustc 1.99.1**, and
[rustup](https://rustup.rs) installs it (with `rustfmt` and `clippy`) the
first time you run `cargo` in this tree. You also need a C compiler: the
binaries link **mimalloc**, and secp256k1 compiles C.

```bash
cargo build -p rbitcoin-node -p rbitcoin-cli
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p rbitcoin-store --test suite        # one crate
cargo test --workspace                           # everything
```

[`.github/workflows/ci.yml`](./.github/workflows/ci.yml) runs the same
commands. To see that a build works, create a tiny store and exit:

```bash
./target/debug/rbitcoin-node --smoke --datadir /tmp/rb-smoke --log-level error
```

Suites, fixtures, and the [suite speed budget](./TESTING.md#suite-speed-budgets-default-tier):
[`TESTING.md`](./TESTING.md). Design: [`docs/architecture.md`](./docs/architecture.md).
Map: [`docs/README.md`](./docs/README.md). Installing a node:
[`docs/operator/setup.md`](./docs/operator/setup.md).

## Principles

Write clear, concrete technical English. Keep Core-aligned terms where we
match Bitcoin Core. Do not inject moralizing or political framing, or soften
consensus and security language. Keep a name unless a new one is clearer
engineering.

1. **One owner per fact.** The map is [`docs/README.md`](./docs/README.md).
   Update the owner file; do not add a parallel spec. Prefer
   [`docs/architecture.md`](./docs/architecture.md), [`SCHEMA.md`](./SCHEMA.md),
   and [`docs/crash-recovery.md`](./docs/crash-recovery.md) over inventing
   new design notes.
2. Follow the four layers in [`TESTING.md`](./TESTING.md). A journey is the
   default. A unit is only for the cases in
   [Units](./TESTING.md#units). A branch no peer, client, or
   operator can trigger is removed rather than covered by a unit. A new
   or expanded default-suite test stays inside the
   [suite speed budget](./TESTING.md#suite-speed-budgets-default-tier).
3. Cover new code from the surface journey, or delete unreachable lines. Do
   not add a private-helper test.
4. Target is **production server-side** node software (wallet backends, etc.).
   Tip-mode mempool and tx relay are **in scope**. `--prune-seqsigwit`
   (a 288-block witness window, not Core `-prune`) and the tests' `generate`
   are in scope. Core `-prune`, a GUI, an end-user wallet, and pool mining
   need an explicit plan change.
5. Store durability / tip commit: [`docs/crash-recovery.md`](./docs/crash-recovery.md)
   and [`docs/concurrency.md`](./docs/concurrency.md).
6. Security reports, including a remote denial of service, go through
   [`SECURITY.md`](./SECURITY.md): email
   [security@reardencode.com](mailto:security@reardencode.com), or a
   private GitHub security advisory. Either path leaves time to patch
   master and a published line before the details are public.
7. **Source-code comments are a smell.** A comment that restates *what* the
   next statements do means the code itself is not clear — prefer names,
   types, and structure that read as the algorithm.

   A comment that restates *why* those statements exist means the function
   name or signature is not carrying the contract — prefer a name and type
   that make the reason obvious at the call site.

   A comment that explains a *weird* approach usually means the language,
   library, or framework is a poor fit — prefer changing the approach or
   isolating the quirk at a named boundary.

   Most comments should not exist. Keep a comment only when a specific
   remaining clarity problem (an invariant, protocol rule, or `SAFETY`
   requirement the types cannot state) or a specific quirk of why this code
   exists (a library or workaround constraint that would otherwise look
   like a bug) still requires it.

   Crate and public-item rustdoc (`//!` / `///`) that documents a surface,
   not a walkthrough of the next line, is not this rule.
8. **Tests assert behavior, not the repo.** Default-suite tests drive a
   **shipped** function or scenario and assert an **observable** result
   (return, store after reopen, peer/RPC/log line). Do not `include_str!`
   production sources or markdown and `contains` identifiers, comments, or
   call graphs.

   Fixture JSON/hex and tests that read **datadir** bytes are not this rule.
   Prefer **one** [true journey](./TESTING.md#true-journeys) over a twin
   unit for the same reject. A `#[test]` that only calls other tests is not
   a journey.

   A unit is only for the cases in [Units](./TESTING.md#units). Behavior no peer, client, or operator can
   trigger is deleted, not unit-tested.
9. **RAM and CPU are design inputs.** This node indexes chain-scale
   structures (tens of millions of keys, hundred-MiB arrays, GiB-class
   heads). Iterating those structures is expensive. Every algorithm should
   avoid wasting RAM and avoid wasting CPU.

   Spending one to save the other is allowed only as a **named trade** —
   owner doc or rustdoc on the surface, not an accident of the first
   version that compiled. FdOnly packed `g` (`mphf_g=0`) versus mmap
   sealed `.fuse8` (`fuse8=0` heap) and SH BDZ3 occupancy (`mphf_occ=`
   supers only; occ bits are `file=`) is that kind of choice. Reclaim of
   mapped fuse/occ is drop of file pages, not swap.

   `strong_tx` stays a process-resident bit image and mempool stays a
   process `Vec` (Class C tip-last write-behind / live graph); do not mmap
   those because fuse mapping looked good.

   Write as if the structure is huge, because in IBD it is. **Address** it
   (hash, slot, page, bit offset, subscript). Do not walk everything resident
   to recover the few fields this call needs. Nested loops over a loaded
   collection are guilty until the inner work is O(what this call needs),
   not O(what exists). Tiny fixtures prove correctness, not cost
   ([`TESTING.md`](./TESTING.md)).
10. **Control flow is a type problem.** Early return; session state is a
    struct, not a dozen `mut` parameters; dispatch is a catalog of named
    handlers; boolean products become enums or methods; compose (has-a)
    instead of a 30-field god struct; one owner per algorithm.

    A replacement deletes the old branch in the same change (code-shape
    rule 9). Do not split Core-faithful opcode loops or io_uring machines
    to beat a line count. Full rules, extract policy, and clippy allows:
    [`docs/code-shape.md`](./docs/code-shape.md).
11. **Crate visibility is the production graph; the suite reads it through
    `#[doc(hidden)]`.** Library tests live in `tests/suite` and link the
    normal rlib, so an item a test reaches is `pub` with `#[doc(hidden)]`.
    Plain `pub` (no hidden) and crate-root `pub use` exist only for names
    another crate actually imports, or for a **documented** public library
    API (we do not have one).

    If we ever ship an out-of-tree library surface, write the allowlist in
    the owner crate rustdoc and then unused `pub` on **that** surface is
    intentional. rustc does not report a dead hidden item, so a change that
    removes the last caller removes the callee in the same change
    (code-shape rule 9); `#[allow(dead_code)]` is not a fix, in `src/` or in
    a suite root.

    Test hooks in production files are `#[cfg(debug_assertions)]`, and every
    debug node runs that code, so a hook is either a bounded counter (`Cell`
    / atomic increment) or **opt-in**: off until the test arms it on its
    thread. Nothing accumulates unarmed (`spindle_mark` is the pattern). The
    one process-wide hook is `rbitcoin_store::durability`'s flush switch:
    flushes run on threads a test never arms, so a suite's
    `skip_flushes_before_main!` turns it on for the whole binary under
    `--features skip-flushes` ([`TESTING.md`](TESTING.md)).

    A `cfg(debug_assertions)` gate never covers an import or re-export that
    production code uses, and it never changes a production constant or
    code path. The node redials and retries SAM on
    one interval each; a test that waits on that sleep passes the short
    duration in. Tests drive the shipped function
    (principle 8), not a second test-only wrapper or `*_for_test` backdoor.

    IO-shape pins prefer session/table instance stats or on-disk file state
    over a thread-local probe.

## Workflow

Before a commit: `cargo fmt --all`, clippy as in
[Getting started](#getting-started), and `cargo test --workspace`.
**Agents** open [`docs/ORIENT.md`](./docs/ORIENT.md) when the area is unclear.

## Commits

- Small, reviewable commits with complete sentences in the message body.
- Production code and its covering scenarios land together.
- Do **not** commit live `datadir-*/`, operator `*.log` dumps, secrets, or keys
  (see `.gitignore`).

## Opening a change

Open the pull request. A GitHub issue is optional. Open one when the
design is still a question, or when the work is large enough that other
people should see it is already claimed.

A security fix is the exception. Report it privately first
([`SECURITY.md`](./SECURITY.md)), including a remote denial of service.
That is how a patch can land on master and on a published line before
the details are public.

## Issues and reviews

Read the issue or the review thread before writing. Post a fact that is not
already there. When a person or a bot already reported the finding, skip it,
or agree with a short reply on that comment. When the comment is wrong,
say so on that thread. See [Opening a change](#opening-a-change).

A finding names the wrong result and the reason in a few plain sentences,
including the function and the line. Stop when a reader can check it. A
heading is fine when the text under it is new.

Leave these out of a finding:

- A recap of the diff, the pull request, or the code around the line.
- The same finding in the review body and again on the line. The inline
  comment is the finding. The review body is the count line
  (`0 bugs, 1 suggestion, 0 nits`) plus a finding that has no line.
- Padding around the point: praise, a tour of the author's intent, "this is
  important because", "it is worth noting", and a sentence that restates
  the one above it.

A finding to rewrite:

> Looking at `reject_refill_miss`, this function currently returns false when
> the refill is short and only continues the stored tip. This is significant
> because it means the batch occupies the gap, and a later batch from the
> proved anchor will not replace it. It would be worth considering whether
> the next locator should start at the anchor instead of the walk tip, since
> that would avoid the stall described above.

The comment to post:

> `reject_refill_miss` returns false for a short refill that only continues
> the stored tip, so that batch occupies the gap. A later batch from the
> proved anchor never replaces it, and the next locator starts at the walk
> tip.

## Code review checklist

- [ ] Behavior covered by a true journey, or by one of the exceptions in
      [`TESTING.md`](./TESTING.md). For a new `#[test]`, the PR names the
      closest existing journey and says why it does not fit. A behavior no
      peer, client, or operator can trigger is deleted. No caller-of-tests,
      no twin for the same reject.  A new or expanded
      default-suite test stays inside the
      [suite speed budget](./TESTING.md#suite-speed-budgets-default-tier).
- [ ] Core-facing RPC / P2P / Electrum / Esplora: [`COMPAT.md`](./COMPAT.md)
- [ ] No new silent dead branches
- [ ] No unused crate-root `pub` / `pub use`; suite-only items are
      `#[doc(hidden)]`; a removed caller removes its callee (principle 11).
      Tests drive shipped functions, not `*_for_test` backdoors. A
      `cfg(debug_assertions)` hook is a bounded counter or opt-in, and
      gates no production import, constant, or code path. A test that
      waits on redial or SAM retry passes that duration in.
- [ ] Store changes respect Class A/B/C and allocate-then-publish
- [ ] Experimental / milestone honesty preserved in user-facing docs when relevant
- [ ] No restating `//` comments. Remaining line comments name an invariant,
      protocol, `SAFETY` requirement, or library quirk the types cannot state.
- [ ] A doc comment or attribute still sits on the item it was written
      for. A new item goes above an existing block, and a deleted item takes
      its block with it.
- [ ] Tests assert shipped behavior, not source/docs text (`include_str!` of
      production `.rs` or markdown is not a pin).
- [ ] Hot-path algorithm is O(need) at chain scale, or the RAM/CPU trade is
      named (principle 9).
- [ ] New control flow follows principle 10 / [`docs/code-shape.md`](./docs/code-shape.md):
      early return, session structs, named dispatch, no extra boolean flags.
