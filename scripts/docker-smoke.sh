#!/usr/bin/env bash
# Run contract for the operator image (needs docker). Text
# contract: ./scripts/dockerfile.test.sh. release.yml runs this per arch on
# a native runner before anything is pushed.
#
# Usage: ./scripts/docker-smoke.sh IMAGE SHA256SUMS
#
# SHA256SUMS is the staged file for that arch. Checks:
#   - node and cli in the image hash to SHA256SUMS
#   - node --version is this tree's workspace version
#   - the node waits for its scruple node (there is none here)
#   - SIGTERM gives exit 0 inside the stop timeout
set -euo pipefail

if [[ $# -ne 2 ]]; then
  echo "usage: $0 IMAGE SHA256SUMS" >&2
  exit 2
fi

IMAGE="$1"
[[ -s "$2" ]] || { echo "error: missing $2" >&2; exit 1; }
SUMS="$(cd "$(dirname "$2")" && pwd)/$(basename "$2")"
HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/.." && pwd)"
# shellcheck source=release-lib.sh
source "$HERE/release-lib.sh"
cd "$ROOT"

WANT_VER="$(release_cargo_workspace_version)"

NAME="rbitcoin-smoke-$$"
VOL="rbitcoin-smoke-$$"
WORK="$(mktemp -d "${TMPDIR:-/tmp}/rbitcoin-docker-smoke.XXXXXX")"
# -v: the image declares VOLUME /data, so docker create gives the copy
# container an anonymous volume that plain rm would leave behind.
cleanup() {
  docker rm -f -v "$NAME" "$NAME-cp" >/dev/null 2>&1 || true
  docker volume rm -f "$VOL" >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT

fail() {
  echo "docker-smoke: FAIL $*" >&2
  if docker inspect "$NAME" >/dev/null 2>&1; then
    echo "--- container log (tail) ---" >&2
    docker logs "$NAME" 2>&1 | tail -n 40 >&2
  fi
  exit 1
}
step() { echo "docker-smoke: $*"; }

step "binaries match $SUMS"
docker create --name "$NAME-cp" "$IMAGE" >/dev/null
for b in rbitcoin-node rbitcoin-cli; do
  docker cp -q "$NAME-cp:/usr/local/bin/$b" "$WORK/$b"
done
docker rm -v "$NAME-cp" >/dev/null
(cd "$WORK" && sha256sum -c --quiet "$SUMS") || fail "image binaries differ from $SUMS"

step "version $WANT_VER"
got="$(docker run --rm "$IMAGE" --version 2>&1)"
[[ "$got" == "rbitcoin-node $WANT_VER" ]] || fail "node --version: $got"
got="$(docker run --rm --entrypoint /usr/local/bin/rbitcoin-cli "$IMAGE" --version 2>&1)"
[[ "$got" == "rbitcoin-cli $WANT_VER" ]] || fail "cli --version: $got"

step "start on a fresh volume, without a scruple node"
docker run -d --name "$NAME" -v "$VOL:/data" "$IMAGE" --slot 1 >/dev/null
sleep 5
[[ "$(docker inspect -f '{{.State.Running}}' "$NAME")" == true ]] || fail "node exited instead of waiting for scruple"

step "SIGTERM stop"
docker stop -t 300 "$NAME" >/dev/null
code="$(docker inspect -f '{{.State.ExitCode}}' "$NAME")"
[[ "$code" == 0 ]] || fail "exit code $code after SIGTERM"

step "ok $IMAGE"
