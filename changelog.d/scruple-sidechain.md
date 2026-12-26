Added

- **`--slot N` runs a sidechain pegged to a drivechain slot of scruple.** It is
  Bitcoin with merge-mining, deposits instead of a subsidy, and peg-outs. New
  RPC methods, `bitscruple-miner`, and the rules are in `docs/sidechain.md`.
- **`--block-time 30s` makes a chain whose blocks come faster or slower** than
  every 10 minutes. It is another chain, so all its nodes need the same.
- **`rbitcoin-cli pegout SCRUPLE_ADDRESS`** makes an address that any wallet can
  pay to, and pegs out what it gets.

Changed

- **SegWit addresses start with `bs1`** on every chain.
- **Every soft fork binds from block 1.** The version-bits deployments,
  `--test-activation-height`, `--version-bits-params`, `--test bip94`, and the
  exceptions for old Bitcoin blocks are gone. `--milestone` defaults to 0.

Removed

- **Every network of Bitcoin, and `--network`.** The scruple node and `--slot`
  say which chain it is. With them go `--signet-challenge`,
  `--signet-block-time`, `--regtest-pow-bits`, `--regtest-block-time`,
  `--regtest-retarget-interval`, `--mock-time` and `--block-version`. The
  `network` label of `rbitcoin_build_info` is gone too.
- **`generate`, `generatetoaddress`, `generatetodescriptor`, `generateblock`,
  `setmocktime` and `mockscheduler`** are only in builds for tests.
  `getblocktemplate`, `--sv2-tp-listen` and `--esplora-block-template` don't
  work, because a header's own hash proves nothing here.
- **Bitcoin's DNS and fixed seeds, and `--no-seeds`.** Name the first peer with
  `--connect` or `--seed-node`.
- **`--trust-peer` no longer applies a block whose coinbase pays too much.**
