# Labs and constrained hosts

## 16 GiB RAM / sluggish disk (mainnet)

The ordinary command, the milestone rule, and when to attach a wallet are
[`mainnet.md`](mainnet.md). Full-validation IBD can be disk-bound and make a
shared desktop disk sluggish.
Prefer a dedicated volume. The example below lowers the mempool weight budget;
`--mempool-size-mb` is **not** a hard process-RAM limit.

Script validation uses the in-process `rbtc-scripts-*` worker pool, initialized
from `std::thread::available_parallelism()` (fallback: 4). There is no node
worker-count option, and `RAYON_NUM_THREADS` does not configure this pool.

```bash
# The omitted --milestone checks every script.
# Use --milestone 0 for full historical script validation.
nice -n 10 ionice -c 3 ./target/release/rbitcoin-node \
  --datadir /mnt/dedicated/datadir-mainnet \
  --network mainnet \
  --max-outbound 12 \
  --mempool-size-mb 200 \
  --log-level info
```

Hash-head in-place rehash is gone. An undersized leftover `header.head` may
be rewritten once at open via `header.head.grow` then rename
(`store: header.head open-grow`). An empty target-sized `header.head` with a
non-empty `header.body` is refused (wipe those files and reindex).

## Slow / constrained uplink (IBD)

`--max-outbound` / `max_outbound` is the IBD download peer count (default **16**).
IBD `target_peers` is that value clamped to **8..=32**, so `--max-outbound 4`
still dials 8 catch-up peers. Concurrent block getdata is about `N × 64`
(`IbdConfig::per_peer` is code-only 64; a 16 MiB payload cap stops one
peer holding 64 large bodies; the 1024-hash window still bounds the total;
there is no `--maxblocksperpeer`).

On a typical home uplink use **8**. That is also the floor on a tight link:
more peers will not raise a saturated wire and can make `relative-slow` peel a
mixed pack. A quiet `relative-slow` log on a uniformly slow line is intended
(cluster gate). `--connect` limits catch-up to the peers it names, so use it
only for peers that are fast enough alone. While `hole=` is
open, densify issues no new far getdata and tip+1 races the peers that will
drain first — that is recovery on a slow line, not a reason to raise outbound.

## Consensus notes (historical mainnet)

Full validation has fixed several pre-soft-fork script edges:

| Height / class | Issue |
|----------------|--------|
| High-S ECDSA | normalize before verify (never consensus-fail) |
| Hashtype 0 | raw byte, not `from_consensus` → ALL |
| Lax DER pre-BIP66 | always `from_der_lax`; BIP66 is encoding check |
| High-bit S, `from_der`≠lax | never prefer strict-first |
| CODESEPARATOR in scriptSig | full EvalScript(scriptSig) for bare |
| Pre-BIP16 P2SH shape | bare HASH160/EQUAL; P2SH binds from block 1 here, without Core's BIP16Exception |

In-memory **confirm reject blacklist** clears only on process restart after a binary fix.
