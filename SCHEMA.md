# On-disk schema (current)

**Version:** `SCHEMA_VERSION = 31` (`rbitcoin_primitives`).
**Status:** this is the only layout the node reads and writes. There are no
migrations: a table header or `store/meta` with any other version is refused
with `BadSchema` before anything is written.

Operator steps (kill-9 is not a schema problem):
[`docs/operator/storage.md`](./docs/operator/storage.md#schema-version).

## Find it fast

| Question | Go to |
|----------|-------|
| Can this datadir open, or is it refused? | [Changing durable bytes](#changing-durable-bytes) |
| What do I need to wipe or rebuild as an operator? | [Schema version](./docs/operator/storage.md#schema-version) |
| Which files make up a datadir? | [Datadir layout](#datadir-layout) |
| Where is a transaction, header, or scripthash lookup stored? | [Class A transactions](#class-a--transactions), [hash heads](#hash-heads-headerhead-generic), [Class B scripthash](#class-b--scripthash-electrum) |
| What is the current encoding or table geometry? | Pick the table in [Design at a glance](#design-at-a-glance), then follow its section below |
| Does this change require a schema bump? | [What forces a schema bump](#what-forces-a-schema-bump) |
| How large is the reference mainnet store? | [Mainnet census](#mainnet-census-this-trees-reference-datadir-2026-08-13) |

## Contents

- [Changing durable bytes](#changing-durable-bytes)
- [Layout choices](#layout-choices)
- [Design at a glance](#design-at-a-glance)
- [Datadir layout](#datadir-layout)
- [Common file header](#common-file-header-16-bytes)
- [Identity](#identity)
- [Growable var records](#growable-var-records-body--loc)
- [Class A headers](#class-a--headers)
- [Class A transactions](#class-a--transactions)
- [Tx address head](#tx-address-head-segmented-txhead)
- [Hash heads](#hash-heads-headerhead-generic)
- [Class B scripthash](#class-b--scripthash-electrum)
- [Class C chain tip](#class-c--chain-tip)
- [Mainnet census](#mainnet-census-this-trees-reference-datadir-2026-08-13)
- [Query-layer notes](#query-layer-notes)
- [Related docs](#related-docs)

### Changing durable bytes

A populated datadir must not be silently wiped, and it is never rewritten to
another version. A byte-incompatible change bumps `SCHEMA_VERSION` and
updates this file in the **same commit** as the format code. Every datadir
written before that bump is then refused: wipe it and sync again.

A file that does not parse under the live version is a hard error with a
one-line message that names what to wipe. Do not treat decode failure as
"recreate the whole table".

**Endianness:** little-endian for all multi-byte integers.

---

## Layout choices

| Object | Choice |
|--------|----------------|
| Class A | Split `txout` / `seqsigwit` / `spent`; thin LAYOUT17 meta; kinds **0–9**; 8 B spent slots; `spent.ovf` |
| Identity | Dense `txid.body` (32 B/fk); segmented `tx.head` (25-bit + fuse8 v2) |
| Loc | `create.loc` (2 B/create + `create.off` + ovf) and cold `seqsigwit.loc` |
| Class B | SH runs `key_len=40` unique `(sh, create_fk)`; megakey pages ULEB deltas (`ver=1`); body **dir** (sharded). Slab **class** is the byte allocation (32…2048); `used` is the fk count and may exceed `slab_cap(class)` when the ULEB stream fits. Decode `used` fks from the payload. |
| Class C | `confirmed[]` + `header_txs_*`; `strong_tx` bitset; create height is a RAM fence |
| Tweaks | Segmented `sp_tweaks.idx/` + `sp_tweaks.body/` (`off:u32`, body `0`/`33`) |
| Secret | `store.secret` XOR of scripts/witness; `mix_txid` for **open** `tx.head` page-local probes (not shard-by-txid). Sealed MPHF/fuse use the same mixed u64. |

### Writer / RAM policy (not a bump)

| Policy | Choice |
|--------|--------|
| Loc | One loc pair per create; `seqsigwit` is the fat stem (cold) and does not force `txout` splits. `tx.head` rolls the private table at 80% slots only. |
| `strong_tx` | Always L2. **`confirmed`** and **`header_txs_*`** stay in RAM up to 256 MiB, then fd. Open refuses a `header_txs` pair whose two lengths fall on different sides of that cap. |
| `RWF_DONTCACHE` | **Not used.** Confirm notes every spend slot in the delta, and Class A writes no `spent.body` bytes; a fold writes whole pages that checkpoints soon read again. |

### New script kinds

Kind nibble **10–15** is **Corrupt** (no implicit width). A new consensus
script type can be stored as kind 0 **RAW** (CompactSize + bytes) with no
bump. Use RAW when the type is rare. Give it a kind nibble with a known
width, and bump `SCHEMA_VERSION`, when it is common enough to pay a width
table.

### Field widths (10 years)

Assume ~400k–700k creates/day. Ten years ≈ +1.5e9…2.6e9 creates on top of
~1.4e9.

| Field | Width | Headroom |
|-------|-------|----------|
| `create_fk` / `header_fk` | u64 | 1e18-class; not a 10y issue |
| Spent spend fk | u40 | 2^40 ids ≈ 1.1e12 creates; census ~1.42e9 at h=962k. `fk ≥ 2^40` is Corrupt (no wrap) |
| Spent vin | u16 | Consensus max inputs at 400 kWU is ~2.4k. `vin ≥ 2^16` is Corrupt |
| Height / `confirmed[]` index | u32 | ~1e6 heights now; 10y adds ~0.5e6; year 2106 is **timestamp**, not height |
| Loc strides | u8 (create) / u16 (seqsigwit) | Overflow sidecar: `create.loc.ovf` **u32** strides + **u32** `n_out`; `seqsigwit.loc.ovf` u32 strides. Sentinel when txout ≥ 2048 B aligned or `n_out ≥ 256`; seqsigwit ≥ 512 KiB |
| `tx.head` bits | 25-bit segments | Roll + seal; no mono-file widen |
| SH megakey page | 4 KiB delta stream | Page chain; not a single-integer cap |
| `sp_tweaks` off | u32 per segment | Already segmented |
| Script kind | 4 bits | 0–9 used; 10–15 reserved Corrupt; extension = RAW or a kind-nibble bump |

Practical risks are **loc overflow without ovf** (sentinel with missing
sidecar) and **Bitcoin timestamp 2106** (consensus, every node).

### What forces a schema bump

Any **byte-incompatible** change to a Class A / OA / body / idx / SH layout:
if this binary would misread the new files, or the new binary would misread
these.

| Change | Bump? |
|--------|-------|
| New implicit-width script kind | RAW = no; nibble = yes |
| SeqSigWit Δfk | Yes (parked; cold stem) |
| Idx not stride-8 / not u32 | Yes (would retire the 8-align pad) |
| SH `key_len` ≠ 40 or another page encoding | Yes |
| `txid.body` not dense 32 B/fk | Yes |
| Another fuse8 or sealed `.mphf` envelope | Yes |
| Independent rolls / L2 strong / no DONTCACHE | No (writer/RAM only) |

Parked size work: seqsigwit Δfk; drop 8-align pad on empty seqsigwit /
zero-out spent (needs a different idx encoding); `txid.body` compression. Do
not chase `seqsigwit` size as an IBD **hot-set** win — put it on a cold
volume (`--datadir-cold`). Census:
[Mainnet census](#mainnet-census-this-trees-reference-datadir-2026-08-13).

---

## Design at a glance

| Concern | Choice | Why |
|---------|--------|-----|
| Class A body | **Split** `txout` (thin meta + template outs) + `seqsigwit` + `spent` (8 B×n_out) | Pin/SH read outs only; annotate isolates scripts |
| Class A identity | Dense **`txid.body`** sidefile (32 B header + 32 B/txid by create_fk) | Fixed `fk → offset`; head-resolve multi-cand via sidefile, not body peeks |
| Non-coinbase prevout | **`input.body`**: parent `create_fk:u40` + vout `u24` | Smaller than `prev_txid[32]`; archive stamps fk once; wire fills soft `prev_txid` from sidefile/create |
| Txid → create | Segmented keyless **`tx.head.*`** (25-bit OA open + MPHF/fuse sealed) | Open page from `mix_txid`; seal-time value-assigned MPHF + fuse8; **txid.body** verifies identity |
| Spentness | Annotation on **create output** (+ rare multi-list) | No multi-GiB `point.head` open-hash |
| Electrum index | Thin **create_tx_fk only** (inline 1 / geometric slabs / megakey pages) | Packed to ~run size; expand vouts/value/height at query via Class A + Class C |
| Best-chain commit | Advance **`confirmed[]` last** | Tip is the commit point; strong/height may lead tip after kill |

---

## Datadir layout

```text
<datadir>/
  store/
    meta                         # store magic + schema version
    store.secret                 # 32 B CSPRNG secret (scripts/witness XOR, head mix)
    tip_seal                     # soft tip seal after a complete Class C barrier
    header.body / header.head    # Class A headers + hash index (overflow: header.head.gN; each gen has a .mlt multi-list sidecar)
    header.adopt                     # IBD checkpoint list + milestone hash (not a header-chain copy)
    block.invalid                    # blocks that failed connect, kept across restart
    txout.body / create.loc / create.off / create.loc.ovf   # Class A outs (hot loc)
    seqsigwit.body / seqsigwit.loc / seqsigwit.off / seqsigwit.loc.ovf       # Class A inputs+witness when unpruned (cold loc). With seqsigwit.prune these four stay at the file header
    seqsigwit.prune                  # optional: u32 LE pruneheight sidecar (`--prune-seqsigwit`; missing = off). Presence is prune mode
    seqsigwit.keep/                # prune window and pins: one {height}.ssw per retained height. Not a TableFile. Header rbtcssw1, then a body-relative locator
    seqsigwit.pins                   # optional pin sidecar: magic rbtcpin1, count, then height + hash. Torn when the byte length does not match the count, and a torn file fails open. A missing file means no pins: open then deletes keep files at or below the prune height. A pin lasts until unpin, or until a reorg disconnects that block. A pinned height whose keep file is missing or torn fails open. The keep file is synced, then this sidecar
    seqsigwit.reloc                  # optional: append-only files live under --datadir-cold/store
    class_a.synced                   # optional: u64 LE create count a spend commit or scripthash mark named after a Class A sync (missing = 0). Open keeps exactly max(this, the highest `header_txs` create)
    guard/class_c                    # forward 4 KiB images for confirmed[], header_txs first+count, and strong_tx. One mark per flush group. Open copies every named image before any Class C read
    guard/header.body                # empty flag armed only by the first header.body append. Open then takes an empty header.head beside body rows as that append, indexes the rows, and removes the flag once the head names them. Later appends sync rows, then length, with no mark
    guard/header.head                # forward 4 KiB images for one header.head generation (its .mlt appends with no mark). Open copies them before any head read

    *.ahead                          # transient write-ahead page image for the scripthash ingest head (scripthash.ovf/ingest.ahead); removed after a successful flush.
    scripthash.rebuild               # optional: one byte. The next start wipes and rebuilds the scripthash index; removed when that rebuild finishes
    scripthash.dirty                 # optional: one byte while scripthash writes may be unsynced. A --sh-index start that finds it refuses; a wipe removes it
    spent.body                                              # sole-spender 8 B × n_out
    spent.delta/{seg.<id>, idx.<id>, log.<id>, commit, fold}  # spend delta overlay
    spend_durable                    # annotated-through A + durable-through D heights
    txid.body                                       # dense create_fk-ordered txids
    txstat.body / txstat.ovf / txstat.blk            # 8 B/create ULEB econ + per-header tails
    input.loc / input.off / input.body               # spender → parent edges (8 B/input) + n_in (2 B/create)
    tx.head/                     # meta + shutdown snapshot NNNNNN; sealed NNNNNN.mphf|.fuse8
    spent.ovf                    # multi-spender overflow 
    confirmed.body               # Class C: height → header_fk
    strong_tx.body               # Class C: bitset, bit (tx_fk-1) = strong
    header_txs_first.body        # header_fk-1 → first_tx_fk
    header_txs_count.body        # header_fk-1 → tx count
    scripthash.body/NN               # one TableFile per main shard
    scripthash.ovf/body              # ingest + all sealed ovf
    scripthash.head/NN.mphf + NN.val + NN.packed # Class B MPHF main; `.packed` is the pack commit (pass-1 BDZ has no mark)
    scripthash.ovf/ingest                                # global OA ingest (key16+pack8, 2^25)
    scripthash.ovf/NNNNNN[.fuse8][.idx]                  # L0 SHSR pack8
    scripthash.ovf/NNNNNN.mphf|.val|.fuse8               # L1 promoted ovf (at most one)
    scripthash.runs              # leftover catalog (key_len=40); discarded at tip
    scripthash.include_hwm       # max create_fk fully in the durable SH index
    scripthash.cold_progress     # SHCOLDP1 cold-materialize resume marker
    scripthash.unsorted/keys/NN/  # pass 1 dir of SHKSP01 spills (000000…); merge identity-map fold + one walk to head+multi fuse, unlinks; DONE.keys=SHKEYS02 last_fk marker
    scripthash.unsorted/multi/NN.fuse8  # throwaway fuse8 of 0xFFFF keys for pass 2
    scripthash.unsorted/post/NN/  # pass 2 dir of SHPST01 spills (000000…); pack folds to one map then slot_for_key16 + 2+ body; DONE.post=SHPOST02 last_fk; unlinked after pack
    sp_tweaks.idx/  sp_tweaks.body/   # optional BIP-352
    blockfilter.idx/meta              # optional BIP158 basic (`--block-filter-index`): fmt:u32=1
    blockfilter.idx/NNNNNN            # 80 B slot per height from 0: off:u32 ‖ len:u32 ‖ header_fk:u64 ‖ filter_hash[32] ‖ filter_header[32]
    blockfilter.body/NNNNNN           # filter bytes (Core `BlockFilter` content), records back to back, no prefix; new NNNNNN pair when the next start passes u32. Commit: an append with no mark (body bytes, then idx bytes, synced; then the body length, then the idx length, each synced). Open keeps the slot prefix whose records run back to back inside the body, cuts the body to its end, and drops slots whose header_fk is not confirmed[h]. Missing dirs: index off / not built

  mempool/guard/flush              # one forward 4 KiB mark for a mempool flush: new LIVE slots, durable DEAD bytes, and meta (tx.body appends and publishes its length before the mark). tx.body is not renamed

<datadir-cold>/                  # only when --datadir-cold is set
  store/
    seqsigwit.body / seqsigwit.loc / seqsigwit.off / seqsigwit.loc.ovf
    txstat.body / txstat.ovf / txstat.blk
    input.loc / input.off / input.body
    blockfilter.idx/  blockfilter.body/   # when --block-filter-index has created them
    sp_tweaks.idx/  sp_tweaks.body/       # when --sp-tweaks has created them
```

`--datadir` holds every file by default. `--datadir-cold PATH` places the
files the IBD pin path does not read under `PATH/store/` and writes
`seqsigwit.reloc` in the hot store: `seqsigwit.*`, `txstat.*`, `input.*`,
and, once those indexes exist, `blockfilter.*` and `sp_tweaks.*`. Those
are appends and keep no guard mark. Pin / SH /
spend-annotate stay on the hot volume. `--prune-seqsigwit` is separate: witness
for the keep window (`--prune-seqsigwit-keep-heights`, default 288) is only `seqsigwit.keep/{height}.ssw` on the hot
store, and the stem stays a header (an archive enable copies that window out
and cuts it). `txout`, `txstat`, `input`, block filters, and tweaks are not pruned.

**Height → txs:** `confirmed[h]` → `header_fk` → contiguous Class A range  
`[header_txs_first[h−1], header_txs_first[h−1] + header_txs_count[h−1])`.

**Who writes what:** see [`docs/concurrency.md`](./docs/concurrency.md). IBD unified pipeline: confirm **commit** stage is the sole Class A appender (+ Class C / spends / tip); prep only plans Class A; peer IO does not write the store.

---

## Common file header (16 bytes)

| Offset | Size | Field |
|--------|------|-------|
| 0 | 4 | Magic `RBT1` |
| 4 | 2 | Schema version (u16) — **31** (`SCHEMA_VERSION`). Any other value is refused |
| 6 | 2 | Table kind (u16) |
| 8 | 8 | Logical length (bytes), including this header |

### Table kinds

| Kind | Name |
|------|------|
| 1 | meta |
| 2 | header |
| 3 | txout (`txout.body`) |
| 4 | input *(unused id; no standalone tables)* |
| 5 | output *(unused id; no standalone tables)* |
| 6 | point *(unused id; no point.head)* |
| 7 | strong_tx |
| 8 | confirmed |
| 9 | array_link (idx files, dense arrays) |
| 10 | hash_head |
| 11 | scripthash |
| 13 | spender (`spent.ovf` multi-list) |
| 14 | txid_body (`txid.body`) |
| 15 | sp_tweaks (`sp_tweaks.body`; idx uses array_link) |
| 16 | seqsigwit (`seqsigwit.body`) |
| 17 | spent (`spent.body`) |
| 18 | delta loc (`create.loc` / `seqsigwit.loc` and `.ovf`) |
| 19 | txstat (`txstat.body`, 8 B/create) |
| 20 | txstat overflow (`txstat.ovf`) |
| 21 | txstat per-header locator (`txstat.blk`, 16 B/header) |
| 22 | inputs (`input.body`, 8 B/input) |
| 23 | inputs loc (`input.loc`, 2 B/create `n_in`) |
| 24 | blockfilter (`blockfilter.body`) |
| 25 | spend delta segment (`spent.delta/seg.<id>`) |
| 26 | spend delta directory base (`spent.delta/idx.<id>`) |
| 27 | spend delta directory log (`spent.delta/log.<id>`) |

---

## Identity

- **FK 0** = null / absent; otherwise **1-based** dense id into the table’s idx or bit/slot space.
- Lookups that use a **16 B key prefix** must **verify** full identity against Class A body when required.

---

## Growable var records (`*.body` + loc)

Used for Class A `txout` / `seqsigwit` / `spent`.

- **body:** append-oriented **unframed** payloads (no per-record length prefix).
- **loc:** `create.loc` (txout + `n_out`) and `seqsigwit.loc` (cold); ovf rows
  are 16 B with u32 strides/`n_out`.
  Header hash lookup is a separate `HashHead`, not this loc.
- Record length = loc pair (txout/spent) or `seqsigwit.loc` (seqsigwit). Last record
  uses 8-aligned published body end.
- FK = 1-based create id.

---

## Class A — headers

### `header.body` record (fixed 88 bytes)

Consensus fields only. Block size and weight are not stored
here. A reader sums the header's `txstat` rows (`80 + compactsize(n) + Σ size`,
weight `4 * (80 + compactsize(n)) + Σ weight`).

| Field | Type |
|-------|------|
| prev_fk | u64 |
| version | i32 |
| timestamp | u32 |
| bits | u32 |
| nonce | u32 |
| merkle_root | [u8; 32] |
| hash | [u8; 32] |

### `header.head`

Open-address hash head (see [Hash heads](#hash-heads-headerhead-generic)): key = 16 B prefix of block hash → header fk. Multi-list for prefix collisions. Load ceiling **7/8**; overflow is a sibling generation, not an in-place rehash.

**Create:** single file. Mainnet **2²²** slots (~96 MiB sparse, ~3.67 M headers at 7/8). Tiny tests use 64 slots so generation roll is exercised.

**Overflow:** `header.head.g1`, `.g2`, … each twice the slots of the generation before it, so a lookup probes about log₂ generations, not one per 7/8 of the create count. Each file carries its own slot count. Probe newest-first.

**Open:** a **single** file smaller than the create target is rewritten on open at the target slot count: write `header.head.grow`, fsync, rename over the live file (`.mlt` kept; no concurrent probes). Crash during rewrite leaves the previous undersized file. A target-sized gen0 with `occupied==0` and a non-empty `header.body` or `.mlt` is **Layout refuse** (wipe `header.head`, `header.head.mlt`, and `header.body`, reindex) — not a silent empty index.

### `header.adopt`

Sidecar for the IBD header walk. Not a schema bump and not a second copy of `header.body`. Missing is an empty walk. A file that does not parse does not skip scripts by height.

```text
0..8     magic b"rbtchdr1"
8..12    u32 LE checkpoint count
repeat   hash [u8; 32] ‖ height u32 LE ‖ work [u8; 32]
         ‖ header [u8; 80] (zeros if none)
         ‖ ntimes u8 ‖ 11 × time u32 LE
         ‖ period height u32 LE ‖ period-start header [u8; 80] (zeros if none)
         ‖ full-difficulty height u32 LE ‖ full-difficulty bits u32 LE (0 if none)
then     milestone hash [u8; 32] (zeros if none)
         base hash [u8; 32] ‖ base height u32 LE ‖ base work [u8; 32]
         tip header [u8; 80] (zeros if none)
         period height u32 LE ‖ period-start header [u8; 80] (zeros if none)
         full-difficulty height u32 LE ‖ full-difficulty bits u32 LE (0 if none)
         base period height u32 LE ‖ base period-start header [u8; 80] (zeros if none)
         base full-difficulty height u32 LE ‖ base full-difficulty bits u32 LE (0 if none)
```

Each checkpoint is 285 bytes. The tail is 364 bytes. Length is exact: `12 + count × 285 + 364`. A shorter file does not parse, and the script skip stays off.

Each checkpoint is the hash, height, and total work at the end of one look-ahead reply past the download queue, plus that reply's last header, up to 11 timestamps ending there, and the difficulty period after that header. `ntimes` is how many of those 11 slots are live, oldest first. The milestone hash is the header at the anchored milestone height when the walk passed it. The base is the stored header the checkpoints were built on. On restart, if that height already has a different hash, the file is ignored. A reorg below the base deletes the file. While `block.invalid` lists a block above the saved base, or one whose height is not found within 64 headers of the best chain, a saved candidate above the confirmed tip is not restored: it may build on that block, so the walk starts again from the tip. A listed block at or below the base is on no chain that walk can take. The per-checkpoint header, timestamps, and period-start header let the next look-ahead, a fork from that hash, or a rewind onto it check `nBits` and median time without a row in `header.body`. Full-difficulty height and bits are the last header in the period whose `nBits` are not the minimum-difficulty limit, so a restart can walk testnet difficulty back. The same pair is stored again for the base, for when every checkpoint has been rewound. The tail's period fields are the walk tip. Headers between the queue and that tip are not in this file.

### `block.invalid`

Sidecar of blocks that failed connect on a consensus rule, so a restart does not adopt a stored header chain through them again. A missing file is none. A file that does not parse is none and is replaced at the next mark. The whole file is written again (synced temp file, rename, directory sync) for each new failure and when `reconsiderblock` clears one. An IBD failure is written here before the retired walk goes to `header.adopt`. While a failure is not on disk, no walk is saved to `header.adopt` and an existing one is removed, and every later mark tries the write again. A restart while the write still fails has no record of that block and validates it again.

```text
0..8     magic b"rbtcinv1"
8..12    u32 LE count (at most 4096)
repeat   block hash [u8; 32]
```

Length is exact: `12 + count × 32`. Oldest first. Past 4096 the oldest hash gives way, so the newest failure survives restart. Mutated bodies, a header timestamp too far in the future, store and engine faults, and operator `invalidateblock` are not written. A descendant is invalid through its ancestor: the startup header scan and the IBD resume seed do not walk through a listed hash.

---

## Class A — transactions

### Dense identity sidefile (`txid.body`)

```text
offset 0..32    — 32-byte file header (standard 16-byte TableFile header + 16 pad)
offset 32+(fk-1)*32 — txid for create_fk = fk (1-based)
```

Append-published with Class A body/idx on the sole Class A write path. Count must match `txout` / `seqsigwit` / `spent` / `txid.body` / `txstat.body`. Head-resolve multi-cand identity peeks this file (fixed offset), **not** a body prefix.

### Confirm-time econ (`txstat.body`)

```text
txstat.body  offset 0..32            — TableFile 16 + 16 pad
             offset 32+(fk-1)×8      — 8-byte cell
txstat.ovf   append-only             — remaining ULEB bytes when the stream exceeds 8 B
txstat.blk   offset 32+(header_fk-1)×16 — off:u64, len:u32, n_ovf:u32
```

Cell payload is three canonical ULEBs: `fee_sat`, `base` (non-witness
size), `wit_extra` (`total_size − base`). `n_in` is `input.loc` (u16). Readers
derive `size = base + wit_extra` and `weight = 4×base + wit_extra`. All-zero
cell = unstamped. A truncated ULEB or fewer than three fields means the rest
of the stream is in that header's overflow blob (`encoded[8..]` only). Missing
tail is `Corrupt("invariant: txstat overflow missing")`. Overlong ULEB is
Corrupt. Trailing non-zero after three fields is Corrupt. Class A append of
placeholders is all-zero and never overflows; only a confirm stamp can emit
tails.
Blob entries are `u16 index_in_block` +
`u8 nrest` + rest, in block-index order. Empty header: `len=0`.
Pin / SH / tweaks do **not** open these files.

### Spender → parent edges (`input.body`)

```text
input.off   ArrayLink: per 1024 creates, u64 file offset of the next window's first input
input.loc   2 B/create: n_in as u16 LE. 0 = unstamped
input.body  8 B × input, vin order
```

`n_in > u16::MAX` is Corrupt (no `input.loc.ovf`). A coinbase is `n_in == 1` and one null edge. Body record: parent `create_fk` as u40 LE (`0` = coinbase), then parent vout as u24 LE. `fk ≥ 2^40` or `vout ≥ 2^24` is Corrupt. A null parent with nonzero vout is Corrupt. The spending `vin` is the record index. Prefix-sum of `n_in` from the window checkpoint is the body offset (`8 × edges before this window`). Confirm appends these rows with Class A. `input` and `txstat` are not pruned.

### Split bodies

Each create_fk has three 8-aligned var records (loc maps; independent
stems; spent length is `8 × n_out` with `n_out ≥ 1`):

```text
txout.body  S:  thin LAYOUT17 meta | outputs (kind nibble + template payload)
seqsigwit.body Sw:  per-input flags|seq?|script_sig?|witness?
spent.body Ss:  8 B × n_out  (flags + u40 fk + u16 vin). Multi overflow → spent.ovf
```

New records set flag bit 4 (`PREV_ON_INPUTS`) and do not store parent `create_fk` or vout; that edge is `input.body`. A record without bit 4 is Corrupt. Empty seqsigwit: **8-byte zero pad** so loc strides stay strictly monotone.
Pin / SH / Electrum tweaks read **`txout` only**. Annotate RMW is on **`spent`** (`abs = Ss + 8×vout`).
Reconstruct zips `txout` + `seqsigwit`. First-wave Outs reads stay on the starting
OS page unless `4+(max_need+1)×38` (LAYOUT17 meta + kind + 5 B uleb amount + P2TR;
empty need: the loc span) is likely to spill; then the first wave is the full loc
span. Extend still covers a missed need.

There is **no** leading magic byte and **no** leading txid in a record.

**Alignment:** `S % 8 == 0` only. The pad exists so record starts match
**stride-8** (`IDX_STRIDE = 8`): loc stores body lengths as stride units.

Decode walks meta + runs to a logical end; any remaining bytes in the loc span must be **all zeros**. Non-zero trailing garbage is corrupt.

**Body meta (LAYOUT17, variable):** first byte bit 7 = `LAYOUT17`
(required). Bits 0–2 encode version 1/2/3 (else explicit i32 LE); bit 3 =
locktime 0 (else uleb locktime). Bit 4 (`N_IN_TXSTAT`, required) says there
is no uleb `input_count` (`n_in` is on `input.loc`; decode reports 0 until a
reader fills from that locator). Bits 5–6 reserved (nonzero → Corrupt).
v2+locktime 0 is **1 B**.
`CreateLocPair.n_out` (≥ 1) fills `TxRecord.output_count`. Soft `TxRecord.txid` is
filled from the sidefile on get paths.

### Create / seqsigwit locators (`create.loc` / `seqsigwit.loc`)

```text
create.off              # ArrayLink: per 1024 creates, u64 txout_abs + u64 spent_abs
create.loc              # 2 B/create: (txout_strides:u8, n_out:u8)
create.loc.ovf          # sorted 16 B: fk:u64, strides:u32, n_out:u32
seqsigwit.loc / seqsigwit.off / seqsigwit.loc.ovf   # u16 strides; cold with seqsigwit.body
```

`n_out` is the true output count, always ≥ 1. Spent length is `8 × n_out`.
Loc byte **0** = overflow (`n_out ≥ 256` or txout aligned length ≥ 2048).
`create.loc.ovf` holds the true u32 strides and `n_out` (a ~1 MiB OP_RETURN is
~125k strides; min-size outputs in a 1 MB stripped tx can exceed 65535).
`seqsigwit.loc` **0** = overflow (`strides ≥ 65536`, i.e. ≥ 512 KiB). Missing ovf
when a sentinel is set is `Corrupt("invariant: create.loc overflow missing")`
(or seqsigwit). Checkpoints (~22 MiB) are RAM; do not L2 `create.loc`. Lookup `range_batch`
reads and prefix-sums only through the highest fk in each 1024-create window
(not the unused tail). Those window preads are **one** bulk batch (held
head-resolve session, else `pread_batch`). Every window uses a SIMD prefix
sum (`u8×8` SSE2 on x86_64, NEON on aarch64); overflow slots (u8 `0`) are then
corrected from `create.loc.ovf`.

One `create_loc_range_batch` yields both `(txout, spent)` and `n_out`. Lookup
stamps both ranges; load copies the stamp; write appends loc and keeps RAM
packs until write of the last height whose TipOnly had started at note
(`lookup_started_hi`; just-written abs; fill of that write runs first). Write
does not pread `create.loc`.

`spent_abs(off, vout) = off + 8×vout`.

### Input encoding (embedded)

| Field | Encoding |
|-------|----------|
| flags | u8 — `SEQ_FINAL`, `EMPTY_SCRIPT`, `EMPTY_WITNESS`, and bit 4 `PREV_ON_INPUTS` (required); the other bits are reserved (Corrupt) |
| sequence | omitted if `SEQ_FINAL`; else u32 LE |
| script_sig | omitted if empty; else CompactSize len + bytes |
| witness | omitted if empty; else CompactSize n + (len + bytes)×n |

**Soft `prev_txid`:** RAM-only for wire rebuild; filled from **`txid.body`**
(or the create’s known identity) when needed. Not stored in the input stream.

**Decision:** stamp `create_fk` at archive (batch map → sticky → `tx.head`) so confirm/cache can skip head probes on already-resolved edges.

### Output encoding (`txout.body`)

```text
flags:u8 (bits 0–3 SCRIPT_KIND, bits 4–7 amount exp 0–9; 10–15 Corrupt)
uleb128 mantissa
  sats = mantissa × 10^e
  canonical compact: largest e ≤ 9; e < 9 and mantissa divisible by 10 (except 0) is Corrupt
  zero amount is e=0, mantissa 0 (messy amounts stay e=0: no trailing factor of 10)
kind payload:
  0 RAW            CompactSize + bytes
  1 EMPTY          none
  2 OP_TRUE        none
  3–5 P2PKH/P2SH/P2WPKH   20 B hash
  6–7 P2WSH/P2TR          32 B
  8 OP_RETURN_PUSH CompactSize + data (canonical single push)
  9 P2A            none (`51 02 4e 73`)
  10–15            reserved — decode **Corrupt** (no implicit width)
```

**Amount nibble vs reserved flag bits.** `e` lives in flags so the first
amount byte *is* the ULEB. That keeps canonical mantissa `16..=127` at one
byte — 25 BTC, 12.5 BTC, 330 sat P2TR dust (`33×10`), 25-series fees/change.
Those are the live UTXO set, not 2010 coinbases (the whole 50/25/12.5
subsidy series is ~MB vs raw ULEB, ~420 KB vs a 1-flag prefix encoding).
Spare **bits** do not skip a later occupied-Class-A wipe; unused nibble
**values** `10–15` are the soft-extend hook (same pattern as kind `10–15`:
old writers never emit them; this binary Corrupt; a later version may bind
one code to “extension follows” and still read `e=0..=9` records).

| Rejected | Why not |
|---------|---------|
| Core `CompressAmount` packed into one integer | Can *grow* the following ULEB vs raw sats |
| 3-bit `e` (`0..=7`) + reserved bit 7 | 25/50 BTC become 2-byte mantissas; one boolean is already an unused nibble value |
| Cap `e` at 8, leave `9..=15` unused | Extra headroom we do not need; `e=9` is cheap (50 BTC is already `50×10^8`) and matches kind’s `0..=9` live |
| Use `e=0..=15` | 100 BTC is already `(9,10)` = 1 ULEB byte. A byte comes back only for round ≥10000 BTC (`(9,1000)` is 2 bytes). Occupying `10–15` spends the amount-nibble soft-extend hook for that |
| 1 flag bit `multi` + first amount byte `exp:4\|mant:4` + ULEB rest | Buys 3 flag bits. Pays +1 byte whenever leftover `m` is `16..=127` (see above). Continuation on the amount byte instead steals an `e` or `m` bit and cannot keep 4+4 |

Decode expands templates to wire scripts (P2TR is `5120||32`). XOR at rest
covers hash/data only. Spender flags live only on `spent`. A new consensus
script type is stored as kind 0 **RAW**, or gets an implicit-width nibble
with a `SCHEMA_VERSION` bump. See [Layout choices](#layout-choices).

### Sole-spender slot (`spent.body`)

8 B per vout at `Ss + 8×vout` (512 slots / 4 KiB page):

| Offset | Field |
|--------|-------|
| 0 | flags (`MULTI_SPENDER` bit 2; other bits reserved, Corrupt) |
| 1–7 | u56 LE = `(vin as u64) << 40 | (fk.0 & (2^40-1))`. `fk ≥ 2^40` or `vin ≥ 2^16` is Corrupt (no wrap). |

| `MULTI_SPENDER` | packed field |
|-----------------|--------------|
| 0 | 0 = unspent (`fk=0`, `vin=0`); else sole **spending_tx_fk** + spending **vin** |
| 1 | head fk into `spent.ovf` (`vin` in the sole slot is 0; vins live on ovf nodes) |

Best-chain spentness also requires `is_confirmed_strong(spender)` (annotations may outlive reorgs).

The node records every spend slot in `store/spent.delta/`. Class A writes no `spent.body` bytes: an append publishes the new end in the header and does not extend the file. `spent.body` is sparse: it holds only the pages a fold wrote, and a page no fold wrote reads zero wherever the delta holds nothing. Its header end is the published end even where the file is shorter. A fold is the only writer of `spent.body` slots. All little endian:

- `seg.<id>`: a 16-byte table header in a first block of its own, then records `page_off:u64 | count:u16 | count × (rel:u16, meta:[u8; 8])`, `rel` ascending, explicit zeroes included. A record holds every override its page has over its base since the page last folded. Each generation's records start on a fresh 4 KiB block past the first, or in the next segment when that leaves no room; a segment holds 16 MiB of records past its first block, then the next id starts. Records are never rewritten.
- `idx.<id>`: a 16-byte table header, then one 12-byte entry per body page, `generation:u32 | placed:u64`. Generation zero is a page no generation wrote. `placed` is `segment:22 | offset:23 | len:12 | base:7`, high bits first: `offset` is the record's start past the first block and `len` its length, both in halves; `base` is zero for a page no fold wrote, else the page's nonzero `spent.body` slots in eights, rounded up. Segment zero names no record: a nonzero base reads `spent.body`. A base is written once, to a new file, and never again.
- `log.<id>`: a 16-byte table header, then one batch per generation since base `<id>`, each starting on a fresh 4 KiB block: `generation:u32 | count:u32 | dir_pages:u32 | crc32:u32`, then `count × (page:u32, entry)`. The CRC-32 covers the header with a zero checksum, then the entries. A batch sets the directory length to `dir_pages` and then the entries it lists. Generations rise from batch to batch, every entry carries its batch's generation, and the last batch ends exactly at the commit's `log_end`; anything else refuses open, never reading as a page without a record.
- `commit` (144 bytes): `magic | schema:u16 | layout:u16 = 6 | generation:u32 | dir_pages:u32 | active:u32 | ring_len:u32 | active_end:u64 | record_bytes:u64 | fold_bytes:u64 | fold_records:u64 | idx_bytes:u64 | base:u32 | base_pages:u32 | log_end:u64 | 8 × (generation:u32, sealed_tip:u32)`. `active` and `active_end` are the segment appends go to and its committed end. The directory is the first `base_pages` entries of `idx.<base>`, then `log.<base>` up to `log_end`. The four counters are lifetime writes: record bytes, composed page bytes a fold wrote (to `fold` and to `spent.body`), records folded, and directory bytes. The ring holds the newest generations, oldest first, each with the highest confirmed tip its records may name spends from; a checkpoint never lowers it. Any other length or layout, or a `spent.delta` that is a file, refuses open with a wipe line before anything is read or copied: earlier schema-30 builds wrote layouts 0 and 2 to 5.
- `fold`: `magic | schema:u16 | reserved:u16 | count:u32`, then `count × (page_off:u64, image:[u8; 4096])`, each image a whole composed page that readers find in `spent.body`. It exists only between a fold's copy and its commit.

No write touches a 4 KiB block holding bytes the commit names, so a block a crash tears to zeroes loses nothing committed: segment records and log batches start each generation on a fresh block past the segment's header block, a base is never written once named, a roll cuts a segment on a block boundary, and no delta table header is rewritten after the file is created. A fold over a page `spent.body` holds copies it from a synced `fold`; a fold over a page no fold wrote writes `spent.body` directly, since nothing reads that page there until the commit names it.

A checkpoint publishes one generation. The freeze that seals the open notes runs under the exclusion confirm and disconnect take; after a disconnect since the last freeze, a sealed note whose spender is no longer best chain becomes an explicit zero there, so a generation's ring tip bounds every spender it holds, and a reconnect reads that zero and notes its spend again. The merge reads no spender. It appends one record per sealed page to the active segment, past every byte an earlier attempt wrote. It reclaims segments, sparsest live byte share of their record bytes first, counting a record of a page this generation rewrites as dead, while a segment's live share is under a threshold that rises with the delta: twice the segments' share of the `spent.body` published length, and never under 5% (with fewer than 3 segments, 5% alone). A delta at 10% of `spent.body` takes segments under 20% live, one at 25% those under half, and past 50% any at all. It stops at the first segment over the threshold, at 2 segments, or once it has reclaimed twice the larger of this checkpoint's record bytes and one segment, so a delta above the threshold shrinks under steady inflow. A live record in a reclaimed segment is folded into `spent.body` when its spends cover at least half the slots its page has unset under its base (any record, past 50%). The unset slots are the page's slots less its base count, rounded down, and a spend is a nonzero entry, so deciding reads no page; an entry rewriting a slot already spent, which only a reorg makes, counts too and folds the page a little early. A page therefore folds again each time its delta spends half of what the last fold left unset. Any other live record, one on a page not wholly below the published end, or one on page 0, whose first block holds the `spent.body` header, is carried: appended unchanged to the active segment with this generation's records. Reclaim reads only a victim's live records, found from the RAM directory, touching ones in one read; a record of a page this generation rewrites is not read. A sealed page whose committed record already spends half its unset slots folds as it is touched, when its segment's generations are all at or below the durable height's ring generation and the page is foldable: its new record holds only the sealed notes, over the base the fold left. Folds run in rounds of 4,096 pages, each round composed, written and synced into `spent.body`. A segment folds only when every live record in it comes from a generation whose ring tip is at or below the `spend_durable` durable height: a slot in `spent.body` is out of reach of the open filter below, and below that height every spender is durable in Class A. A fold composes each record over its base: the `spent.body` page when a fold wrote it, else zeroes, never a page the commit does not name. An image with no slot set writes nothing and leaves the page zero. A record whose page this generation rewrites is neither folded nor carried; it dies with this generation. Then it syncs the segments, writes its entries as one log batch and syncs it, renames `commit`, syncs `spent.delta/`, and removes `fold`. Once the log would pass both its base's size and 4 MiB, the generation instead writes the whole directory to a new `idx.<generation>` and an empty `log.<generation>`, syncs both and `spent.delta/`, and the commit names that pair; the old pair is removed after the commit. RAM installs the new entries and drops the sealed notes in one step after that. A rename that lands before an error, a failed directory sync, is installed too, and the next checkpoint syncs `spent.delta/` again before it builds on that commit. Segments no entry names are unlinked after the commit, once no reader holds them. `spend_durable` advances only after the commit. A failed attempt keeps its sealed notes, so the retry rewrites every page the attempt touched.

Open reads the commit first and refuses one it cannot read before touching anything. It then copies a leftover `fold` onto `spent.body`, only below the published end, and syncs it. It trusts the commit alone, not the table headers. It reads the base and the log up to `log_end`, ignores bytes past `log_end` and `active_end`, and deletes every segment file no entry names and every `idx.<id>` and `log.<id>` but the pair the commit names; it writes nothing to them. After a crash the next generation and segment id are the ones the crashed attempt used; what that attempt wrote lies past the committed ends or in files the commit does not name, so none of it is selected. A segment an entry names that is missing or shorter than its records refuses open. The commit is written before the files are created, so segments without a commit refuse open. Open then cuts every slot at or past the `spent.body` end: pages wholly past it leave the directory and read zero, and a page straddling it is rewritten as a record over zeroes of its slots below the end, its `spent.body` slots included, so bytes a fold wrote past the end are never read for the creates that take those offsets again. Node open, before replay and before any append and even when no block is left, runs `keep` over every page a ring generation wrote when that generation's tip is above the recovered tip, or over every page when the whole ring is above it, publishes the result, and lowers the ring tips to the recovered tip. A crash can cut the blocks those spenders came from, and the next create to take one of their fks must not read as spending the output.

Confirm notes every spend, a spend of an output created earlier in the same block or batch included, in the delta after the block's Class A append is published. Readers check the open notes, the sealed notes, the page's entry, then `spent.body` only on a page a fold wrote. A slot the record does not hold reads its base; an explicit zero in a record hides it. A record or slot that does not decode is an error, not a miss. Each checkpoint logs a compact INFO line, `store: spend delta gen=`, with `since_ms`, `new_record_bytes`, `dense_record_bytes`, `carried`, `segments`, `written`, `notes_ram`, and `total_ms`. A DEBUG `store: spend delta … timing` line (category `store`) gives that checkpoint's reads, writes, and milliseconds per step, and also `bytes`, `live`, `spent_body`, the lifetime counters, and `written_per_body_permille`: every byte written for historical spend tracking (records, directory bytes, folded pages) per thousand bytes of `spent.body`. Open logs `store: spend delta open` once, at INFO, with `segments`, `bytes`, `live`, `spent_body`, `written`, `records`, `idx`, `folded`, `fold_records`, and `notes_ram`.

### Multi-spender overflow (`spent.ovf`)

Fixed 16 B records, append-only: packed `(fk:u40, vin:u16)` | `next:u64`.
Promote sole→multi copies the old `(fk,vin)` onto the first node.  
Only when an outpoint has **≥2** annotated spenders.

**Decision:** sole spends stay on the create output (no giant spend multimap head).

### Header ↔ tx range

- `header_txs_first[header_fk − 1]` = first_tx_fk (0 = no body)
- `header_txs_count[header_fk − 1]` = n  
Contiguous assignment required: block membership is an arithmetic range.

### Optional BIP-352 thin tweaks (`sp_tweaks.*`)

Optional side index. Missing dirs are empty (not `Corrupt`,
not a head recreate). Created when `--sp-tweaks` is on.

**Tip / strong height only** — no `header_fk` in the idx. A reorg truncates
above the new tip and those heights are written again. `put` requires
`confirmed[h]` to be the header being indexed.

```text
sp_tweaks.idx/meta       origin:u32 ‖ fmt:u32=3
sp_tweaks.idx/NNNNNN     slot[i] = off:u32     // start in that body file
sp_tweaks.body/NNNNNN    u8 len ‖ [u8; len]    // 0 = none; 33 + A_tweak
```

Body encoding is the original variable-width `0` / `33`. Each body file’s
published start offs stay in `u32`. When the next record’s **start** would
exceed `u32::MAX`, open a new `NNNNNN` pair (lookup is still this slot + next
slot in that file, or that file’s HWM). `n_tx` comes from
`header_txs_count[confirmed[h]]`.

Reorg: truncate slots above the new tip (same era as SH HWM).

Durability: a put is an append with no mark (crash-recovery.md, the sector
rule). Body and idx bytes are synced, then the body length, then the idx
length, so an idx slot on disk never points at body bytes a power cut can
lose.
Open (and first enable) repairs a crash tail: slots above the tip (a
disconnect whose truncate never ran) are dropped, then the last record is fit
to its `n_tx` — body bytes past it are cut, and a short record drops its slot.

---

## Tx address head (segmented `tx.head/`)

Keyless open-address tables: **txid → dense create_fk**, one **fixed-bits** head
per segment. There is **no** monolithic growing single `tx.head` file and **no**
bits-widen / shadow-resize path. Module map: [`docs/heads.md`](./docs/heads.md).

| Property | Current |
|----------|---------|
| Files | `tx.head/meta` (**v2**: per-segment `sealed`, `tagged`, and `mlt` flags) + shutdown snapshot `tx.head/NNNNNN` while that segment is unsealed; sealed `NNNNNN.mphf` + `.fuse8` + `.mlt` |
| Default | **BITS=25**, **4 B** entries → **128 MiB** per segment (`2^25` slots) |
| Bits | Tiny **16**, otherwise **25**. No process env. The entry is always 4 B; a footer that says 8 B **refuses** (`tx.head footer entry width`) |
| Entry | LE u32 word `rel \| fp << bits`. Low `bits`: **relative** create id, **0 = empty**, `fk = first_fk + rel − 1`. Spare high bits: fingerprint of the mixed key, `1..=2^(32−bits)−1`; **0 = untagged**, matches every key. No fingerprint at bits 32 |
| `mlt` flag | Value 4, set when seal renames `NNNNNN.mlt`, including an empty 4-byte image. A segment without the flag and no `.mlt` is an empty multi-list. The flag set with a missing or short file is unreadable (`tx.head mlt missing` / `tx.head mlt short`): open wipes `tx.head` and rebuilds it from `txid.body` |
| Capacity | Segment ends at **80% of head slots** (`max_keys`) → open the next private table, seal the previous on a sidecar. Class A loc/body size does **not** cut `tx.head`. |
| Seal filter | **Binary fuse8** (~9 bits/key, no false negatives, FP ≈ 0.39%) built **once on seal**; open segment has **no** filter |
| Fuse file | `BF8R` + **version** (2) + LE body |
| Probe | Open tail: page-local double-hash (1024 slots/page) through a private slot table (no syscall); a slot whose fingerprint differs is skipped; `txid.body` verifies the rest. Sealed: RAM fuse skip, then unique 4 KiB packed BDZ `g` pages (not loaded into process heap); MPHF output is `rel−1` |
| Insert | First empty in-page (or same relative id idempotent); second same-txid goes **deeper** |
| Lookup | Pin by txid → **open** (every unsealed table) → each **sealed** segment newest-first; fuse-gate sealed; body-verify ([`docs/heads.md`](./docs/heads.md)) |

**Publish order on seal:** open the next private table and persist
`tx.head.meta` (two unsealed) → sidecar writes fuse8 + value-assigned MPHF → mark the
previous segment sealed in meta → unlink a leftover snapshot. Insert does not join the
sidecar and does not write the open table. Lookup probes every unsealed table until publish.
Shutdown writes the open tail once; footer `generation` is the segment count.

**Probe note:** open-tail candidates for a key share one page of the private table (no IO).
Keyless slots cannot Robin-Hood. Sealed: RAM fuse skip, then unique 4 KiB
BDZ `g` pages (`KIND_MPHF_G`). Kill mid-seal leaves at most
one unsealed non-tail; open rebuilds its fuse keys from Class A and
seals it, and rebuilds an unsnapshotted tail from `txid.body`. Two unsealed non-tails is **Corrupt**.

**Capacity @ 0.80 load (25-bit):** ≈ **26.8 M creates/segment**, ~29 MiB fuse8 when sealed (~6.1 B total sealed storage per create including head slots).

**Wipe / empty-head rebuild:** writes MPHF+fuse8 **directly** from `txid.body`
(no historical OA). Ranges seal in parallel: min(CPUs, free RAM / 1 GiB,
range count); `RBITCOIN_TX_HEAD_REBUILD_WORKERS` overrides (`1` = serial).
Default range **2²⁵ keys** (`RBITCOIN_TX_HEAD_REBUILD_SEAL_BITS=25`); **26** is
wider. Remainder is sealed; an empty open tail is created. Live IBD rolls the
private table at 80% slots (~26.8 M), so rebuild ranges match live seal size.

---

## Hash heads (`header.head`, generic)

Used where the key is a 32 B hash and the value is a single fk (or multi-list).
Not `tx.head` — see [`docs/heads.md`](./docs/heads.md).

- Slot = **16 B key prefix** + **8 B packed value** (24 B); power-of-two slots; linear probe.
- Packed value: sole fk (high bit clear), or `MULTI_BIT | list_fk` → sibling `.mlt` (`create_fk:u64 | next:u64`, newest first).
- Multi-list: 16 B prefix collisions and BIP30-style multiples.
- Identity: `get_all` candidates + **body verify**.
- Insert past **7/8** is full: `header.head` rolls a sibling generation at twice the last generation's slot count. Occupied tables are never rewritten while serving. Undersized **single-gen** files are rewritten at the create target **on open** (`header.head.grow` then rename). Target-sized empty gen0 with a non-empty body/`.mlt` is Layout refuse.

**Not** used for `tx.head` (keyless address) or for scripthash **create lists** (slabs; megakey page chains).

---

## Class B — scripthash (Electrum)

Thin create index: **create_tx_fk only** (no vout in the index). Creates only
(outputs); spends join via Class A + spend annotations.

### Sorted create_fk invariant

For each key, durable create_tx_fks are **strictly increasing** by `create_tx_fk.0`
(within a slab, within each megakey page, and across pages).

**Insert / batch model (tip + warm residual):**

1. Read **max existing** FK (slab decode or **last page only** when paged; inline from head).
2. When every batch fk is at or above it, append the higher ones: grow the slab
   class if needed, or fill the last megakey page + new pages. **No full chain
   walk** on this path.
3. When a batch fk is below it (a replay, or an earlier batch that never
   landed), read the key's whole list. Fks already there are skipped. A missing
   lower one is merged in with a copy-on-write rewrite of the list
   ([`docs/crash-recovery.md`](docs/crash-recovery.md)).

Apply batches for a key in block order all the same: a batch out of order
pays that full read.

Cold bulk: pick the **exact** geometric class from the run-group length (or emit
pages if `n ≥ 257`). One write per key. No half-empty 4 KiB.

### Head

- Key = first **16 B** of `SHA256(scriptPubKey)` (Electrum hash; wire APIs still use 32 B).
- **Main (sealed):** `scripthash.head/NN.mphf` (`BDZ3` 32 B header, packed 2-bit
  `g[m]`, occupancy bitvector `[m]`, `n` 8 B tag words, then a 24 B `SHMX` footer:
  magic `SHMX`, version `1u32` LE, and per-file SipHash-2-4 key `k0, k1` u64 LE) +
  `NN.val` (`n × 8` pack8). Pass-1 `scripthash.unsorted/multi/NN.fuse8` stays on the
  deduplicated unkeyed `lo ^ hi` mix. Packed `g` is FdOnly 4 KiB pages; occupancy is a
  read-only map of the header+`g`+occ prefix (not tags; `HEADER+g` is not
  8-aligned, so rank popcounts bytes). MPHF maps into `[0, n)`; a miss fails the
  tag check (no main `.fuse8`). Record count is immutable after seal. Existing
  keys pwrite pack8 at `i×8`. New keys are **not** punched into main.
- pack8 (LE u64): bits 63–62 mode; `00` = 1-fk `create_fk`; `01` = slab
  `off:u40 \| used:u16 \| class:u6`; `10` is refused; `11` = **extent** `last_page_off`.
  `SH_INLINE_CAP = 1`.
- Ingest OA, L0 `SHSR`, L1 ovf MPHF, and main MPHF all store **pack8**.
- Sharded **64-way** on mainnet (prefix of `scripthash[0]`). Cold load writes
  packed locators (no OA image). No `scripthash.head.oa_stub`.
- **Overflow:** one **global** ingest OA (`scripthash.ovf/ingest`, 256 slots tiny /
  **2²⁵ slots mainnet = 768 MiB** at 24 B). The file is absent until the first
  insert. Seal deletes it. Open deletes a large ingest whose sidecar is 0 and
  whose slots are empty. Load ≥ ~0.80 **seals** to L0
  `SHSR`+fuse (`scripthash.ovf/NNNNNN`, FORMAT_VER=2, rec = key16‖pack8).
  ≥8 L0 files **compact once** to L1 `scripthash.ovf/NNNNNN.mphf` (same `BDZ3` +
  tags + `SHMX` footer layout) + `.val` + `.fuse8` (the L1 `.fuse8` uses the
  same tag key as its paired `.mphf`). L1 is **never rewritten**.
  A later L0 stack of 8 **warns** (`wipe store/scripthash*` + rematerialize).
  Body offs are not copied. Do not fold ovf locators into `scripthash.body/NN`
  except via rematerialize.
- Lookup: **ingest OA → L0 SHSR newest→oldest (fuse) → L1 MPHF (fuse) →
  main MPHF+val (tags)**. The next L0 seal takes the id after
  the highest six-digit name. A key has **exactly one** home.

At ~2.5×10⁵ new unique scripts/day, first L1 is ~2.3 years after rematerialize
and the frozen-L1 warning is ~4.7 years. That is not a calendar guarantee.

| Mode | When | pack8 |
|------|------|-------|
| Empty | no creates | `0` |
| Inline | 1 create_tx_fk | mode `00`, fk |
| **Slab** | 2–256 fks | mode `01`, off/used/class |
| **Extent** | ≥257 fks (megakeys) | mode `11`, last page off |

### Body

One TableFile per main shard under `scripthash.body/NN`, plus one overflow
body `scripthash.ovf/body`. A `scripthash.body` directory without
`scripthash.ovf/body`, or the reverse, is **refused** as `Layout`: wipe
`store/scripthash*` and rematerialize.

ColdProgress `SHCOLDP1`: `next_shard` is the **lowest unsealed** main shard (holes after it
stay). The per-shard pack commit is `scripthash.head/NN.packed` next to
`.mphf`+`.val`. Pass-1 BDZ writes the MPHF and is not that mark. Overflow
compact still merges **heads only** — all ovf keys share
`scripthash.ovf/body`.

- Combined prefix: RBT1 at 0–15, SHAL v3 fields at 16–4095, **payload at 4096**.
  Small slabs pack from bump with **no** 4 KiB align. Megakey pages 4 KiB-align
  that alloc only.
- Geometric slabs class 0–7 (`16 B`–`2 KiB`; `slab_bytes(c) = 16 << c`). Payload:
  `used:u16` + ULEB128 `fk0` + ULEB128 deltas.
- Megakey **pages** (4 KiB): `ver=1` header is 8 B `ver:u8 | n_fks:u16 | LAST|page_index u40`
  then ULEB128 `fk0` + ULEB128 gaps. LAST=1 → index is **first** page; LAST=0 →
  **next**. `ver=2` last-in-extent / chain-last adds 16 B: `extent_base:u64` +
  `extent_n:u32` + reserved (stream starts at 24, max 4072 B). Last-page chunks
  use that cap; `ver=1` intermediates still fill 4088 B. Mode 11 pack8 stores **last**
  page off; that page holds `(extent_base, extent_n)`. Query span-reads `extent_n`
  pages then linked-walks a 4 KiB tail. Span pread is capped at 64 MiB; a larger
  or past-EOF `extent_n` falls back to the linked walk so disconnect/unlink can
  still rewrite the chain.
  Any other `ver` is Corrupt. Last-page
  append only. Megakeys never relocate.
- SH shard bodies and `scripthash.ovf/body` grow in **64 KiB** steps (`GrowPolicy::Align64k`).
  Class A stems keep 64–256 MiB slabs.
- Size-class freelist on SHAL. Grow relocates O(log n) times; megakeys never relocate.

### Query join

Heights, value, spentness, vouts: expand from Class A outputs (match full scripthash) + spend annotations + Class C.  
IBD may stage creates in **two Class A `txout` scans** under `scripthash.unsorted/`:
workers write `SHKSP01` spill files under `keys/NN/`
(n_multi key16s already `0`, then first-fk-sorted uleb(delta)‖key16 singles),
then one map-fold walk per shard into pack8 `scripthash.head/NN` and
`multi/NN.fuse8` (`DONE.keys` = `SHKEYS02` last_fk marker). An extract
with no valid `DONE.keys` is deleted and pass 1
restarts. A spill whose magic is not `SHKSP01` is Corrupt — wipe
`scripthash.unsorted` and rematerialize. Fuse-hit `SHPST01` post spills
under `post/NN/` (`DONE.post` = `SHPOST02` last_fk). A `post/NN` file, or a
spill whose magic is not `SHPST01`, is Corrupt. Pack folds those spills, then
rewrites 2+ into body and skips 1-fk fuse FPs.

**Decision:** inline for 1-use scripts (`SH_INLINE_CAP = 1`, ~95 % of keys); geometric slabs for
typical multi-use; page chains only for megakeys. Query expand is waved
`idx_body_pipeline` (`txout` outs) + `txid.body` page-grouped identity +
`spent.body` 8 B batch peeks on the process `RBITCOIN_IO` session (not one
serial pread per create). Megakey **extent** (`pack8` mode 11): span-read
`extent_n` pages from `extent_base` on the last page (capped at 64 MiB; larger
falls back to linked walk), then linked-walk any 4 KiB tail. Cost for busy wallets
is still dominated by
Class A + spend joins, not SH pointer chasing.

---

## Class C — chain tip

### `confirmed.body`

Dense u64 array: index = height → header_fk. Length = tip_height + 1 when non-empty.

### `strong_tx.body`

Bitset: bit `(tx_fk − 1)` set ⇒ tx is strong on the best chain.

Always **L2** (full `Vec` in process), even when `confirmed` / `header_txs_*`
fall back to fd past 256 MiB. One bit per create; confirm/reorg/Electrum
must not pread the bitset.

### Create height (RAM fence)

Create height is O(blocks): a resident
fence of `confirmed[h]` → `header_txs` `(first_fk, count)`. Point query is a
binary search over confirmed runs. Reorg holes (orphaned Class A fks between
two confirmed runs) return unconnected (`None`), not the neighbor height.

### Commit order (confirm)

1. `strong_tx` (may lead tip after kill, before the barrier)
2. Height-fence extend (RAM), then **`confirmed[]` tip advance** ← **commit**
3. `flush_class_c_tip` (Class A `sync_data`, then headers, `strong_tx`, `header_txs`, `confirmed[]` last)
4. Scripthash write-behind enqueue (after tip). Direct IBD defers SH until tip entry

`is_confirmed_strong(tx)` ⇔ strong ∧ fence contains the fk (implies height ≤ tip
and membership in `confirmed[h]` header_txs).  
On open: after tip-window revalidate, one `repair_class_c_above_tip` unstrongs bits not on the fence (complement of fence runs — not a full-bit walk).

---

## Mainnet census (this tree’s reference datadir, 2026-08-13)

A later measurement of this host’s store, on 2026-11-29 at height
**978,065**, was **762 GiB**. The table below is still the 2026-08-13
component split (about 730 GiB at height 962,298). The tip is 15,767 blocks
higher. At the August transaction size that is about 34 GiB of transaction
data, in line with the 32 GiB increase.

Tip **962,298**, **1,416,970,187** creates, mean packed **502.2 B/tx**,
~2.46 in / **2.70 out**. Exact HWM; outs ±2%; witness/in_base split ±10%.

| File | Size |
|------|------|
| `txout.body` | **~105 GiB** (estimate) |
| `seqsigwit.body` | **~486 GiB** (ins + witness; cold) |
| `spent.body` | **~21 GiB** if every page were folded |
| `create.loc` | ~3 GiB |
| `txid.body` / `tx.head` | 42.23 / 8.23 GiB |

Hot pin+annotate working set: **txout + spent + create.loc + txid + tx.head**
(~105+21+3+42+8 ≈ **180 GiB**). Reconstruct / `getrawtransaction` also needs
`seqsigwit` (~486 GiB), which pin/SH/tweaks do **not** open.

---

## Query-layer notes

- `spenders(outpoint)`: confirmed-strong only; `spenders_raw` for full annotation multimap.
- Electrum history / balance / listunspent: join thin SH rows → Class A → spends → Class C.
- Optional manual `backfill_tx_index` rebuilds segmented `tx.head` from Class A (direct MPHF; not part of tip entry). Empty occupancy uses the same path.

---

## Related docs

| Doc | Topic |
|-----|--------|
| [`docs/README.md`](docs/README.md) | Documentation map |
| [`docs/concurrency.md`](./docs/concurrency.md) | Writer ownership, IBD vs tip |
| [`docs/invariants.md`](docs/invariants.md) | Confirm stage IO / leftover union |
| [`docs/crash-recovery.md`](./docs/crash-recovery.md) | Kill safety, reorg, segmented head seal |
| [`docs/operator/storage.md`](./docs/operator/storage.md) | Schema open and store flags |
| [`docs/env-knobs.md`](./docs/env-knobs.md) | Residual `RBITCOIN_*` |
