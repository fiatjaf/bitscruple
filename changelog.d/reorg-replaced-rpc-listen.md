Fixed

- **Bare `--rpc-listen` overrides `rpc_listen` in the conf file.** It means
  loopback, but RPC stayed on the conf file's address, which can be wider
  (#2833).
- **A reorg that puts a block's transaction back in place of a conflicting one
  drops the replaced transaction's index rows.** They stayed until a restart and
  kept the unbroadcast count too high (#2833).
