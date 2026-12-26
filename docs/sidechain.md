# The scruple sidechain

This fork of [rbitcoin](https://github.com/rbitcoin-org/rbitcoin) runs a Bitcoin chain whose
coins are scruple coins, 1 grain = 1 sat. They enter and leave through one of scruple's
drivechain slots, and the chain is merge-mined with scruple. Transactions, scripts, addresses,
blocks and the node's interfaces are Bitcoin's.

The scruple node that it runs next to and `--slot` say which chain it is: there is one for every slot
of every scruple network, and the node asks scruple for its network. Everything else is the same on all
of them, down to the addresses (`bs1…`).

> P2PKH and P2SH addresses (`1…`, `3…`) are the same as on Bitcoin, so nothing stops you from giving
> somebody one of the wrong chain. The same key can spend on both. There is no replay protection
> because no coin exists on both chains: this one starts empty.

## Running it

It needs a scruple node, whose RPC it reads the drivechain from:

```
rbitcoin-node --slot 1 --datadir ./datadir \
  --scruple-rpc <scruple RPC> --scruple-dir ~/scruple-data \
  --connect some.peer:8333 \
  --rpc-listen --sh-index --electrum-listen 127.0.0.1:50001
```

`--scruple-rpc` and `--scruple-dir` default to a scruple node on this computer. There are no seeds, so
`--connect` or `--seed-node` name the first peer. Ports default to Bitcoin's. The node waits for
the scruple node when it starts. If that goes away later, blocks that refer to newer scruple
blocks wait until it is back.

A datadir remembers its chain, and the node refuses to start with that of another one.

### Block time

Blocks should come every 10 minutes. `--block-time 30s` or `--block-time 2m` makes a chain with another
target, for example for tests. That is another chain, with a chain id and P2P magic of its own, so all of
its nodes need the same `--block-time`. Don't use a short one where strangers can mine: a block's time may
be two hours ahead, which is many blocks then, so false times make the next block much easier.
Fee estimates assume 10 minutes whatever the block time is.

### Wallets

|                                              |                                                       |
| ---                                          | ---                                                   |
| Electrum protocol                            | `--electrum-listen` and `--sh-index`                  |
| Esplora REST                                 | `--esplora-listen` and `--sh-index`                   |
| Bitcoin Core RPC                             | `--rpc-listen`; `--rpc-cookie-file` for `bitcoin-cli` |
| P2P and compact filters (neutrino, BitcoinJ) | **no**: these check the proof of work themselves      |

A wallet needs a definition of this network: Bitcoin's, with `bs` as the SegWit address prefix. With
Bitcoin's own definition it shows `bc1…` addresses, which this node refuses. They are the same
otherwise, so transactions and keys (xpub, WIF, PSBT, BIP44 paths) don't differ.

A wallet that verifies header proof of work or has checkpoints of Bitcoin's mainnet won't accept
this chain. Electrum's desktop wallet does both on mainnet.

The node has no wallet of its own, like upstream.

### Depositing

```
bitcoin-cli getdepositaddress <address here>
```

This works for P2TR, P2WPKH, P2SH and P2PKH addresses, not for P2WSH, which doesn't fit into
scruple's 32-byte destination. Pay to the `address` in the reply on scruple. When that is
confirmed, let miners know with `scruple drivechain announce --key <fake key>`. A deposit made with
`scruple drivechain deposit --slot <slot> --dest <dest>` can be taken back until a miner adds it.

The coins arrive as an output of a coinbase, so they can be spent after 100 blocks.

### Pegging out

```
rbitcoin-cli --datadir ./datadir pegout <scruple address>
```

This prints an address of this chain, and waits. Pay to it from any wallet, at least 5,000 sat and a
bit for the fee. Once that is confirmed, the CLI sends all of it, minus the fee, to a special
script. **What is paid to that script is burned here**, and scruple pays the same amount to the
scruple address once its miners have voted for it, which takes months on scruple's mainnet.

The key of the address is in `<datadir>/pegouts/<address>.json` before the address is shown. If the
CLI was stopped, or more was paid to the address later, `rbitcoin-cli pegout` without an address
goes on with everything that is saved there. **Don't delete these files while anything is on its way
to their addresses.**

Software that makes its own transactions doesn't need the CLI. `getpegoutscript <scruple address>`
returns the `script` for an output whose value is what gets pegged out.

Somebody has to propose the bundle of peg-outs on scruple: `getpeginfo` shows the current one.
`scruple drivechain propose --slot <slot> --pay <receiver>:<amount> …`, with the receivers in it.
Miners of this chain vote for that bundle by themselves.

### Mining

`bitscruple-miner` mines for a node, and votes on scruple for the peg-outs that this chain wants:

```
bitscruple-miner --address <gets the fees> --rpc-token-file datadir/rpc.token \
  --pool https://pool.example --pool-token-file token
```

With `--pool`, a scruple pool that speaks
`scruple-mm-hook-v1` does the work. It may skip the blocks that neither pay fees nor credit
deposits, and then the chain only grows when there is something to do. Without `--pool`, one thread of this
computer does, which is enough for a devnet. `bitscruple-miner --help` has the rest.

Other mining software can use `createauxblock <address>` and `submitauxblock <block_hash> <proof>`.
`getblocktemplate` and `generate*` return an error: a header's own hash proves nothing here. SV2 is
off for the same reason.

## Consensus rules

Everything is as in Bitcoin with all soft forks up to taproot. They are part of the rules from block 1:
nothing activates later, and there is nothing to signal for. The exceptions:

- **Genesis** is Bitcoin's genesis block, because wallets tell networks apart by its hash. The P2P
  magic is specific to the scruple network, slot and block time.
- **Proof of work** is a scruple `AuxProof` that commits to the block hash, for the chain id
  `blake3("bitscruple-chain-id-v1", "<scruple network>/<slot>")` in scruple's domain-separated form. With another
  block time than 10 minutes, its seconds follow, like `"devnet/1/30s"`. The
  RandomX hash has to meet `nBits`. The proof isn't part of the block. In P2P messages, each header
  in `headers` is followed by the length and bytes of its proof instead of the transaction count,
  and a `cmpctblock` or `block` by those of its own. A proof has at most 1,900 bytes.
- **Difficulty** changes at every block: `target *= 2^((t - b) / 36b)`, where `b` is the block time, 600 seconds unless
  `--block-time` says otherwise, and `t` the time between the block's parent and grandparent. The initial and the easiest target are scruple's.
- **Reference to scruple:** after BIP34's height push, the coinbase script has a 36-byte push of a scruple
  block's height (little endian) and hash. The block must be in scruple's best chain, and not be below the
  one that the parent refers to.
- **Deposits:** there is no subsidy. The coinbase's first outputs are exactly the deposits into our
  slot in the scruple blocks after the parent's reference, up to and including the block's own, in order.
  The other outputs can add up to at most the fees.
- **Destination of a deposit:** a P2TR output key, unless it starts with `bitscruple\0`. Then the next byte
  is 0 for P2WPKH, 1 for P2PKH or 2 for P2SH, and the last 20 are the hash.
- **Peg-outs:** the output script is exactly `OP_RETURN` and one push of 40 bytes: `scruple`, then the version
  byte and the 32-byte hash of a scruple address. The version has to be one that scruple supports, the
  amount at least 5,000 sat, and it can't be in a coinbase. Any other `OP_RETURN` output is Bitcoin's.

### Not consensus

- A miner refers to the scruple block 2 below the tip, so that short scruple reorgs change nothing.
- If a scruple reorg takes back a referenced block, nodes disconnect our blocks from there on. They
  reconnect them if scruple comes back to it.
- The bundle of peg-outs: when there is none, the first block that finds any pending makes one of the
  oldest that fit (13 different receivers). It stays the same until scruple pays it.

## Where things are

|                                                      |                                                |
| ---                                                  | ---                                            |
| Rules that need only the block                       | `crates/rbitcoin-consensus/src/sidechain.rs`   |
| Following scruple, proofs, deposits, peg-outs, miner | `crates/rbitcoin-scruple/`                     |
| Proofs in P2P messages                               | `crates/rbitcoin-net/src/codec.rs`             |
| The `pegout` command                                 | `crates/rbitcoin-cli/src/pegout.rs`            |
| RPC methods                                          | `crates/rbitcoin-rpc/src/methods/sidechain.rs` |
| Database: proofs, scruple's blocks                   | `<datadir>/sidechain.redb`                     |
| End-to-end test on a devnet                          | `integration_tests/devnet.py`                  |

`rbitcoin-scruple` depends on the `scruple` crate at `../scruple`.
