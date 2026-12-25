Fixed

- **Saved mempool entries are rechecked asynchronously after startup under the
  current rules.** Script and consensus transaction evidence is process-local
  and no longer trusted from the sidecar: rows loaded from disk (including
  legacy schema-4 sidecars and rows admitted under other software or
  soft-fork rules) stay out of templates and never skip block-connect script
  checks until the background recheck verifies them. Invalid entries leave with
  their descendants and sigop costs are recomputed; passing entries are marked
  checked. `getmempoolinfo.loaded` stays `false` until the recheck finishes.
