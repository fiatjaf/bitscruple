Added

- **`--slot N` runs a sidechain pegged to a drivechain slot of scruple.** It is
  Bitcoin with merge-mining, deposits instead of a subsidy, and peg-outs. New
  RPC methods, `bitscruple-miner`, and the rules are in `docs/sidechain.md`.
  Without `--slot` the node only runs on regtest.
- **`rbitcoin-cli pegout SCRUPLE_ADDRESS`** makes an address that any wallet can
  pay to, and pegs out what it gets.

Changed

- **SegWit addresses start with `bs1`** (`bsrt1` on regtest).
- **Every soft fork binds from block 1.** The version-bits deployments,
  `--test-activation-height`, `--version-bits-params`, `--test bip94`, and the
  exceptions for old Bitcoin blocks are gone. `--milestone` defaults to 0.

Removed

- **testnet, testnet4, testnet5, and signet**, with `--signet-challenge` and
  `--signet-block-time`.
