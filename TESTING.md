# Testing guide

## Preference order (dev-cycle aware)

The default test is a [journey](#true-journeys): a significant sequence of
events that could happen to a running node. It asserts that rbitcoin handles
the whole sequence correctly. The other layers are the only exceptions: Core
vectors, randomized checks, and the two kinds of [unit](#units).

| Layer | What it pins | Use it when |
|-------|----------------|-------------|
| Journey | One node living through a sequence of events | The default. The outcome is a response, a push, a reject, bytes on disk, or a tip after reopen |
| Spec | The behavior matches Bitcoin across inputs we will not write by hand | Core script, sighash, and BIP341 corpora |
| Model | Randomized operations | A seeded random run checked against a recount |
| Unit | Consensus boundary arithmetic, and on-disk format or crash cases | Only as [Units](#units) describes |

One entry per outcome: the journey or the unit, not both for the same case.
Core JSON corpora stay one script suite.

If no peer, client, or operator can cause the behavior, delete the behavior
and its test in the same change.

### True journeys

A journey is one setup and one story.
A peer, a client, or an operator does a sequence of things to one node.
The story reads like something that happens to a node on the real network. For example, a node with a full mempool and orphans waiting for a parent goes through a reorg.

Steps do not have to depend on each other. Put them in one `#[test]` whenever one node could really live through them in that order, and prefer the larger journey.
Carry the same node through the whole story. A test that builds a fresh node or component for each case is a list, not a journey, however long it is.
A `#[test]` whose body only calls other tests is not a journey either. Write the steps on one node, and do not keep the old tests as private functions the new one calls.

Each step asserts what a peer, client, or operator would observe: a response, a push, a reject, bytes on disk, a tip after reopen.
Start the assert message with the name of the step, so a failure says where the story broke.
A tip after reopen, and data a reopened node serves, are journey results.
Include rare events that really happen: a subscriber falls behind, a witness is pruned, or a call hits a cap and returns an RPC error while ping still works.

Before adding a `#[test]`, look for a [catalog](#scenario-catalog) journey to extend. If none fits, name the closest one in the PR and say why it does not fit.
When the journey covers what a smaller test asserts, delete the smaller test in the same commit.

Act through RPC, P2P, Electrum, Esplora, the command line, or a reopen. Call internal functions only for a fact those surfaces cannot show.
If a test file calls the same internal function many times, use one helper, so a signature change is one edit.
Do not assert a thread-local, a counter the client does not share, or a helper's name. If the only proof lives there, it is not the contract yet.

Start a second setup only when one node cannot live through the whole story: two networks, or a tall chain the rest of the story never builds.
When separate journeys need the same costly chain, build it once in a `OnceLock` and give each test a private copy, or a fresh mempool on a query it does not modify.
The fixture lives until the test binary exits. Deleting it while other tests run races the scheduler. Do not share a mutable hub, clock, or mempool across tests.

### Units

There are two kinds of unit:

- **Consensus boundary arithmetic.** The exact edges of a rule that a journey already hits once. Examples are the subsidy table, and timestamps at exactly two hours and at two hours plus one second.
- **On-disk format and crash cases.** The exact bytes of a format, a torn write, or a crash between two syncs, when no journey can produce that state. If reopening a node can show the result, it belongs in a journey.

Put neighboring cases in one table-driven test. If its name does not show which kind it is, say so next to the test.

Older units of any other kind stay until someone next touches them. That change moves the outcome into a journey and deletes the unit. Do not add cases to them.
Do not open a pull request only to convert them.

### Waits

A test waits on a signal the production path already publishes: the tip, the template generation, the stop bit, `active_commands`, a peer row, or a semaphore the server acquires.
`store_budget_waiters`, `template_prev_waiters`, and `tentative_waiters` are that signal when the call is blocked where no other surface shows it.

Those calls are: the disk budget is full; `template_prev` is waiting on the tip mutex; or a local broadcast is waiting for a package that holds its txid to settle.
All three are `cfg(debug_assertions)` counters, so only debug builds publish them.
The assert is what a session sees after that wake.

Any other counter, park note, or thread-local that exists only so the test can see a thread park is not a signal.

A bare `sleep`, then an assert, is a flake. A poll until a condition the test already names, with a deadline, is a normal async test. Prefer `NodeClock`, `setmocktime`, `set_mock_now`, or a backdated `Instant` when that is the clock the code reads. `tokio::time::pause` plus `advance` is that clock. Do not add a new clock so a test can avoid a poll. The P2P wall table below is a budget. It is not permission to sleep.

The 50 ms session heartbeat, the two-minute RPC long-poll cap, and a process that holds a bound port until the parent kills it are production clocks. They are not the condition the test is waiting for. When the code under test reads one of those clocks, advance the clock. Do not sleep the wall interval.

### Default CI is the pin

Default `cargo test` owns operator- and peer-visible contracts (JSON-RPC, Electrum TCP, Esplora HTTP, BIP324 P2P).

When adding or folding a pin:

| Do | Do not |
|----|--------|
| Extend an existing [catalog](#scenario-catalog) journey (same `/tmp` pad, more asserts) | A new skinny scenario that remine-pads the same chain |
| Fold a twin once the journey asserts the same outcome | Twin unit + scenario for the same outcome |
| Delete a lower test only in a commit where a surface journey already asserts that outcome, so nothing goes untested. When no session result changes, delete the production branch and the test in that same commit | A new test whose only job is a line or a log sentence |
| Live P2P/RPC on `cross_surface` / `integration_multinode` catalog tests | Grow `node_cli_and_surface_smoke` into a second live node |
| New P2P behavior on `p2p_timeout_*` / compact / feeler / inbound-full | Stuff more asserts onto `two_node` |

An untested line is the catalog journey, or a deleted branch. A missing promised
fact is `StoreError::Corrupt("invariant: …")`
([`docs/invariants.md`](docs/invariants.md)).

Witnesses that are not themselves a journey carry one of three labels.
A permutation test covers neighboring cases. It stays when it is a model or
one of the two kinds of [unit](#units). Any other permutation test folds into
a journey when someone next touches it. Duplicate dies when a journey already asserts that
outcome. Dead means no user-visible result: delete the production code
and the test together. Which structure check already runs on
`submitblock` is [`docs/consensus-tests.md`](docs/consensus-tests.md).
Do not copy that matrix here.

| Witness | Label |
|---------|--------|
| Store packed / v17 / fuse / scripthash machines | Permutation. On-disk layout a later open reads |
| Unsorted pack / lag | Permutation. Same |
| IBD wave fence / 8×8000 | Permutation. Cap neighborhood |
| Scripthash write-behind / uring CAS | Permutation. A schedule a journey cannot aim |
| `getaddr_cache_*` | Permutation. Cache key and TTL |
| Rate-limiter | Permutation. Peer disconnect under the cap |
| Netgroup | Permutation. Address grouping |
| Subsidy table | Permutation. Height arithmetic |
| `multi_hop_bad_prev_*` | Permutation. Confirm outcome distinct from `badprev_orphan_does_not_blacklist_then_reorg_reconstructs` |
| Sole-preferred stall | Permutation. The only preferred download peer stays connected. `p2p_timeout_getaddr_and_keepalive_ping` drops a stalling inbound once another preferred outbound exists |
| Handshake format needles | Shrink. The formatters stay; production logs them. The test does not pin the whole sentence |
| `stamp_reject_names_*` | Shrink. `stamp_reject_operator_msg` stays on the confirm path. The test keeps the wipe distinction, not the counter text |
| `decode_rpc_subset` | Permutation. Live decode through the RPC method table |
| Inbound discourage (`misbehavior_disconnect_*`, `overlay_misbehavior_*`, `overlay_refusal_ignores_the_port`, `threshold_exit_*`, `second_rate_limit_disconnect_from_an_address_discourages_it`, `exempt_peer_rate_limit_leaves_no_strike_on_its_address` in `peer/mod.rs`) | Permutation. The default-CI owner of the 24 h reconnect refusal: every default harness peer dials from loopback, which `ip_skips_discourage` exempts, so no default journey can be refused at accept. The misbehavior disconnect itself is pinned by `peer_header_dos_and_self_announce` and the live `filterload` disconnect in `integration_multinode` |

Optional leftovers (more HTTP methods on `cross_surface`, for one)
are not a backlog.

### Parallel cargo test (same binary)

`cargo test` runs **one process per test binary**.
Tests assert shipped behavior via session or table instance stats or on-disk
file state, not thread-local hot-path IO probes. Do not:

- Put HOLD / wait hooks in a shipped function other tests also call (`confirm_scripts_phase`).
- Assert process-global last-writer meters as the contract. Confirm / query / IBD window meters are instance-owned (`Query::confirm_stats`, take-and-reset). Pin two engines, not crate-root atomics. `last_union_miss` is instance-owned too (`Query::confirm_stats().last_union_miss()`). Store head-resolve window meters and the leftover probe diag (`leftover_probe_diag_ready`, `take_leftover_probe_diag`) remain process-global; use pin/layout, error strings, the captured WARN line, or a pure formatter.
- Thread-local `test_take_*` IO probes on store hot paths (example of the rule above; assert session/table instance stats or file state). Class A three-stem append is the bytes on disk after the append, not `test_take_pwrite_waves` or an SQE counter (`tls_take_max_batch_pwrite_n`).
- `std::env::set_var` without the crate lock (or pass the knob as an argument).
- Bind a fixed port (use `:0`) or share a `/tmp` path (use `rbitcoin_store::testutil::TempDir` / `tiny_store`, `rbitcoin_query::testutil::tiny_query`, net `tiny_regtest_hub`, or `rbitcoin_test::TestDatadir`). Bind a Unix socket in `TempDir::for_socket`: macOS `sun_path` is 104 bytes and its default `TMPDIR` takes about half.

Do **not** “fix” flakes with `RUST_TEST_THREADS=1`.

Shared Tiny on-disk fixtures live in `rbitcoin_store::testutil` (`TempDir`, `tiny_store`) and `rbitcoin_query::testutil::tiny_query`.
Those fixtures have a unique path, Tiny heads, and drop-cleans.
Net tests that need a regtest `ChainHub` use `tiny_regtest_hub` / `tiny_regtest_hub_labeled` (Tiny query + shipped `ChainHub::new`).

That includes IBD confirm-reject / path / progress / archive / dial / confirm tests.
Do **not** roll your own `std::env::temp_dir()` + `create_dir_all` for a Tiny store/query.
Node-level scenarios still use `rbitcoin-test` (`TestDatadir`, `mine`, `chain_fixture`).

Class A TxApply fixtures call `rbitcoin_query::testutil::FixtureChain` (`connect_block` / `commit_class_a_only`), which converts once then uses shipped `archive_class_a_from_wire`.
Do not put dummy-Block conversion on production `Query`.

### The fake scruple

Tests run on `ChainParams::fake()`: the chain of a scruple that lives in the test process
(`rbitcoin_consensus::fake_scruple`). Its blocks are easy to mine because they may come every second, a
header's own hash proves its work, and a coinbase may pay 50 coins, or exactly what the test deposits
with `FakeScruple::deposit`. The proofs that peers send along are set with `set_proof`.
A test about difficulty sets `params.block_time = 600`.

What depends on the real rules runs against `rbitcoin_scruple::fake_node::FakeScrupleNode`, which answers
the RPC calls of a scruple node, and mines, deposits, and reorganizes on demand. `sidechain_journey` in
`rbitcoin-test` runs whole nodes next to one. `integration_tests/devnet.py` does it with the real scruple.

### Canonical shared fixtures (check before writing a new `#[test]`)

| Need | Reuse |
|------|-------|
| Regtest genesis, `op_true_script`/`op_true_out`, `tx_v1`/`tx_v2`, `tx_in_rbf`/`tx_in_max`, `tx_out`, `seal_merkle` | `rbitcoin_consensus::testutil` |
| Isolated scratch directory (auto-removed on drop; do not call `remove_dir_all`) | `rbitcoin_store::testutil::TempDir` / `rbitcoin_query::testutil::TempDir` |
| Tiny `Query` + `TempDir`, Class A `TxApply` fixture chains | `rbitcoin_query::testutil::{tiny_query_labeled, FixtureChain}` |
| Tiny regtest `ChainHub` + loopback helpers | `rbitcoin_net::testutil` |
| Mempool test helpers | `rbitcoin_mempool::testutil` |
| Live-node/multi-node journeys, RPC tokens, mature regtest pads | `rbitcoin-test` (`chain_fixture`, `jsonrpc::write_rpc_token`, `listeners`, `mine`) |

### Third-party deps and compile cost (2026-08)

| Change | Why it helps the cycle |
|--------|------------------------|
| **mimalloc** only on product bins (`rbitcoin-node`, `rbitcoin-cli`) | Store **lib** tests no longer compile `libmimalloc-sys`/`cc`. Production still uses mimalloc on node/cli. |
| **rayon removed** from consensus | Parallel scripts use in-crate `script_pool` (`rbtc-scripts` steal). Drops rayon + crossbeam from the consensus graph. |
| **xorf + bincode + serde** removed from store | Sealed fuse8 is in-tree (`binary_fuse8` + hand LE layout **v2**). Drops a serde-heavy path from store rebuilds. |

`cargo check -p rbitcoin-store --tests` (and stacking `--tests` on query /
consensus / net) is a **fat** rustc unit — not the inner loop.

IBD progress/rejects belong in node logs (`ibd: confirm reject`,
`ibd: archive reject`); host A/B is musl + `ibd: perf`.

## Running tests

Install rustc **1.99** and a first build: [`CONTRIBUTING.md`](./CONTRIBUTING.md)
(Getting started).

```bash
cargo test --workspace
```

The tests write a lot of small files and flush them. On Linux the suite is much faster with `TMPDIR` on a
tmpfs such as `/dev/shm`. A test that stretches a file with a sparse `set_len` leaves sparse room past the
bytes it then writes: a grow `fallocate`s from offset 0 and reserves the whole stretched file.

`RBITCOIN_IO=pread` runs the store and query suites without io_uring.

No `libbitcoinconsensus` in the graph: `cargo tree -i bitcoinconsensus` must fail to resolve.

**Skip flushes (opt-in):** every `sync_all` / `sync_data` goes through `rbitcoin_store::durability`.
On macOS a flush is `F_FULLFSYNC`, which waits on the whole drive, so suites that run many stores at once
queue behind each other and miss their wall clocks. `cargo test --workspace --features skip-flushes` turns
flushes off before any test runs in the query, net, rpc, ibd, `rbitcoin-test`, electrum, esplora, and
node suites (`-p <crate> --features skip-flushes` for one).

A suite opts in with `skip-flushes = []` in its `Cargo.toml` and `rbitcoin_store::skip_flushes_before_main!();`
at the top of `tests/suite.rs`. The macro also adds a test that the switch matches the feature. The switch
covers the whole test process, never turns back on, and exists only in debug builds. A test that needs a real
flush belongs in a suite that does not call the macro, such as `rbitcoin-store`'s.

### Suite speed budgets (default tier)

A slower default suite waits out every later change. Keep a new test inside the
budgets below.

**Target:** warm default suite wall **≤3 min** (stretch **&lt;2 min**) on a Linux host comparable to CI / agent VM with a warm `target/`.

**Baseline (agent VM, warm test profile, 2026-08-07):** full `cargo test --workspace` was **~1000 s (~17 min)** before store fan-in scale fixes. After parameterizing fan-in targets and shrinking SH head default benches (`6588b62` era): `rbitcoin-store --lib` serial **~26 s** (was **~498 s**); `sorted_run` module **~1 s** (was **~191 s**).

| Package / binary (warm, order-of-magnitude) | Budget | Notes |
|---------------------------------------------|-------:|-------|
| `rbitcoin-store --test suite` | **&lt;45 s** | Catalog-run fixtures stay tens of tiny files, not thousands. The suite links the normal rlib. |
| `rbitcoin-consensus --test suite` | **&lt;30 s** | Boundary arithmetic: [Units](#units). Mainnet 866342 (~1.6 s) is the historical prevout pin — one zstd decode, overweight on a clone. |
| `rbitcoin-query --test suite` | **&lt;20 s** | |
| `rbitcoin-test --test suite scenarios::` | **&lt;15 s** for the old scenarios module | Prefer `pad_empty_from` / shared mature helpers. Default journeys are one binary (`scenarios::` and the rest). |
| **Full** `cargo test --workspace` | **≤3 min** warm | Stretch **&lt;2 min** |

**New default-suite test rule:** if a new or expanded default test routinely takes **&gt;2 s wall** on a warm tree, the change must **justify** it. Judge a journey by what it covers: a longer one is fine when it is one real sequence. For any other slow test, say what needs that time and why a smaller case cannot show the same thing. Prefer `#[ignore]` + reason string for true microbenches / host-only forensics.

**Do not pin production-scale constants in default unit fixtures** when a smaller N still exercises the code path:

| Anti-pattern | Prefer |
|--------------|--------|
| Thousands of SH catalog run files | Unsorted collect writes 64 prefix files; tests use tiny Class A |
| Multi‑GiB / mainnet head scale under `cargo test` | `testutil::tiny_store` / `tiny_query` / `tiny_regtest_hub` / `StoreLayout::tiny`; Mainnet only as a slot/shard/bit pin that does not create those files |
| Remining 100-block maturity pads with `confirm_wire_run` | `pad_empty_from` / `build_mature_regtest_with_spend` **once per binary journey** (not once per skinny test) |
| Wall-time multi-round microbenches in default suite | Deterministic structure / chunk-load asserts; demote wall arms to `#[ignore]` |

**P2P walls:** `two_node_header_and_block_sync`, `three_node_relay_path`, `ibd_two_peers`, `tip_follow_after_ibd`, `tip_follow_getheaders_catches_missed_blocks`, and `node_run_p2p_short` have a 60s wall.
`outbound_full_relay_refills_to_max_outbound` has a 180s wall.
`trust_peer_applies_waivable_faults_from_its_session_only` has a 90s wall, with each tip wait 30s.

`serve_after_restart_via_reconstruct` and `end_of_ibd_follow` have a 90s wall.
`end_of_ibd_sh_interrupt` has a 120s wall.
`end_of_ibd_work_fork` has a 30s wall.

`end_of_ibd_invalid_heavier_fork` has a 60s wall, with each sync 20s.
A warm run is about 5s once an unknown-block getdata is answered `notfound`.
The old 150s cap hid two 30s stall waits.

The peer stays connected and is not asked for that hash again for 30 seconds or until it announces that hash.
`p2p_compact_hb_getblocktxn_and_orphan` has a 30s wall.
`p2p_timeout_getaddr_and_keepalive_ping` has a 20s wall.

`p2p_feeler_completes_and_closes` and `p2p_inbound_full_rejects_extra` have a 20s wall.
Live `P2PNode` tests in one process may overlap.
Each script stage registers its thread; hub-only reorgs do not run a `P2PNode`.

**Speed / reliability (default suite):** prefer `pad_empty_from` / `build_mature_regtest_with_spend` **once per journey** (tx_relay live hub, Electrum protocol, core_analogs assumevalid+mempool) over remine pads.
`pin_compose_multi_pack_timed` keeps functional + layout/covered short-circuit gates (multi-ms floor).
Sticky vs cold assemble is log-only (not a hard timing assert).

Wire rebuild must stamp create identity from `txid.body`.
Zero batch identity is treated as missing (regression covered by the spend reconstruct in `consensus_mature_chain_spend_reconstruct_and_scripthash` + multi-vout confirm scenarios).
Coverage vs speed: prefer **one** scenario at the real entry over N micro-opens that only paint lines.

When adding coverage for reduce/materialize, use a **tiny** target, not production stream depth.

### Opt-in IBD frontier replays

The default header-timeout cases backdate the header lane; assignment coverage
offers tiny queued bodies on both sides of the racing threshold. The real
BIP324 replays with repeated five-second header deadlines and delayed supplier
availability are opt-in, including the 1,100-block full-confirmation case:

```bash
cargo test -p rbitcoin-ibd --test suite frontier_replay -- --ignored --test-threads=1
cargo test -p rbitcoin-ibd --test suite frontier_competing -- --ignored --test-threads=1
```

The default six-block P2P cases still cover out-of-order body delivery and
frontier reassignment after EOF without waiting for header timeout intervals.

### Mature-chain fixtures

Electrum hub tests and `MempoolHub` accept harnesses use
`rbitcoin_consensus::pad_empty_from` for coinbase-maturity pads (not a local
`1..=103` POW remine loop).

Do **not** re-mine a 100-block maturity pad with per-height `confirm_wire_run`. Use:

```rust
use rbitcoin_test::{build_mature_regtest_with_spend, pad_empty_from};
// Full mature chain + one spend (accept path):
let chain = build_mature_regtest_with_spend(&query, &params);
// Or pad heights from_h..=last with accept_and_connect only:
let (tip, tip_time) = pad_empty_from(&query, &params, tip, tip_time, 2, maturity);
```

## Scenario catalog

Prefer **one high-level scenario** per behavior cluster. Delete lower-level tests when a newer scenario covers the same production paths.

A cell that names a crate-local test describes the witness that exists today.
It is not an instruction to keep that witness.
On the next change to that behavior, move a unique outcome the journey does not already pin onto the surface journey.

Delete the lower test in the same change.
Leave it when it is one of the two kinds of [unit](#units).

If no peer, client, or operator can cause those lines, delete the production branch and the test in that change.

| ID | Layer | Description |
|----|-------|-------------|
| `overlay_config` | Node CLI + net | In-process onion / I2P / cjdns matrix: `onlynet`, proxy, SAM, reachable, accept-incoming, one parse or learn check per network, `--only-net` dial candidates, no cjdns dial until reachable, and one `peers` file round trip for all three. |
| `node_cli_and_surface_smoke` | Lifecycle/CLI | `node_cli_and_surface_smoke`. Details follow. |
| `three_stage_confirm_and_parent_pin_surface` | Consensus+query | Split load→scripts→write of pad+spend from genesis (header-plan BIP68 MTP); parent pin; load ready timeout/cancel; instance-owned `take_window` meters (a second engine's window stays empty); txstat fee / size / weight from the load assemble, restamp and its refuses; same-run create then spend; 546-shaped 2-vout merge + same-block chain + cross-batch head resolve; an already-at-height retry finishes a spend annotate |
| `mempool_under_pressure` | Mempool + RPC (crate) | `mempool_under_pressure`. Details follow. |
| `sigop_adjusted_size_budget_and_reopen` | Mempool (crate) | One empty `ActiveMempool`: sigop-adjusted vsize (boundary, min relay, full-pool floor, RBF, package and 1p1c), the raw-weight cluster limit, the shared block sigop budget, and sigop cost plus bytes-per-sigop and reserve overlays across reopen and compact. Each beat restores an empty pool. |
| `mempool_accept_life` | Mempool (crate) | `mempool_accept_life`. Details follow. |
| `rpc_regtest_from_genesis` | RPC (crate) | `rpc_regtest_from_genesis`. Details follow. |
| `rpc_regtest_mature_chain_ops` | RPC (crate) | `rpc_regtest_mature_chain_ops`. Details follow. |
| `block_cache_and_mempool_hub_surface` | Net | BlockCache locator/eviction + MempoolHub accept/remove/reorg on mature chain. Eviction uses body depth 16. |
| `store_error_and_corrupt_paths` | Store | Error/corrupt surfaces |
| `store_table_header_and_idx_corrupt` | Store | Table header/head corrupt open |
| `pruned_seqsigwit_life` | Query + RPC (crate) | One `rbitcoin-query` suite entry for the prune watermark, RAM window, reopen, refuse-disable, reorg-through-pruneheight, and corrupt spill. One `methods` entry for pruned `getblock` and `getblockstats` with and without txstat. |
| `chain_view_pin_asof_reorg` | Query (crate) | One `rbitcoin-query` suite pad: no view on an empty store, tip and buried pins across extension, as-of scripthash and outpoint answers around a spend, a same-height replace killing the tip pin and the join slot, a stale write-behind job not seeding the replaced branch, the pinned-run retry and its moved-view error, and disconnect to empty. Electrum and Esplora as-of are `electrum_and_esplora_asof_hides_later_spend` |
| `resume_most_work_header_path` | Query (crate) | One `rbitcoin-query` suite pad with a confirmed loser tip: a heavier header-only sibling beats the loser's body, `exclude` falls back, the ancestor walk takes the heaviest fork under the grandparent once the nearer sibling is excluded, a 12k-header band ahead of the tip does not overflow the stack, and a `prev_fk` cycle ends |
| `sp_tweaks_confirm_life` | Consensus (crate) | One `silent_payments` chain through the index builder: two P2WPKH→P2TR spends around a fat ineligible spend; the naive walk, the window reader (parent inside or outside), the engine on the rebuilt wire tx, and the served index agree; the thin serve spans the middle txout but not its seqsigwit; two heights sealed in one window; range limits, the hole, singles vs range, and cut-through down to an all-spent tx. BIP352 vectors are the `silent_payments` consensus results |
| `pruned_ibd_seals_tweaks_from_the_wire` | Query | `pruned_ibd_seals_tweaks_from_the_wire`. Details follow. |
| `official_vectors_labeled_receiving` | Electrum (crate) | `official_vectors_labeled_receiving`. Details follow. |
| `sh_history_caps` | Query (crate) | One `rbitcoin-query` suite scripthash with more creates than `--max-sh-creates`: the create count includes the pending write-behind; the full join and chain stats refuse; ascending and cursor pages that close before the cap are still served; a full newest-first page, a deep-cursor page of a script longer than the page limit (both refused from the create count before the list is read), a wide newest-first gap, and a `from_height` window refuse above the cap, while a short newest page and those pages at cap 0 return their rows; a separate unspent script confirms a full page past the cursor stops before loading later creates; the `--max-sh-creates` lift serves the full join only on the thread that holds it; the history walk equals the open history at wave sizes 1, 2, 3 and 4096 while that history refuses at the cap (`history_walk_lists_each_bip30_instance`: a duplicate coinbase is a row at each height, matching `tx_count`) |
| `esplora_write_deadline` | Esplora (crate) | Three server tests: a response write that never progresses is cancelled; a stall followed by a client that reads resets the deadline and finishes the response; and the real unix listener with an unread response larger than its buffers closes the connection at the request timeout, so a client that then drains it gets only part of the body. |
| `chain_connect_reorg_and_growth` | Query | `chain_connect_reorg_and_growth`. Details follow. |
| `consensus_mature_chain_spend_reconstruct_and_scripthash` | Consensus+query | `consensus_mature_chain_spend_reconstruct_and_scripthash`. Details follow. |
| `confirm_load_ahead_of_write_does_not_badprev` | Consensus+query | Pipelined load 11..=20 while 1..=10 is still unwritten; then load 21..=32 after tip-GC (store MTP for confirmed parents) |
| `wire_prep_parent_layout_and_load_ahead` | Consensus+query | One mature pad: load-ahead fill of parent denserels after commit (plan stamps the head parent's fk, spend edges; write notes the spent slot), already-archived plan=None spend annotate, cold Class A denserels for sequential spends of one create |
| `resume_tx_head_resolves_external_prev` | Query+consensus | Reopen `tx.head` create_fk spend: the parent TipOnly-heads through the leftover probe and through two BQ waves (skeleton needs no probe); once archived, lookup stamps plan=None with the block's create pairs and refuses a tampered tx list; leftover TipOnly stamp matches the one connected fk; RAM leftover map clobber stays one slot |
| `buried_rules_and_a_lying_header_path` | Query (crate) | BIP30 overwrite on both networks and the anchored milestone, in `structure_rule_tests`. |
| `consensus_rules` (test binary) | Consensus | `consensus_rules`. Details follow. |
| `core_analogs::analog_milestone_and_mempool_persist` | Consensus | `core_analogs::analog_milestone_and_mempool_persist`. Details follow. |
| `core_analogs::analog_reconstruct_after_lost_head` | Store+query | `core_analogs::analog_reconstruct_after_lost_head`. Details follow. |
| `core_analogs::analog_block_filters_from_class_a` | Store+query | `core_analogs::analog_block_filters_from_class_a`. Details follow. |
| `unified_wire_pipeline_multi_block_to_tip` | Consensus+query | Class A archived ahead of tip (tip stays, a second archive does not re-append, size/weight from txstat with a zero-row rebuild) then `confirm_wire_run` (no re-append + re-entry); empty run, empty or gapped load, and a body-less header all refuse without advancing tip; then heights 2..=4 unified load/scripts/write, and a BQ-queued coinbase-only block through the split stages |
| `direct_indexes_then_sh_bulk_at_tip` | Query | Direct IBD fills `tx.head` and collects no SH (no run worker, no write-behind); SH bulk at tip, idempotent on repeat and on Direct re-entry; Tip mode enqueues write-behind only with shindex on; a tip confirm leaves the SH watermark to the write-behind; `include_hwm` covers the tip without a SEAL file; wipe SH shards, reopen (leftover catch-up artifacts removed), history still works, including after an unsorted pack and a lagging include |
| `electrum_server_version_history_balance` | Electrum | `electrum_server_version_history_balance`. Details follow. |
| `electrum_scripthash_sub_cap_unsubscribe_frees_slot` | Electrum | Per-connection scripthash cap + unsubscribe frees a slot. Outpoint subscriptions use that same numeric cap on their own set (resubscribe does not consume another slot; a third distinct outpoint is `max 2` until unsubscribe). |
| `electrum_leftover_mempool_does_not_double_count` | Electrum | `electrum_leftover_mempool_does_not_double_count`. Details follow. |
| `electrum_testmempoolaccept_rows` | Electrum | TCP `blockchain.transaction.testmempoolaccept` with a hub, for the Electrum row shape: one tx `allowed`; parent and child in one call both `allowed`; missing input is `allowed: false` with `reason: missing-inputs`; a 1 BTC fee is `max-fee-exceeded` at the default `maxfeerate`; two spends of one coin are `conflict-in-package` with no `allowed`; `[]`, bad hex, a bare string, and 26 txs are errors; no call leaves a tx in the pool |
| `electrum_and_esplora_asof_hides_later_spend` | Electrum + Esplora | `electrum_and_esplora_asof_hides_later_spend`. Details follow. |
| `electrum_empty_chain_headers_subscribe_and_empty_scripthash` | Electrum | Empty store: `headers.subscribe` errors; scripthash history/balance/unspent/mempool empty |
| `electrum_tweaks_subscribe_streams_then_done` | Electrum | `electrum_tweaks_subscribe_streams_then_done`. Details follow. |
| `electrum_max_connections_rejects_extra_client` | Electrum | TCP cap drops the extra client |
| `esplora_broadcast_visible_in_rpc_and_electrum` | Node + Electrum + Esplora + RPC | `esplora_broadcast_visible_in_rpc_and_electrum`. Details follow. |
| `listing_diff_finds_each_removal_reason_on_esplora` | Node + Esplora + RPC | `listing_diff_finds_each_removal_reason_on_esplora`. Details follow. |
| `fee_history_backfills_from_the_chain_when_relay_starts` | Node + RPC | `run_p2p` on a mature regtest datadir, started twice; `generate` leaves IBD and turns relay on; the preload writes the fee history file and the restart extends it; with flow cold and too little history, `estimatesmartfee` answers Core's insufficient-data shape. Rates from a ready history are the hub's `far_horizon_follows_block_history_not_pool_tail`; the success object is `smart_fee_json` |
| `asmap_loopback_peers_report_their_asn` | Node + RPC | `asmap_loopback_peers_report_their_asn`. Details follow. |
| `asmap_refused_file_uses_prefix_netgroups` | Node | `asmap_refused_file_uses_prefix_netgroups`. Details follow. |
| `node_listen_and_exit` | Node + Electrum + Esplora + RPC | `node_listen_and_exit`. Details follow. |
| `tor_control_onion_lifecycle` | Node + RPC | `tor_control_onion_lifecycle`. Details follow. |
| `enter_tip_mode_indexes` | Node + Electrum + RPC | `enter_tip_mode_indexes`. Details follow. |
| `two_node_header_and_block_sync` | P2P (**default**) | `two_node_header_and_block_sync`. Details follow. |
| `p2p_timeout_getaddr_and_keepalive_ping` | P2P (**default**) | One pad: v1-magic inbound drops at `peertimeout=1`, obsolete VERSION and pre-verack ping close the peer, full-relay GetAddr cache 1000, headers-sync stall replace, self-connect refuses, a completed handshake outlives `peertimeout=1`, AddrFetch `getaddr`/`addrv2` (no `getheaders`) stays for one addr, times out at 300s, and completes on a longer list, one keepalive ping/pong. A sole preferred peer that stalls headers is kept, and a new `getheaders` can send (`noban@127.0.0.1`, hub `--trusted`). |
| `store_fault_on_block_releases_the_body_ask` | P2P (crate) | Truncated `txout.body`: `on_block` and `drain_pending_once` keep the session, leave the block uncached as invalid, and release the body ask so it can be claimed again. `store_fault_on_cmpct_releases_the_body_ask` is the same fault after a reconstructed compact block |
| `hostile_peer_session` | P2P (**default**, crate) | `hostile_peer_session`. Details follow. |
| `peer_blocksonly_and_orphan_tx` | P2P (**default**, crate) | `peer_blocksonly_and_orphan_tx`. Details follow. |
| `stored_header_resends_walk_once` | IBD (crate) | One 240-header genesis chain. A re-sent stored run walks no ancestors, an unmapped stored run walks once, an unknown parent is not stored, a rejected tail keeps the stored prefix under a lowered walk cap, and a run past that cap walks once and is still accepted. |
| `two_peers_reserve_the_header_walk` | IBD (crate) | `two_peers_reserve_the_header_walk`. Details follow. |
| `a_seeded_header_walk_stores_drains_and_refills` | IBD (crate) | `a_seeded_header_walk_stores_drains_and_refills`. Details follow. |
| `a_heavier_header_chain_keeps_its_context` | IBD (crate) | `a_heavier_header_chain_keeps_its_context`. Details follow. |
| `analog_selector_keeps_each_boundary_rate` | Mempool (crate) | One selector table: the exact band edge, absolute log distance, the requested quantile, and the two-hundredth nearest window each keep their own rate. |
| `fee_history_gaps_cache_and_reorg_share_one_history` | IBD (crate) | One history: heights without a hurdle are not observations, rates stay cached until a new height, only the newest hashes are kept, and a reorg drops those above. The RPC backfill stays `fee_history_backfills_from_the_chain_when_relay_starts`. |
| `peer_header_dos_and_self_announce` | P2P (**default**, crate) | `peer_header_dos_and_self_announce`. Details follow. |
| `self_announce_clearnet_then_overlay` | P2P (**default**, crate) | One address book, no chain: externalip is daily, loopback and `--no-discover` suppress it, then onion and i2p replace that clearnet address on the same book. |
| `p2p_compact_hb_getblocktxn_and_orphan` | P2P (**default**) | `p2p_compact_hb_getblocktxn_and_orphan`. Details follow. |
| `p2p_feeler_completes_and_closes` | P2P (**default**) | `p2p_feeler_completes_and_closes`. Details follow. |
| `p2p_inbound_full_rejects_extra` | P2P (**default**) | `p2p_inbound_full_rejects_extra`. Details follow. |
| `p2p_v1_wallet_sync_listener` | P2P (**default**, crate) | `p2p_v1_wallet_sync_listener`. Details follow. |
| `p2p_tx_relay_inbound_past_half_evicts_a_tx_peer` | P2P (**default**) | `max_inbound=52`: with 26 tx-relaying inbounds and one block-relay-only inbound, a new tx-relaying inbound evicts the newest older tx-relaying peer. The block-relay-only peer and the newcomer stay |
| `concurrent_tx_relay_newcomers_keep_the_inbound_share` | P2P (**default**, crate) | Eight tx-relaying newcomers run the share check at once against one hub: each evicts its own resident, none is closed while one is evictable, and the share holds. TCP handshakes cannot line up this closely |
| `badprev_orphan_does_not_blacklist_then_reorg_reconstructs` | P2P/chain (default) | Orphan whose prev is not on the tip is held (not `BLOCK_FAILED`); winner branch reconstructs. A mutated child of a held sibling is not `BLOCK_FAILED`, forgets the ask, and the honest body reorgs onto it |
| `serve_after_restart_via_reconstruct` | P2P (**default**) | `serve_after_restart_via_reconstruct`. Details follow. |
| `ibd_skips_dead_peer` | P2P (**default**) | Live seeder + `127.0.0.1:1` |
| `reorg_to_longer_branch` | P2P/chain (default) | `reorg_to_longer_branch`. Details follow. |
| `reorg_same_height_then_multi_block_branch` | P2P/chain (default) | `reorg_same_height_then_multi_block_branch`. Details follow. |
| `three_node_relay_path` | P2P (**default**) | Leaf IBD-syncs from a mid node that already synced (hop serve) |
| `ibd_two_peers` | P2P (**default**) | Dual live seeders, 8-block IBD |
| `tip_follow_after_ibd` | P2P (**default**) | `tip_follow_after_ibd`. Details follow. |
| `tip_follow_getheaders_catches_missed_blocks` | P2P (**default**) | Blocks mined while disconnected fill via post-connect `getheaders` |
| `outbound_full_relay_refills_to_max_outbound` | P2P (**default**) | `outbound_full_relay_refills_to_max_outbound`. Details follow. |
| `trust_peer_applies_waivable_faults_from_its_session_only` | Node CLI + P2P + RPC | `trust_peer_applies_waivable_faults_from_its_session_only`. Details follow. |
| `end_of_ibd_follow` | P2P (**default**) | `end_of_ibd_follow`. Details follow. |
| `end_of_ibd_sh_interrupt` | P2P (**default**) | `end_of_ibd_sh_interrupt`. Details follow. |
| `end_of_ibd_work_fork` | P2P (**default**) | `end_of_ibd_work_fork`. Details follow. |
| `end_of_ibd_invalid_heavier_fork` | P2P (**default**) | `end_of_ibd_invalid_heavier_fork`. Details follow. |
| `node_run_p2p_short` | Node (**default**) | `node_run_p2p_short`. Details follow. |

Removed (covered by the rows above): `confirm_cross_block_prevout_without_tx_head`,
`double_archive_keeps_tx_height_for_coinbase_maturity`, `mega_batch_duplicate_header_is_idempotent`,
`archive_local_prev_fk_and_reconstruct`, `ibd_to_tip_tracking_and_block_relay`,
`multinode_mesh_periodic`, `confirm_structural_rejects_already_spent_prevout`,
`unified_wire_pipeline_rejects_double_spend`, `confirm_run_sequential_and_failed_no_spend_poison`.

### `node_cli_and_surface_smoke`

`run_node`, config errors, CLI flags (incl. `--conf`, `--peer-timeout=0` refuse / `=1` smoke, unknown conf key errors, `min_relay_tx_fee=-1` conf fail, `block_time`), dropped Core `--rpcuser`/`--rpcpassword`/`--rpcport`/`--rpcconnect`/`-rpcport` refuse, help/version (`rbitcoin-cli` help and version do not dial).
Usage errors exit 2 before a datadir is touched: unknown flags, missing or bad values, and every concatenated, one-dash, or Core spelling of a native kebab flag.

A missing conf, a bad line, a bad `log_level`, conf `rpcuser`/`rpcpassword`, and `max_outbound=0` exit 2 and open no store.
Non-hex `--min-chain-work` and `--metrics` without `--health-listen` exit 1.
Fresh `--smoke --sp-tweaks --prune-seqsigwit` exits 0.

A pruned datadir at taproot still starts tweaks while the origin through the dropped range is sealed or still in the last 288 blocks, and refuses when the tweak index does not cover the prune height.
One smoke takes the native flag set together.
CLI `--datadir` wins over conf `datadir`.

`--datadir-cold` puts seqsigwit, txstat, and input on the cold store.

The assembled `NodeConfig` values and help text no surface reports are the node-crate `operator_conf_and_argv` (`--bytes-per-sigop`, `--block-reserved-sigops`, conf `sp_tweaks` together with `prune_seqsigwit`, conf `sp_tweaks=1` at the default dust and `sp_tweaks_dust` of 546, 0, or a non-numeric value, and Electrum or Esplora with and without `--sh-index` plus `--sh-index` alone).

### `mempool_under_pressure`

One entry in `orphanage`, `accept`, `tx_relay`, and `methods`: orphan reserve and expiry, sigops before script, rolling fee floor, cluster cap, parked min-relay orphan, and the package RPC rejects (unsorted, missing inputs, conflict, min-relay parent with maxfeerate child).
A three-tx ancestor package whose grandparent and mid are under the relay floor admits when the grandchild pays.
Fee 501 at vsize 5000 and 5001 floors to the same sat/kvB.

A tight weight cap evicts the lighter txid.

### `mempool_accept_life`

One `ActiveMempool` against one chain view that blocks move.
Orphan parks and re-announce, dry run not parked, parent promotes the child.
Missing vout, invalid parent, and block-spent coin reject without parking.

Full RBF and no return, the staged commit failing closed on a conflict that landed after prepare, pure RBFR unpinning a child, replaced txs out of the cluster count.
A ~30 kvB single tx under the vsize cap and the ten-way merge over it.
Package order, CPFP, child fail restoring the RBF victim.

A block evicts double-spent txs with descendants.
Raised `-minrelaytxfee`: 1p1c needs a paying child, an unrelated tx does not ride the waiver, child fail takes a promoted spender down.
Full pool: a protected lone worst chunk evicts nothing and leaves the floor, the next arrival evicts the CPFP pair together.

### `rpc_regtest_from_genesis`

One regtest hub from genesis through the first submits.
At genesis: `size_on_disk` is the store walk, IBD comes from the hub and not the stale atomic, buried deployments, `generateblock submit=false` connects nothing, and the priority, mocktime, mockscheduler, submitheader decode, and not-found refuses.
The first block pays a p2wpkh address: display-order hashes and txids, raw `getblock` and header, a headers-only child at progress 0.5.

Mocktime stamps `generate` and makes a far block `time-too-new`.
Coinbase-only blocks: verbosity 1 without a seqsigwit zip, `getnetworkhashps` over chainwork, the empty template and proposal needles, a `time-too-old` header, an invalid parent body that marks its branch, and the structure rejects named on this hub in [`docs/consensus-tests.md`](docs/consensus-tests.md) (S1–S3, S6's RPC `bad-txnmrklroot`, S8's missing and mismatched witness commitment, S9–S11, S13, S17, S18), including S1–S3 on an equal-work sibling.

A resubmit of a rejected sibling is `duplicate-invalid`.
A valid sibling stays `inconclusive`.
Invalidating that valid sibling and reconsidering it clears the mark.

The resubmit is `duplicate`, and its heavier child becomes the tip.

### `rpc_regtest_mature_chain_ops`

One regtest hub mined to height 130.

The `nblocks=-1` window is covered.
The journey also covers:
- GBT fee and sigops (bare, P2SH, P2WSH).
- sigop-adjusted mempool vsize (`getmempoolentry`, package retry, `blockmintxfee`; weight and the Esplora/Electrum histogram stay raw).
- a big-sigops cluster under the block budget.
- a non-DER spend with Core `reject-details`.
- deprioritise.
- `getblocktemplate` order (higher rate, then higher fee, then the lesser txid, a negative fee delta omitted, and a deprioritised child leaves its paying parent in the template with that parent's own `fees.chunk`).
- `generateblock` reject shapes then parent-first mining (the child's mempool spend hides the parent output from `gettxout`).
- a premature coinbase.
- proposal spend/value/final needles against the chain.
- a repeated txid and a second coinbase.
- default and explicit `maxfeerate`.
- `testmempoolaccept` known vs mempool vs archived.
- invalidate and reconsider.
- a parked sibling (held `getblock`, `preciousblock`).

Then ephemeral dust: a 0-fee version-3 parent with a 0-value anchor is `min relay fee not met` alone, fails `submitpackage` beside a child that leaves the anchor, enters with a child that spends it, and a replacement child that skips the anchor gets `missing-ephemeral-spends`.
The legacy sighash budget to the byte: 500 distinct hashes charging exactly 32,000,000 bytes pass `testmempoolaccept`, and one more body byte is `legacy sighash work`.


### `pruned_ibd_seals_tweaks_from_the_wire`

Prune is on before the tweak origin.
One P2WPKH→P2TR spend seals the same `A_tweak` as `tweak_from_tx` while the filter watermark stays behind, the row still serves after the keep window slides past it, and `seqsigwit.body` stays a header.
`pruned_tweak_repair_uses_the_keep_window` reseals that height from the spill after the RAM cache is cleared, then refuses with the taproot layout error once the prune height covers it.

### `official_vectors_labeled_receiving`

Official BIP352 labeled receiving outputs through the subscription scanner: even/odd parity, large labels, mixed and multiple outputs, and implicit change label 0.
Checks each output separately and rejects unrequested labels and another recipient's output.
Also scans with ten labels and whole transaction output lists in both orders.

### `chain_connect_reorg_and_growth`

Synthetic growth.
Height index full rebuild.
Disconnect logs one `DisconnectTip` at warn and rewinds IBD marks and write locs.

Disconnect to empty (then refuses).
Same-height replace.
Reconnect and idempotent tip re-confirm.

Corrupt merkle in the last 6 confirmed heights: `Query::open` shrinks (`VERIFY_TIP_BLOCKS=6`).
A 257-create megakey block unlinks from SH and truncates tweaks on disconnect.

### `consensus_mature_chain_spend_reconstruct_and_scripthash`

**One** mature mine: spend, local prev_fk, double-spend (accept, Class A then accept, and `confirm_wire_run`), reopen reconstruct (`witness_block_bytes` == serialize), SH history windows, newest-first page, net-value summary, chain stats, join slot (dropped on tip change), listunspent without spent-create identity, spend-index-off fallback, touched-at-height.
Merkle proof, archived span reconstruct (P2TR / P2A sibling), confirm-run refuses, clear archived body.

After disconnect, a queued child of the abandoned spend is neither a TipOnly hit nor a leftover fill, `resume_work_path_after_tip` still sees Class A bodies, and reconnecting them extends the height index.
Packed create_fk layout stays `input_encode_create_fk_not_prev_txid`.

### `consensus_rules`

Focused reject paths for structure/header/connect rules we own — see [`docs/consensus-tests.md`](./docs/consensus-tests.md).
Combined `header_and_spending_boundaries` includes H1/H2/H4/H5/H6, BIP68 height + time, and subsidy interval=2 overlay (50 BTC at interval−1, 25 BTC at interval, `subsidy+1` rejects).
Same-block double spend, same-block coinbase spend, child-before-parent, `in < out`, immature coinbase, and 4-deep immature are beats on `header_and_spending_boundaries`.

Coinbase excess is the store-less subsidy-table result.
H8 at exact +2h accepts, and one second later rejects.

### `core_analogs::analog_milestone_and_mempool_persist`

Milestone skip-below/check-above, missing prevout under high milestone, mempool persist (one pad).
Restart leftover pool through catch-up then tip-mode relay-on: same-txid confirmed and input-conflict gone, child of a now-confirmed parent kept, DEAD marks durable without `flush`.
Leftover `slots.tmp` after mid-compact: `MempoolHub` open finishes the rename and live count matches.

A body truncated back to the previous prefix under later slots keeps the in-range tx and drops the tail (`fee_history` stays in `mempool/`).
New body with the previous slots reopens the previous live set.
An in-range payload whose txid does not match the slot is moved under `mempool/torn-<unix>/` with `slots.tmp` and `tx.body.tmp`, and that open accepts a new tx.

A file path instead of the mempool directory still fails the open.
Fee survives flush and reopen.

### `core_analogs::analog_reconstruct_after_lost_head`

Wipe `tx.head/`, reopen, reconstruct height 1 and txid probe.
Crash-open clamps unsealed `confirmed[]` (Electrum/RPC `chain_tip`).

Truncated MPHF and empty `tx.head/meta` rebuild from Class A.

### `core_analogs::analog_block_filters_from_class_a`

Coinbase-only, a spend, and a block with duplicate scripts, OP_RETURN, and a segwit output.
`--prune-seqsigwit` passes them (reconstruct refuses).
`rbtc-idx-wb` then materializes every height from Class A through `read_index_window`, stopped after its first commit and restarted: each mined block's stored filter equals rust-bitcoin `new_script_filter` and the header chain is unbroken.

The completion-session window reader (`read_index_window`, windows of 37 heights across the prune line) builds the same filter at every height.
A tip reorg while the index is off: reopening with it on drops the stale-branch slot (`header_fk` ≠ `confirmed[h]`) and the rebuilt filter matches the new block (`rpc_getblockfilter.py`, `feature_blockfilterindex_prune.py`).

### `electrum_server_version_history_balance`

One mature pad: version (`CARGO_PKG_VERSION`)/history/balance/headers, ping/features (`protocol_min` / `asof_protocol` / `server_version`)/tx/errors, confirmed history omits `fee`, scripthash subscribe notify, skip restatus when a new block misses the SH.
TCP `get_history` `from_height` at create / exclusive `to_height` hides spend / `to_height=-1` open.
Subscribe after the windows answers a status (full-history equality: `asof_get_merkle_serves_heights_through_the_pin`).

Invalid `from_height` type.
`get_merkle` wrong height for a known txid.
Verbose `transaction.get` stamps `time`/`blocktime`/`confirmations`/`blockhash` and coinbase `vin`/`vout`.

`id_from_pos` string vs `merkle=true` `{tx_hash, merkle}`.
Pos OOB errors.
Line at `max_request_bytes` ignored.

One past is JSON-RPC `-32600` `request line too long`.
Electrum **1.6**: `mempool.get_info`, `blockchain.outpoint.*` (unsubscribe miss is `false`; tip notify while subscribed; missing vout errors), Frigate `silentpayments.subscribe` / unsubscribe / second unsubscribe / start past tip clamps / bad-params error, `block.headers` as a list, `broadcast_package` without a hub errors.
With no hub, `estimatefee` is `-1.0`, the histogram is empty, and Cake `tweaks.subscribe [0,1,false]` answers.

### `electrum_leftover_mempool_does_not_double_count`

Relay-off leftover is confirmed, not a second mempool UTXO.
With hub attached, `transaction.broadcast` of non-hex and consensus-invalid rejects (not hang / not admit).
Same pad: confirmed `outpoint.get_status` (`funder_height`, `spender_txhash`, and the spending block as `spender_height`); a vout past the outputs is `{}`.

`broadcast_package` invalid hex / verbose reject / verbose success / non-verbose `{"success": true}`.
A non-verbose refusal is `{"success": false, "errors": [...]}` naming the member that failed, and a refused package leaves no member in the pool.
Mempool-spent outpoint is `spender_height` 0 with `spender_txhash`.
Mempool verbose `transaction.get` is `confirmations=0` with no `time`/`blocktime`/`blockhash`.

### `electrum_and_esplora_asof_hides_later_spend`

One pad: TCP `asof:` on a 1.6 connection (1.6 `headers` kept) and on `1.4.2-asof`, plus HTTP `?asof=`, hide a later spend.
Unknown asof errors.
`GET /tx` `v0_p2wpkh` vout.

SH-off tip+1: asof at visible SH watermark accepts, asof of the confirmed hash ahead of SH is `asof not on chain` / HTTP 404.
Same-height A-B-A keeps the protocol status (no push; `chain_tip` restamps).
`asof:` of the loser hash does not retry onto the sibling.

Disconnect spend: history/utxo show the create again.
Live Esplora `/utxo` stamps the create hash (not the fork).
Loser `?asof=` 404 with no tip header.

HTTP `503` `chain view moved` (no tip header) is `http_503_chain_view_moved_omits_tip_header`.

### `electrum_tweaks_subscribe_streams_then_done`

Cake `tweaks.subscribe`: one-height result, per-height notifies, `done`, and BIP352 hash-bind on a P2WPKH→P2TR spend.
A zero-chunk subscribe returns wave 0 and then `done` while heights remain, and a resubscribe continues.
Pre-taproot empty heights collapse into one notify.

### `esplora_broadcast_visible_in_rpc_and_electrum`

One `run_p2p` datadir: HTTP `sendrawtransaction` / `testmempoolaccept` (allowed, missing-or-spent, exact 100 sat/kvB min-relay accept + one-sat-under reject, RBF one-sat-short incremental reject + exact incremental accept).
Esplora `POST /tx` parent and mempool child appear in `getrawmempool` and Electrum mempool/history (`fee` on unconfirmed, including child `height = -1`).
Electrum `listunspent` of that child is `height=-1` and the parent UTXO drops.

Process `gettxout` / `getchaintips`.
Esplora `POST /txs/package` 1p1c (including parent-alone below min-relay + paying child), 25-tx accept, 26-tx and over-weight `package too large`.
Serving-only `submitpackage` refuses (relay off).

Live `GET /mempool` / `/mempool/txids` / `/mempool/recent`.
`/fee-estimates` is 200 `{}` while flow is cold and the chain holds too little fee history (a thin live pool alone sets no rate).
On that cold pool Electrum `blockchain.estimatefee` is `-1` and `estimatesmartfee` has `errors` and no `feerate`.

Process `getmempoolancestors` / descendants / cluster / `gettxspendingprevout` / feerate diagram / verbose `getrawmempool` on that 1p1c.
`waitforblockheight` timeout=0 while behind returns the live tip.
GBT stale `longpollid` is immediate.

Current id / `waitfornewblock` / `waitforblockheight` wake on the pad `generate`.
`getblockhash` tip ok / tip+1 `-8`.
Unknown `getblock` `-5`.

Verbosity 0 hex and 2 vin/vout.
`GET /blocks` 10 newest, `/blocks/0` and `/blocks/:tip` (start past tip clamps).
`/block/:hash/txs/:start` last page shorter than 25, one-past last page 404, unknown hash 404.

`/block/:hash/txids` + coinbase merkle-proof + unspent `outspend/0`.
`/tx/:id/outspends`.
`/block` JSON/raw/status/`txid/0` (OOB 404).

`/tx/:id/raw` vs hex.
Merkleblock-proof.
`/block-height` (missing 404).

`/block/:hash/header` 160 hex.
`/tx/:id/status` + full JSON (`unknown` OP_TRUE type, coinbase vin) and missing-tx 404s.
OP_TRUE scripthash info/summary/utxo/`txs/chain` cursor and combined `/txs`.

No-hub `/fee-estimates` is 503 without `Cache-Control`, and `POST /tx` without a hub is 503.
`fee_estimates_cache_control_follows_electrs` pins that header: on each 200, never on the 503.
Header bytes match the wire header.

`tx_status_json` matches the status route.
Esplora `/tx/:id/status` confirms the package parent on generate.
`generate` includes those txs (parent before child) then leaves IBD (relay on).

`submitpackage` maxfeerate reject, 1p1c success, already-in-mempool continue, below-min-relay parent + paying child success, 26-tx / over-weight `package too large`.
Immature coinbase sendraw rejects.
After relay is on, four separate max-weight `POST /tx` spends of confirmed outputs at 1,000 sat/kvB make Electrum `estimatefee`, Esplora `/fee-estimates`, `estimatesmartfee`, and `estimaterawfee` agree.

Target 1 is at least that rate, because confirm-memory from the same journey can only raise the 1-block quote.
Targets 2, 6, and 144 (plus Esplora 504 and 1008) are min-relay.
Package JSON errors.

`testmempoolaccept` dry-run reports the orphan count.
`gettxout` with `include_mempool`, on a disconnected tip, and on a leftover.
`generate` selects the chained mempool parent first.

A `submitpackage` child failure keeps the parent.
Maxburn `submitpackage` rejects.
Waiters return when the node stops.

Unix `--rpc-socket` (mode 0660, no datadir `rpc.sock`) `getblockcount` without Authorization.
TCP `GET`/`POST /internal/mempool/txs`.
`GET /internal/block/:hash/txs` full list vs public 25/page.

`POST /internal/txs/outspends/by-txid` same-length unknown `[]` slot.
`GET /address-prefix/bc1` **404**.
Unauthenticated Core REST on the RPC listener (`chaininfo`, block hash/headers/block/tx, mempool info/contents, `getutxos`, `deploymentinfo`, basic `blockfilter` bin/hex/json) and `getblockfilter` with `--block-filter-index`.

### `listing_diff_finds_each_removal_reason_on_esplora`

One `run_p2p` regtest datadir with `mempool_expiry=1` and `mempool_size_mb=1`.

A client takes `getrawmempool false true` after each step.
Each txid that left between two listings has exactly one `GET /mempool/removed` row numbered in `[S1, S2)` with its reason:
- `replaced` (with `by`) by a `sendrawtransaction` RBF.
- `block` for mined txs.
- `conflict` for a pool tx and its child when `generateblock` confirms a double-spend that was never in the pool.
- `reorg` for a coinbase spend and its child when `invalidateblock` of an empty tip makes the coinbase immature.
- `expiry` for a tx and its child on the next admit after `setmocktime` an hour past their `getmempoolentry.time`.
- `sizelimit` for the 1 sat/vB max-weight spend when two better-paying ones overfill the pool.

Rollbacks writing no row and concurrent listings are `rbitcoin-net` `mempool_removed`.

### `asmap_loopback_peers_report_their_asn`

One `run_p2p` without an outbound peer.
`{datadir}/ip_asn.dat` is the loopback map: three BIP324 inbounds bound to `127.0.0.1`, `.2`, and `.3` show `getpeerinfo.mapped_as` 1, 2, and 9, and the startup line names that file's length and digest.
A second start with relative `--asmap` of a lone return maps `127.0.0.1` to ASN 1 (length 3, digest `709e80c8`).

### `asmap_refused_file_uses_prefix_netgroups`

Two exits (`--max-run-secs 0`, no peer).
A second-default bytecode logs `Sanity check of asmap file` and does not log `Opened asmap file`.
A missing `--asmap` path logs `Failed to open asmap file`.

The other rejected bytecodes are `asmap_rejected_bytecodes_fail_sanity`.

### `node_listen_and_exit`

One `run_p2p` datadir, restarted with its one `--connect` refusing (a pinned connect at genesis still enters tip mode): a taken `--health-listen` port stops the start before the store opens.
A junk `peers` file and a missing `--asmap` start an empty book and exit, and the saved book records the refused connect.

The next start loads that book and a valid `ip_asn.dat`, and Esplora, Electrum, and RPC answer at genesis until `stop`.
On that start `/healthz` is 200 and `/progress` is 200 JSON while genesis `/readyz` is initial block download and `/metrics` reports the same.
`generate` makes `/readyz` 200 and the scrape ready at height 1.

An Electrum, Esplora, or RPC port another process holds stops the start.
A held RPC port fails before Electrum is published, leaves its port closed, and prevents `--startup-notify`.
An `--rpc-socket` under a regular file stops the start and releases RPC TCP.

`--prune-seqsigwit --sp-tweaks` starts on that short unpruned chain, and after it an unpruned start refuses.
Live peers are `node_run_p2p_short`.

The `/readyz` phase, lag, and tip-age table stays `readiness_reports_the_first_failing_gate`.
`/metrics` absent without `--metrics` is `metrics_route_needs_the_flag`.
A timed-out probe keeping its permit, the full-gate 503, and the routes answering again are `health_gate_caps`.

### `tor_control_onion_lifecycle`

One `run_p2p` datadir against a fake Tor control port and SAM bridge.
A control port that never answers, a reply line without end, and `250-` lines without end each stop the start with an error naming `--tor-control`.

A cookie from another Tor (SAFECOOKIE server hash mismatch), a 2-byte cookie, and a Tor that offers only plain COOKIE each refuse the start, and none sends `AUTHENTICATE`.

Password auth with `--listen-onion`, `--i2p-accept-incoming`, and Electrum and Esplora with all four onion and I2P switches: `ADD_ONION NEW` per service with the P2P virtual port on the loopback bind, each key saved `0600` under `onion/`, each SAM destination under `i2p/`, one native P2P `STREAM ACCEPT` and two wallet `STREAM FORWARD` commands, and `getnetworkinfo.localaddresses` lists the three onions and the I2P address.
A SAFECOOKIE restart reuses every saved key and destination.

With `--electrum-onion`, `--esplora-onion`, `--electrum-i2p`, and `--esplora-i2p` set in different combinations, and all off, each service is published only where its switch is on.
P2P always is.
A saved Electrum onion key Tor refuses, then an unreadable Electrum I2P destination, each stop the start with the Electrum port closed.

### `enter_tip_mode_indexes`

One `run_p2p` datadir restarted with `--sh-index` off, on, off, on.
Off with no index yet: RPC, tip follow, and Electrum listen, `blockchain.scripthash.get_history` fails closed, and `generateblock` mines three OP_TRUE coinbases.
First start on: the index is collected from Class A before history answers, and the OP_TRUE history has three rows.

Off again: Electrum still listens and the leftover watermark keeps those three history rows.
On after a crash that left a collect run and a lagging include high-water mark: the durable index resumes under write-behind, so the run is discarded (not merged) and history answers, and the next block lands in history.
Then `--sp-tweaks` restarts on that datadir: alone, `blockchain.tweaks.subscribe` streams every height through the tip.

A damaged `sp_tweaks.idx/meta` logs `enable failed` and the node still serves.
Adding `--prune-seqsigwit`, and restarting with both, keeps the index on: each start mines a block and Electrum streams through that new tip (an index left off under prune ends the stream short of it).
Prune without `--sp-tweaks` warns that 288 more blocks may confirm.

After 289 blocks connected offline in one `confirm_wire_run` the prune start says the index cannot come back, `--sp-tweaks --prune-seqsigwit` is refused with `does not cover` naming `sp_tweaks.idx`, and after deleting those files it is refused with `before taproot` while prune alone starts.
Startup sealing a tweak gap before the prune height advances stays the unit `restart_seals_a_pruned_tweak_gap_before_the_prune_height_advances` (no journey holds the tip flush ahead of the tweak rows).

### `two_node_header_and_block_sync`

Seeder → peer genesis+1 IBD.
Peer tip height and hash match the seeder.
Empty `headers` lag keep-sync is `apply_peer_event_body_and_control_surface`.

Drained-path EOF `headers_done` is `apply_peer_event_block_framed_bq_horizon_and_headers_done`.
8-block dual-seeder stays `ibd_two_peers`.

### `hostile_peer_session`

One entry each in the `rbitcoin-net` `chain` and `peer_hostile_journey` tests and the `rbitcoin-ibd` `ibd::assign` tests.
Header cap, send budget, one-shot `getaddr`, addr relay to one or two peers, zero-prev not held, witness padding and time-too-new not cached invalid.
A getdata past the byte budget pauses and is served once the writer drains (`getdata_over_send_budget_waits_for_writer`).

The `cap_*` tests fill the header cap with non-connecting `headers` pages, or send one fork sibling through `on_headers` and insert the rest with `fill_pending` (about 8000 messages would be too many).
They read the result as a store write, a body `getdata`, or whether a block `inv` draws `getheaders`, and still read which pending header was evicted from the map (`dropped` counts, `heavier_tip`, `loser_hash`).

Over a live session, the tenth script failure a relay peer sends disconnects it, and a policy reject scores nothing (`script_failures_disconnect_a_relay_peer_and_policy_rejects_do_not`). A spend of an unknown witness version is admitted.
`tip_script_pres_skips_only_matching_wtxid` is the mempool-graph result, not this peer session.

A saved pool reopened across rule changes keeps unchecked rows out of templates and block-connect skips until the recheck runs (`recheck_drops_saved_txs_after_rule_changes`): it drops a BIP 54 64-byte transaction, its child, and a mined parent on its own, while a valid spend and the mined parent's child survive. `tx_rules_unconfirmed_covers_block_rules` is the consensus unit.

### `peer_blocksonly_and_orphan_tx`

One hub, relay off and then on.
Blocks-only: a tx or wtx inv from an ordinary peer disconnects, a sendraw INVs once it is unbroadcast (never to block-relay) and serves, a `relay@` whitelisted peer's tx is kept and INV'd to the other inbound, and a type-0 getdata is ignored while the tip block still serves.
A block confirms those txs and relay-on purges them.

Then forced INVs skip block-relay, `relay=false`, seen, feefilter, and isolated local-origin peers.
Inbound waits 30s even for unbroadcast, never gets a tx older than its connection, a `relay=false` inbound gets only the unbroadcast tx and no mempool walk once it is gone, and idle ticks do not clone or rescan.
GetData serves only an announced or reorged-back tx, and a sendraw after a +300s jump neither INVs nor serves.

An orphan parks on a tokio worker without a reject log and asks only the still-missing parent after NONPREF+TXID.
A block-relay-only peer's tx `getdata` gets neither the tx nor `notfound`.

### `two_peers_reserve_the_header_walk`

One hub.
The lowest time-to-first-byte peer takes headers and the other takes blocks.
A block the other peer answered `notfound` goes to the header peer.

A short miss moves the reservation without disconnecting.
A heavier inv takes it and a lighter inv restores it.
Refill under the low-water mark stays on the reserved peer.

A second chapter, because that lighter challenger is retired: a quiet header peer is skipped, asked again, then disconnected.
A third, because that survivor already missed once: the only header peer is disconnected after two misses.
A fourth, because the header peer must hold the path: a block peer that never announced a chain is asked for headers once.

A peer whose reply forks below the path, or whose short reply ends below a block, is not asked for it.
A peer that announced nothing does not keep the header peer from a block it showed.
With no peer that holds a block by what it announced, a peer that did not answer `notfound` still is.

And a batch stored after one of its blocks failed is not planted and does not grow the candidate.

A fifth, on its own hub, because this node takes the forked peer's chain: once the fork height is confirmed and leaves the path, that peer is asked again, a peer that split where this node confirmed another block is not, and with no peer that holds a block by what it announced the header peer is asked too.

A sixth, on its own hub, because a probe must say what a peer has: it asks after the path block below the top alone.
A reply on that block starts with the top and shows the path, also from a peer whose chain ends at the top.
One from genesis that stops at the tip (this node's or Core's form) is asked again from the confirmed tip, where an empty reply is a chain that ends there.
With only the tip's child queued the probe asks from the tip at once.
A peer on a sibling of the top shows the path below it and not the top.
An empty reply, from a peer one block behind the top, is asked again from the confirmed tip.
A peer whose chain ended and that then announces a later path block, or a block this node has not seen, is open to a probe again; a known block off the path does not reopen it.

An announcement that crosses the probe leaves its ask open.
The reply is not a walk answer, and one with a header the walk has not seen gets the walk's own ask.
An empty reply to a walk ask is probed again.

And a peer with a walk ask out, or one expired and not answered, is neither picked nor asked.
An open probe keeps the lane while the walk has nothing to ask and expires.
A seventh, on its own hub, because a rewind replaces the confirmed blocks a peer's record took as its chain: the main-loop rewind walks back from a walk candidate with nothing planted above the tip.

A peer on the old chain is not asked for the new one, and a peer whose split or announced headers are on the new chain is.
An eighth, because a block is asked only of a peer whose chain showed it: a peer whose full reply ended below the block, or one with no record, is not asked while another peer shows it.

With nobody showing a block, a peer that left the path is not asked while one that did not is.
And a peer whose record stops short of the next blocks is probed again.

### `a_seeded_header_walk_stores_drains_and_refills`

One walk from the stored tip.
The first locator and the status line start there.
The first batch is a checkpoint and the empty queue refills from that tip.

With room in the queue the reserved peer keeps walking and a second peer is not asked.
An empty queue still checkpoints.
A refill stores without moving the walk.

An empty queue refills from the confirmed tip.
A full batch stays stored while a walk ask inside its window is not stirred.
On that hub, two catch-up asks at one published tip share one confirmed-chain tail and the locator still starts at a stored path tip ahead of the confirmed tip.

A same-height tip hash and a taller tip each rebuild the tail.

### `a_heavier_header_chain_keeps_its_context`

One hub: a challenger keeps median time while the tip is genesis (invalid at the median, valid one second later).
That hub then confirms a stale ancestor, a heavier chain from below it replaces the candidate and drops its script skip, and a rewind uses the confirmed base work and height.

Difficulty is a second hub, with a block time of 10 minutes.

### `peer_header_dos_and_self_announce`

One hub and one peer.

Verack order: wtxidrelay and sendaddrv2 stick.
Ping is logged.

Redundant verack and version are debug lines and do not disconnect.
A received addrv2 is a debug line.
sendaddrv2 and oversized addrv2 after verack disconnect.
An oversized one is not measured.
An unknown-parent block and compact are covered.
A full header batch continues from its last header.
minchainwork stays silent until the floor.
Bad proof-of-work disconnects and time-too-new does not.
An empty locator serves only a hash that has a body.
An ancient weaker header disconnects unless noban.

A noban or manual peer stays up on a bad block and gathers no score, and a manual peer that sends `sendaddrv2` after verack is still dropped.
A version-3 header at CLTV activation logs `bad-version`, and a far stamp logs `time-too-new`.
An addr reply of 1000 to an addr-fetch peer is not misbehavior and 1001 is.

A `getblocks` locator of 101 hashes gets an `inv` of the blocks after the fork point and 102 disconnects.
A `sendcmpct` announce byte of 2 and a filtered-block `getdata` disconnect, and with no mempool a tx `getdata` gets no reply.
A header naming an `invalidateblock`'d block disconnects although its parent is valid.

A weaker fork 288 blocks under the tip keeps the session and 289 disconnects.

### `p2p_compact_hb_getblocktxn_and_orphan`

One mature pad: HB coinbase `cmpctblock`, 2-tx compact → `getblocktxn` then same-peer compact retry while pending + `blocktxn` connect, unique short-id fill that fails header merkle → `getdata` (not `getblocktxn`, header not `BLOCK_FAILED`) then honest full `block` connects, orphan child GetData then parent accept (INV AlreadyHave), then live `getblocks` → `inv`, inbound `feefilter`, `filterload` disconnect.

The pad seals filters through height 1, does not advertise `NODE_COMPACT_FILTERS` while the tip is ahead, stays silent for a stop at the tip, and answers `getcfilters` / `getcfheaders` / `getcfcheckpt` for the sealed height.
An oversize locator is rejected.
`mempool`, `filteradd`, and `filterclear` disconnect.

Live mutated `block` disconnects in `on_block`.
Inbound `getdata` of 20 witness blocks queues `MAX_SERVE_BLOCKS` (16), sends its `notfound`, and returns.
The rest is served once the writer drains (`getdata_past_serve_cap_waits_for_writer`).

The paused tail is served before the next `getdata`, and the session still pings and times out a peer that does not read (`paused_getdata_tail_is_served_before_the_next_getdata`, `paused_session_still_times_out_a_silent_peer`).
A tip announce or `getblocktxn` block frees no serve slot (`uncounted_bodies_do_not_open_serve_slots`).
Same-peer pending compact skip is `same_peer_pending_cmpct_does_not_getblocktxn_again`.

Tokio-worker park and park-not-reject logs are `peer_blocksonly_and_orphan_tx`.

### `p2p_feeler_completes_and_closes`

Outbound feeler: VERSION then close (`feeler connection completed`).
No live follow.
Dummy has no completed inbound.

Same test: `run_feeler_timed` silence is `Timeout`.
Inbound/outbound/plain silence stay `handshake_timeout_after_silence`.

### `p2p_inbound_full_rejects_extra`

`max_inbound=2`: tx-relaying inbounds hold half.
A second tx-relaying inbound is closed after the handshake, a block-relay-only inbound takes the other slot, and a follow past both is refused.
The first follow stays.

Same test: `select_inbound_eviction` 21-cand ranking (4 block + 5 slow + 4 tx + 8 ping → victim in slow).
A peer that is only noban is not the eviction victim.

### `p2p_v1_wallet_sync_listener`

One node with an extra listener granted `v1,noban@`.
A whole v1 `version` to the primary listener gets no byte back.
On the v1 listener a raw v1 client whose `version` arrives in three writes completes version, wtxidrelay/sendaddrv2, verack, and its row shows `v1` and `noban`.

Ping gets pong.
A bad checksum drops that ping and the next is answered.
A new block is announced and `getdata` serves it.

A BIP324 client still completes there.
Another network's magic, a length past 4,000,000, a command with a control byte, and a flood of bad-checksum frames (counted like v2 decoys) each end the session.
Only the first handshake splits `version` (inside the header and the body, 120 ms pauses past the 50 ms handshake poll).

Its row's transport is `v1`.
A second node started outbound-only (`--listen=0`) with only a `v1,noban@` listener keeps a relaying wallet past the handshake: ping gets pong.
Grant parsing is `v1_is_a_bind_permission_on_a_private_address`.

The own-port rule is `v1_bind_is_its_own_listener_on_its_own_port`.
The listener and inbound-slot refusals are `v1_bind_needs_its_listener_and_inbound_slots`.

### `serve_after_restart_via_reconstruct`

Cold serve via reconstruct.
Restart RAM body queue is empty.
Same-process `rehydrate_block_queue_residue` drops at/below tip, skips empty payloads, keeps above-tip wire, unknown height stays queued.

`has_block` / known-archived keep and tip+1 gap `missing` stay `bq_rehydrate_residue_keep_drop_gap_and_unknown`.

### `reorg_to_longer_branch`

Most-work reorg (hub only — no IBD hang risk).
With the filter index on, the disconnect truncates basic filters and the branch's filters replace them.
Then 20 side blocks received one at a time beat 19 tip-extends (`mempool_reorg.py`), the loser is a `valid-fork` that reconstructs from Class A (not held), an equal-work received branch waits for `preciousblock`, and invalidate / reconsider move between them without parking the old tip.

### `reorg_same_height_then_multi_block_branch`

Mature pad + competing-spend reorg (third spend is prevout-spent, not `multi-spender`).
Same-height rival then multi-block reorg near tip.
`getchaintips` `active` vs `valid-fork`.

16 vs 17 equal-work siblings park as `valid-headers` (product held cap 320 does not FIFO at 17).
`precious_block_inner` (on `tip-accept`, the body of `preciousblock`) the loser.
Less work ignored.

Unknown hash `Block not found` for precious and reconsider.
Invalidating the tip with no precious preference picks the first-seen equal-work held sibling.
With precious set, invalidate adopts that precious equal-work branch, and more total work still beats precious.

Precious of an invalidated hash is a no-op that reconsider does not honor.
A lone side block is `SideBlock`, a weaker branch is ignored, and an unknown parent errors on submit but is held from a peer.
Held cap FIFO stays `hold_body_caps_fifo`.

### `tip_follow_after_ibd`

After IBD, follow + one new tip via inv/headers.
With the filter index on, IBD confirm writes no basic filters.
`rbtc-idx-wb` materializes them to the tip (its caught-up callback fires once, at the tip), then seals the followed block.

With `--sp-tweaks` too: the builder brings both indexes to 5 and is stopped.
A followed block with no builder running moves neither (no confirm path writes index data).
A new builder seals 6, then follows 7.

### `outbound_full_relay_refills_to_max_outbound`

After catch-up, with no `--connect` and no `--trust-peer`, live `outbound-full-relay` sessions equal `--max-outbound` (more than 3) from the address book.
Disconnecting those sessions brings the count back to that cap without a stale-tip wait.
A `--seed-node` `getaddr` reply of more than 3 addresses is dialed as outbound full-relay.

A pinned `--connect` or `--trust-peer` set does not gain book peers.
At the cap, a stale tip rotates one outbound full-relay peer only when seeds are enabled.

### `trust_peer_applies_waivable_faults_from_its_session_only`

The operator CLI (`journey-node`) with `--trust-peer` naming a scripted listener, stderr as the operator log.
Catch-up from that peer connects a block whose coinbase commits to the wrong height and logs one `WARN trust-peer: applied block <hash> height 1: bad-cb-height`.
With the mode on, `submitblock` of an excess-subsidy child is `bad-cb-amount`, the tip stays, and no `trust-peer:` line names it.

The trusted session announcing that same block connects it with one `bad-cb-amount` applied line.
Header faults, proof of work, the other waivable rules, and the mempool marks stay crate units.

### `end_of_ibd_follow`

Miner plus `--sh-index` syncer.
One mature regtest: coinbases pay script A, one spend pays script B.
IBD reaches that tip, leaves IBD, and Electrum history matches.

The next block tip-follows.
Restart does not rewrite the scripthash pack mark.
One more block arrives by write-behind.

Cancelling IBD once the height is below the miner, then `run_p2p`, finishes the same tip and history.
With the syncer caught up, dropping the miner leaves tip follow (not IBD).
A partial datadir whose only peer is unreachable does not open Electrum and stays short of that tip.

Pointed back at the miner, it finishes.

### `end_of_ibd_sh_interrupt`

Same miner and scripts.
The syncer first catches up with `--sh-index` off, then the datadir is frozen after pass 1 (`DONE.keys`, no `DONE.post`).
Resume builds the index and Electrum's first answer is the full A/B history.

Restart does not rewrite the pack mark.
A block mined after the freeze is in that history.
A copy that already has the block, with `include_hwm` at the new tip and that create appended on the unsealed head, still serves the same history and does not open Electrum early.

### `end_of_ibd_work_fork`

Two miners. Their chains split because the fake scruple gives them different deposits.
One chain is harder and stops shorter. The other grows taller with less work.

The syncer IBD-adopts the heavier tip and keeps it across a reopen.
A scripted BIP324 peer advertises height 100,000, supplies two consecutive full windows of a lighter fork, then replays the second: the syncer asks to continue after each advancing window but finishes IBD after the replay.
It then follows one more heavy block from the miners.

This journey exceeds 2s because the replay must reach the protocol’s 2,000-header boundary.
89 harder blocks outweigh both windows without confirming 4,001 easy blocks.

### `end_of_ibd_invalid_heavier_fork`

Three miners on one regtest.
The split miner never halves the subsidy, so from height 20 its taller chain is coinbase excess to the syncer while it still carries the most header work.
Honest forks at 14 and the third miner forks at the first invalid block.

With honest at 17 the syncer keeps the split chain's valid prefix (19) and IBD returns.
Once honest reaches 30, a fresh syncer confirms that prefix, retires the split candidate on the invalid block, rewinds 19 → 14, and finishes at honest 30.

The syncer that kept the prefix restarts, with both peers and then with honest alone, and finishes at honest 30 without rewinding to chase the stored split headers.
A syncer whose only other peer forks at the invalid block finishes on that fork.

### `node_run_p2p_short`

Product `run_p2p` `--blocks-only` `--connect` to a live seeder (`--max-tip-age` so the 3-block pad is not stale IBD).
Process `getpeerinfo` / `getconnectioncount` / `getnetworkinfo` / `getnettotals` / `ping` while connected (v2 `manual`, as Core reports `-connect`; handshake `startingheight` equals the seeder tip; `timeoffset` present; `synced_headers`/`synced_blocks` stay `-1` until the peer announces a header hash (empty getheaders at tip does not copy VERSION height); `servicesnames` present; `getnetworkinfo.timeoffset` present).

After catch-up `localrelay` / mempool `relay_enabled` stay false and `sendrawtransaction` is not `relay disabled`.
Electrum `broadcast` and Esplora `POST /tx` admit decode/consensus errors (not hub-missing / not `relay disabled`).
`addconnection inbound` refuses.

`disconnectnode` unknown `nodeid` / empty params error then a real addr drops that row from the next `getpeerinfo`, the seeder sees it go, and a second `disconnectnode` of that `nodeid` (or of an address never connected) is `-29`.
The `--connect` peer is redialled as `manual` under a new id and the seeder sees the inbound.
`addnode onetry` and `add` of that address succeed and open no second session.

Seeder inbound `tx` then ends that session.
Exit via `stop`.
`max_run_secs=0` is `node_listen_and_exit`.

Mock-clock `timeoffset` is the median (odd N, even N upper-middle, inbound-only 0, peer clock behind).
A connecting dummy reports `-1`.
Header-only and connected peers report `synced_blocks` differently.

A query without a chain errors.
`pingwait`, `NETWORK_LIMITED`, and `noban` are on the peer row.

### Integration / multi-node

Default `cargo test` runs the live P2P catalog above (`two_node`, reconstruct,
dead-peer, hop serve, dual seeder, tip follow, getheaders gap, `run_p2p --connect`,
compact/feeler/inbound-full, hub reorg). Live `P2PNode` tests serialize in-process.
There is no ignored topology tier.

New features: add a high-level scenario; remove obsolete lower-level tests in the same PR.
