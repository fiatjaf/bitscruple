Changed

- **`createauxblock` also returns `deposits`**, how many the block credits, and
  `bitscruple-miner` tells the pool that and the fees. Pools that only mine
  blocks worth mining skipped all of ours without it.
