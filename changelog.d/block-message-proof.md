Changed

- **A `block` P2P message on a sidechain carries the block's merge-mining proof.**
  The proof's length and bytes follow the block, as they already do after each
  header in `headers` and after a `cmpctblock`. `decode_cmd_payload` offers the
  proof to the sidechain rules. `MAX_PROTOCOL_MESSAGE_LENGTH` grows by the
  largest proof (3-byte length prefix plus `MAX_PROOF_BYTES`) so a
  maximum-size block still fits.
