#!/usr/bin/env bash
# Regtest acceptance of the pool (W4): downloads zecnerod as on ender
# (downloads.zecnero.org/mainnet-v1.0.0), checks the release signature and
# hashes, then runs tests/pool_regtest.rs: zecnerod on Regtest, the bridge
# binary with [pool] enabled, three miners, one block paying all of them,
# the statistics API checked against the chain.
#
#   scripts/regtest.sh            # download (cached), verify, run
#   ZECNEROD=/path/zecnerod scripts/regtest.sh   # use a binary you have
#   POOL_REGTEST_HOLD_SECS=120 scripts/regtest.sh # keep node and bridge up after
#                                 # the test, to look at web/pool/ against the API
#
# Nothing goes to the network but the downloads: the node runs on Regtest,
# on loopback ports the OS picks. Every process it starts is stopped at the
# end, also on Ctrl-C. Logs stay in the run directory it prints.
set -euo pipefail

RELEASE_URL="https://downloads.zecnero.org/mainnet-v1.0.0"
KEY_URL="https://zecnero.org/zecnero.asc"
KEY_FPR="FFFC8AC02BF7B4B450B43B1F653209A344E75767"
CACHE="${ZECNERO_CACHE:-$HOME/.cache/zecnero-pool-regtest}"
REPO="$(cd "$(dirname "$0")/.." && pwd)"
export PATH="$HOME/.cargo/bin:$PATH"

say() { printf '== %s\n' "$*" >&2; }

fetch_zecnerod() {
    mkdir -p "$CACHE"
    local gnupg; gnupg="$(mktemp -d)"
    # shellcheck disable=SC2064
    trap "rm -rf '$gnupg'" RETURN
    cd "$CACHE"
    for f in SHA256SUMS SHA256SUMS.asc BUILD-INFO.txt zecnerod-linux-x86_64.tar.xz; do
        [ -s "$f" ] || { say "download $f"; curl -fsS --retry 3 -o "$f.part" "$RELEASE_URL/$f" && mv "$f.part" "$f"; }
    done
    [ -s zecnero.asc ] || { say "download release key"; curl -fsS --retry 3 -o zecnero.asc.part "$KEY_URL" && mv zecnero.asc.part zecnero.asc; }

    # The key must be the release key named in the server notes.
    GNUPGHOME="$gnupg" gpg --batch --quiet --import zecnero.asc 2>/dev/null
    local fpr
    fpr="$(GNUPGHOME="$gnupg" gpg --batch --with-colons --fingerprint | awk -F: '/^fpr:/ {print $10; exit}')"
    [ "$fpr" = "$KEY_FPR" ] || { say "release key has fingerprint $fpr, expected $KEY_FPR"; exit 1; }
    GNUPGHOME="$gnupg" gpg --batch --export "$KEY_FPR" > "$gnupg/release.gpg"
    gpgv --keyring "$gnupg/release.gpg" SHA256SUMS.asc SHA256SUMS 2>/dev/null \
        || { say "SHA256SUMS: bad signature"; exit 1; }
    say "SHA256SUMS signed by $KEY_FPR"

    grep -E '  (zecnerod-linux-x86_64\.tar\.xz|BUILD-INFO\.txt)$' SHA256SUMS | sha256sum -c --quiet \
        || { say "archive hash does not match SHA256SUMS"; exit 1; }

    rm -rf bin && mkdir bin && tar -xJf zecnerod-linux-x86_64.tar.xz -C bin
    local want got
    want="$(awk '$1 == "zecnerod" && length($2) == 64 {print $2; exit}' BUILD-INFO.txt)"
    got="$(sha256sum bin/zecnerod | cut -d' ' -f1)"
    [ -n "$want" ] && [ "$want" = "$got" ] || { say "zecnerod hash $got, BUILD-INFO.txt says $want"; exit 1; }
    say "zecnerod $(bin/zecnerod --version 2>/dev/null | head -1) verified ($got)"
    echo "$CACHE/bin/zecnerod"
}

if [ -z "${ZECNEROD:-}" ]; then
    ZECNEROD="$(fetch_zecnerod)"
fi
export ZECNEROD

RUN_DIR="$(mktemp -d "${TMPDIR:-/tmp}/zecnero-pool-regtest.XXXXXX")"
export POOL_REGTEST_DIR="$RUN_DIR"
cleanup() {
    # The test kills its node and bridge itself; this is for Ctrl-C and panics.
    pkill -f -- "$RUN_DIR/" 2>/dev/null || true
    rm -rf "$RUN_DIR/state"
}
trap cleanup EXIT INT TERM

say "run directory $RUN_DIR"
cd "$REPO"
# Build first, so that the test log is not full of compiler warnings; on a
# build error, build again to show it.
{ cargo build --release --quiet && cargo test --release --quiet --test pool_regtest --no-run; } 2>/dev/null \
    || cargo test --release --test pool_regtest --no-run
set +e
cargo test --release --quiet --test pool_regtest -- --ignored --nocapture 2>&1 | tee "$RUN_DIR/test.log"
status=${PIPESTATUS[0]}
set -e

echo
grep '^RESULT' "$RUN_DIR/test.log" | sed 's/^RESULT //' || true
if [ "$status" -eq 0 ]; then
    say "regtest acceptance passed; logs in $RUN_DIR"
else
    say "regtest acceptance FAILED (exit $status); logs in $RUN_DIR"
fi
exit "$status"
