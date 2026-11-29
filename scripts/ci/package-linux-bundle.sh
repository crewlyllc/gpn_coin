#!/usr/bin/env bash
# Stage + tar the Linux release bundle (layout=bundle).
# Used by .github/workflows/release-linux-selfhosted.yml and manually:
#
#   CT_NODE=... CT_AGENT=... scripts/ci/package-linux-bundle.sh /tmp/gpn-linux.tar.gz
#
# Layout (unchanged from the original release-unix.yml packaging):
#   gpn-node                the chain node/miner
#   gpn_*                   the agent binaries at the bundle root
#   install.sh, uninstall.sh, scripts/gpn-autostart.sh
#   install.ps1, install.cmd, uninstall.ps1  (same set as the Windows zip, so
#                                          README-FIRST-RUN.txt is true for
#                                          both packages)
#   scripts/install-ollama.sh, scripts/install-ollama-amd.sh
#   gpn-node.example.toml, README-FIRST-RUN.txt
#   gpn_*.py runtime helpers (provenance verify, audio/image helpers) - see
#   step 3b; the scheduler resolves them BESIDE THE BINARY, so a bundle without
#   them answers 503 "not installed" to every /v1/provenance/* request (row 302,
#   found 2026-11-29: 0.3.82 through 0.3.86 shipped zero .py helpers).
#
# The installers are what make a downloaded node survive a reboot: the tarball
# alone is just binaries with no unit, so nothing ever starts again.
#
# Differences from the old glob: only bins that gpn-agent/Cargo.toml actually
# declares are copied (the old `gpn_*` glob also swept in rustc *.d dep-info
# files and stale binaries left in target/release from removed bin targets).
set -euo pipefail

OUT=${1:-gpn-linux.tar.gz}
REPO_ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)
CT_NODE=${CT_NODE:-$REPO_ROOT/gpn-node/target}
CT_AGENT=${CT_AGENT:-$REPO_ROOT/gpn-agent/target}
CANON_SHA=${CANON_SHA:-76f37b23a33e8ba3ada91849e69b66836590673f14ea009ef6d914eb0d16fa97}
cd "$REPO_ROOT"

# 1. canonical genesis runtime WASM must be byte-identical (the runtime build
#    script embeds it; a build that regenerates it changes the chain).
got=$(sha256sum gpn-node/runtime/gpn_runtime.compact.compressed.wasm | cut -d' ' -f1)
[ "$got" = "$CANON_SHA" ] || { echo "ERROR: canonical runtime WASM is $got, expected $CANON_SHA" >&2; exit 1; }

# 2. the exact set of agent bins to ship, from the manifest (not a glob)
bins=$(cargo metadata --no-deps --format-version 1 --manifest-path gpn-agent/Cargo.toml \
  | python3 -c 'import json,sys
d=json.load(sys.stdin)
print("\n".join(sorted({t["name"] for p in d["packages"] for t in p["targets"]
                       if "bin" in t["kind"] and t["name"].startswith("gpn_")})))')

stage=$(mktemp -d "${TMPDIR:-/tmp}/gpn-linux-stage.XXXXXX")
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/scripts"
n=0
for b in $bins; do
  [ -f "$CT_AGENT/release/$b" ] || { echo "ERROR: missing binary $CT_AGENT/release/$b" >&2; exit 1; }
  cp "$CT_AGENT/release/$b" "$stage/"
  n=$((n+1))
done
[ "$n" -ge 50 ] || { echo "ERROR: only $n agent binaries staged" >&2; exit 1; }
cp "$CT_NODE/release/gpn-node" "$stage/"
cp scripts/install-ollama.sh scripts/install-ollama-amd.sh "$stage/scripts/"
cp scripts/gpn-autostart.sh "$stage/scripts/"
# Row 294: the second-miner wrapper the supervisor looks for beside the binary
# (`secondary::resolve_miner`). Without it the panel can be configured and the
# card still never mines - the exact "mechanism with no caller" failure.
cp scripts/second-miner-lolminer.sh "$stage/scripts/"
cp install.sh uninstall.sh install.ps1 install.cmd uninstall.ps1 "$stage/"
cp gpn-node.example.toml README-FIRST-RUN.txt "$stage/"
# Row 315: the dated pool measurement the dashboard reads beside the binary.
# Without it the dashboard falls back to the compiled-in snapshot and says so
# (still honest, but no longer refreshable without a rebuild).
cp docs/pools.json "$stage/pools.json"

# 3b. the Python helpers the shipped binaries exec at runtime. The list is
#     derived from the source, not hand-kept: every helper named in a `"gpn_*.py"`
#     literal under gpn-agent/src is a file the binary will look for beside
#     itself. A missing one is a shipped feature that answers 503 forever.
helpers=$(grep -rhoE '"gpn_[a-z0-9_]+\.py"' gpn-agent/src | tr -d '"' | sort -u)
[ -n "$helpers" ] || { echo "ERROR: no .py helper literals found in gpn-agent/src" >&2; exit 1; }
for h in $helpers; do
  [ -f "gpn-agent/$h" ] || { echo "ERROR: gpn-agent/src names $h but gpn-agent/$h does not exist" >&2; exit 1; }
  cp "gpn-agent/$h" "$stage/"
  chmod +x "$stage/$h"
done
echo "bundled helpers: $(echo $helpers | tr '\n' ' ')"
chmod +x "$stage"/gpn_* "$stage/scripts/"*.sh "$stage/install.sh" "$stage/uninstall.sh"

for f in gpn-node gpn_node gpn_update gpn_llm_provider gpn_finetune_provider gpn_attest gpn_wallet \
         install.sh uninstall.sh install.ps1 install.cmd uninstall.ps1 \
         scripts/gpn-autostart.sh \
         scripts/install-ollama.sh scripts/install-ollama-amd.sh \
         scripts/second-miner-lolminer.sh \
         gpn-node.example.toml README-FIRST-RUN.txt pools.json; do
  [ -s "$stage/$f" ] || { echo "ERROR: bundle is missing required file: $f" >&2; exit 1; }
done
# the provenance verifier is the one helper a stranger can test without a GPU
[ -s "$stage/gpn_provenance.py" ] || { echo "ERROR: bundle is missing gpn_provenance.py" >&2; exit 1; }

rm -f "$OUT"
tar -czf "$OUT" -C "$stage" .
echo "package contents ($n agent bins):"
find "$stage" -type f | sed "s|$stage/|  |" | sort
echo "asset: $OUT size=$(stat -c%s "$OUT") sha256=$(sha256sum "$OUT" | cut -d' ' -f1)"
