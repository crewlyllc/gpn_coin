#!/usr/bin/env bash
# test-release-cut.sh — scenario tests for scripts/release-cut.sh.
#
# Runs the real script against a fake GitHub API (fake-github-api.py) and a
# throwaway git repo with a local bare remote, so nothing touches GitHub, the
# production key, or the real 300 MB bundles.
#
#   scripts/tests/test-release-cut.sh            # all scenarios
#   scripts/tests/test-release-cut.sh t3 t5      # selected scenarios
#
# Every scenario builds a fresh temp root: repo + state + server + keys.
set -uo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$HERE/../.." && pwd)"
SERVER="$HERE/fake-github-api.py"
PY="${PYTHON:-/usr/bin/python3}"
[ -x "$PY" ] || PY="$(command -v python3)"

PASS=0
FAIL=0
CURRENT=""
FAILED=()

note() { printf '   %s\n' "$*"; }
ok()   { PASS=$((PASS+1)); printf '   \033[32mok\033[0m %s\n' "$*"; }
bad()  { printf '   \033[31mFAIL\033[0m %s\n' "$*"; FAIL=$((FAIL+1)); FAILED+=("$CURRENT: $*"); }
check() { if eval "$1"; then ok "$2"; else bad "$2"; fi; }

# ─────────────────────────────────────────────────────────── fixtures ──────
make_bundle() { # file version [sha]
  "$PY" - "$1" "$2" "${3:-abcdef1}" <<'PY'
import sys, tarfile, zipfile, io, os
path, ver, sha = sys.argv[1], sys.argv[2], sys.argv[3]
stamp = f"gpn-build-v1 version={ver} sha={sha} spec=41\n".encode()
# A bundle that passes the item-#193 content gate: the marker strings the
# fork-choice work compiles in, plus the `gpn-node/<version>` User-Agent stamp.
markers = (b"fork-choice gpn-forked deep-fork work ours= gpncs/2 "
           + f"gpn-node/{ver} ".encode())
payload = stamp + b"fake node bytes " + markers + os.urandom(24)
if path.endswith(".zip"):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_STORED) as z:
        z.writestr("gpn_node.exe", stamp)
        z.writestr("gpn-node.exe", payload)
    z.close()
    with zipfile.ZipFile(path, "a", zipfile.ZIP_STORED) as z:
        z.writestr("README.txt", payload)
else:
    with tarfile.open(path, "w:gz") as t:
        for name, data in (("gpn_node", stamp), ("gpn-node", payload),
                           ("README.txt", payload)):
            ti = tarfile.TarInfo(name)
            ti.size = len(data)
            t.addfile(ti, io.BytesIO(data))
PY
}

make_wrongtree_bundle() { # file version — right version, no feature code
  "$PY" - "$1" "$2" <<'PY'
import sys, tarfile, zipfile, io, os
path, ver = sys.argv[1], sys.argv[2]
stamp = f"gpn-build-v1 version={ver} sha=abcdef1 spec=41\n".encode()
payload = stamp + b"fake node bytes " + f"gpn-node/{ver} ".encode() + os.urandom(24)
if path.endswith(".zip"):
    with zipfile.ZipFile(path, "w", zipfile.ZIP_STORED) as z:
        z.writestr("gpn_node.exe", stamp)
        z.writestr("gpn-node.exe", payload)
else:
    with tarfile.open(path, "w:gz") as t:
        for name, data in (("gpn_node", stamp), ("gpn-node", payload)):
            ti = tarfile.TarInfo(name)
            ti.size = len(data)
            t.addfile(ti, io.BytesIO(data))
PY
}

write_manifest() { # path version file_linux file_win mirror_base
  "$PY" - "$@" <<'PY'
import hashlib, json, sys
from pathlib import Path
path, ver, fl, fw, base = sys.argv[1:6]
def a(osname, tag, name, f):
    p = Path(f)
    return {"os": osname, "arch": "x86_64",
            "url": f"{base}/{tag}/{name}",
            "sha256": hashlib.sha256(p.read_bytes()).hexdigest(),
            "size": p.stat().st_size, "layout": "bundle"}
man = {"version": ver, "min_version": "0.1.0",
       "published_at": "2026-10-30T00:00:00Z",
       "assets": [a("linux", "linux-latest", "gpn-linux.tar.gz", fl),
                  a("windows", "windows-latest", "gpn-windows.zip", fw)]}
Path(path).write_text(json.dumps(man, indent=2) + "\n")
PY
}

setup() { # published_version built_version [--no-published]
  T="$(mktemp -d "${TMPDIR:-/tmp}/release-cut-test.XXXXXX")"
  R="$T/repo"
  mkdir -p "$T/state" "$R/website" "$R/scripts"
  mkdir -p "$R/.github/workflows"
  cp "$REPO_ROOT/.github/workflows/ci.yml" "$R/.github/workflows/ci.yml"
  cp "$REPO_ROOT/scripts/release-cut.sh" "$REPO_ROOT/scripts/release-lock.sh" \
     "$REPO_ROOT/scripts/gen-release-manifest.py" \
     "$REPO_ROOT/scripts/commit-paths.sh" "$REPO_ROOT/scripts/verify-release-artifact.py" \
     "$R/scripts/"
  chmod +x "$R/scripts/"*
  PUB_VER="$1"; BUILT_VER="$2"; NO_PUB="${3:-}"

  make_bundle "$T/old-linux.tar.gz" "$PUB_VER"
  make_bundle "$T/old-windows.zip" "$PUB_VER"
  make_bundle "$T/gpn-linux.tar.gz" "$BUILT_VER"
  make_bundle "$T/gpn-windows.zip" "$BUILT_VER"
  # The cut mirrors the provenance bundle alongside the zip (2026-11-20) and the
  # linux tarball too (2026-11-27, row 299): a source release without one is
  # refused. The fixture must carry both.
  printf 'fake provenance bundle for %s\n' "$BUILT_VER" > "$T/src-windows.zip.bundle"
  printf 'fake provenance bundle for %s\n' "$BUILT_VER" > "$T/src-linux.tar.gz.bundle"
  cp "$T/gpn-linux.tar.gz" "$T/src-linux.tar.gz"
  cp "$T/gpn-windows.zip" "$T/src-windows.zip"

  # throwaway signing key (never the production key)
  "$PY" - "$T/key.txt" "$T/pub.txt" <<'PY'
import sys, pathlib, nacl.signing
sk = nacl.signing.SigningKey.generate()
p = pathlib.Path(sys.argv[1])
p.write_text("# test key\n" + sk.encode().hex() + "\n"); p.chmod(0o600)
pathlib.Path(sys.argv[2]).write_text(sk.verify_key.encode().hex())
PY
  echo "test-src-token-not-a-real-credential" > "$T/src.pat"
  echo "test-dst-token-not-a-real-credential" > "$T/dst.pat"

  "$PY" - "$T" <<'PY'
import json, sys, pathlib
T = pathlib.Path(sys.argv[1])
state = {
  "source": {"linux-latest": [{"name": "gpn-linux.tar.gz", "file": str(T/"src-linux.tar.gz")},
                                 {"name": "gpn-linux.tar.gz.bundle", "file": str(T/"src-linux.tar.gz.bundle")}],
             "windows-latest": [{"name": "gpn-windows.zip", "file": str(T/"src-windows.zip")},
                                {"name": "gpn-windows.zip.bundle", "file": str(T/"src-windows.zip.bundle")}]},
  "mirror": {"linux-latest": [{"name": "gpn-linux.tar.gz", "file": str(T/"old-linux.tar.gz")}],
             "windows-latest": [{"name": "gpn-windows.zip", "file": str(T/"old-windows.zip")}]},
  "site_path": str(T/"repo/website/releases.json"),
  "fail_upload": False,
}
(T/"state/state.json").write_text(json.dumps(state, indent=2))
(T/"state/actions.log").write_text("")
PY

  # A released manifest describes the OLD assets. When the published version
  # equals the built one, the published manifest is by definition over the very
  # same bytes — that is the "nothing left to do" state.
  local man_linux="$T/old-linux.tar.gz" man_win="$T/old-windows.zip"
  if [ "$PUB_VER" = "$BUILT_VER" ]; then
    man_linux="$T/src-linux.tar.gz"; man_win="$T/src-windows.zip"
  fi
  if [ "$NO_PUB" = "--no-published" ]; then
    rm -f "$R/website/releases.json"
  else
    write_manifest "$R/website/releases.json" "$PUB_VER" "$man_linux" \
      "$man_win" "http://x/download/mirror/gpn"
  fi

  git -C "$R" init -q -b main
  git -C "$R" config user.email test@example.com
  git -C "$R" config user.name "release-cut test"
  git -C "$R" add -A
  git -C "$R" commit -qm "initial"
  git init -q --bare "$T/remote.git"
  git -C "$R" remote add origin "$T/remote.git"
  git -C "$R" push -q origin main

  "$PY" "$SERVER" "$T/state" "$T/port" &
  SRV_PID=$!
  for _ in $(seq 1 100); do [ -s "$T/port" ] && break; sleep 0.05; done
  PORT="$(cat "$T/port")"
  BASE="http://127.0.0.1:$PORT"

  export GPN_GH_API="$BASE" GPN_GH_UPLOAD="$BASE" \
         GPN_SOURCE_REPO="src/gpn" GPN_MIRROR_REPO="mirror/gpn" \
         GPN_RELEASES_URL="$BASE/site/releases.json" \
         GPN_CANARY_URL="$BASE/site/canary.json" \
         GPN_RELEASE_DOWNLOAD_BASE="$BASE/download/mirror/gpn" \
         GPN_RELEASE_KEY="$T/key.txt" GPN_VERIFY_KEY="$(cat "$T/pub.txt")" \
         GPN_GPN_PAT_FILE="$T/src.pat" GPN_CREWLYLLC_PAT_FILE="$T/dst.pat" \
         GPN_POLL_INTERVAL=1 GPN_WORK_DIR="$T/work"
  # Isolate $HOME: release-cut and release-lock.sh both keep their lock files
  # under it, and a real ~/.gpn/release-in-flight would poison every scenario.
  mkdir -p "$T/home/.gpn"
  export TEST_HOME="$T/home"
  # keep the CI gate off the real credential store while $HOME is isolated
  export GPN_GH_TOKEN_FILE="$T/src.pat"
  git -C "$R" config --global --get user.email >/dev/null 2>&1 || true
}

teardown() {
  [ -n "${SRV_PID:-}" ] && kill "$SRV_PID" 2>/dev/null
  wait "$SRV_PID" 2>/dev/null
  SRV_PID=""
  [ -n "${T:-}" ] && rm -rf "$T"
  T=""
}

cut() { # args -> runs the script in the temp repo; output in $OUT, status $RC
  OUT="$(cd "$R" && HOME="$TEST_HOME" ./scripts/release-cut.sh "$@" 2>&1)"
  RC=$?
  [ -n "${VERBOSE:-}" ] && printf '%s\n' "$OUT" | sed 's/^/   | /'
  return 0
}

set_state() { # python expression mutating state dict `d`
  "$PY" - "$T/state/state.json" "$1" <<'PY'
import json, sys
p, expr = sys.argv[1], sys.argv[2]
d = json.load(open(p))
exec(expr, {"d": d, "p": p})
json.dump(d, open(p, "w"), indent=2)
PY
}

commits() { git -C "$R" rev-list --count HEAD; }
uploads() { grep -c '^UPLOAD' "$T/state/actions.log" 2>/dev/null || true; }
actions() { cat "$T/state/actions.log"; }

# ─────────────────────────────────────────────────────────── scenarios ─────
t1_nothing_to_do() {
  CURRENT="t1 nothing-to-do"
  setup 0.3.4 0.3.4
  local before; before="$(commits)"
  cut --dry-run
  check '[ "$RC" = 0 ]' "exit 0"
  check 'grep -q "already released 0.3.4" <<< "$OUT"' "prints 'already released 0.3.4'"
  check '[ "$(commits)" = "$before" ]' "no commit created"
  check '[ -z "$(actions)" ]' "no API writes at all"
  check '! grep -q REFUSED <<< "$OUT"' "no refusal"
  teardown
}

t2_detection_and_dry_run() {
  CURRENT="t2 detection + dry-run"
  setup 0.3.4 0.3.5
  local before manifest_before; before="$(commits)"
  manifest_before="$(cat "$R/website/releases.json")"
  cut --dry-run
  check '[ "$RC" = 0 ]' "exit 0"
  check 'grep -q "version 0.3.5 inferred from the linux bundle" <<< "$OUT"' "infers 0.3.5 from the bundle stamp"
  # the stamp carries the SHORT sha; it must be resolved before the runs query
  # (a short sha in `head_sha=` returns zero runs — the 2026-11-03 stall)
  check 'grep -q "commit abcdef1 resolves to abcdef1" <<< "$OUT"' "resolves the short stamp sha"
  check 'grep -q "CI green for abcdef1" <<< "$OUT"' "accepts the resolved commit's green CI"
  check 'grep -q "would replace published 0.3.4" <<< "$OUT"' "knows it supersedes 0.3.4"
  check 'grep -q "dry run complete" <<< "$OUT"' "ends as a dry run"
  check '[ "$(commits)" = "$before" ]' "no commit created"
  check '[ "$(cat "$R/website/releases.json")" = "$manifest_before" ]' "releases.json untouched"
  check '[ -z "$(actions)" ]' "no uploads / renames / deletes"
  check '[ "$(git -C "$R" status --porcelain)" = "" ]' "working tree clean"
  # the manifest it would publish is signed and self-verified
  check 'grep -q "OK: 0.3.5" <<< "$OUT"' "signed manifest verifies against the expected key"
  teardown
}

t2b_lock_messages() {
  CURRENT="t2b lock messages"
  setup 0.3.4 0.3.5
  # (1) dry run with the tool present: must NOT claim the tool is missing
  cut --dry-run
  check '[ "$RC" = 0 ]' "dry run exits 0"
  check '! grep -q "missing or not executable" <<< "$OUT"' "dry run does not claim the lock tool is missing"
  check 'grep -q "repo lock not taken: --dry-run" <<< "$OUT"' "dry run says the lock is skipped by design"

  # (2) tool genuinely missing: the warning is true and names the path
  rm -f "$R/scripts/release-lock.sh"
  cut --dry-run
  check 'grep -q "missing or not executable" <<< "$OUT"' "missing tool still warns (that line is true)"
  cp "$REPO_ROOT/scripts/release-lock.sh" "$R/scripts/" && chmod +x "$R/scripts/release-lock.sh"

  # (3) lock held by another release: refuse, and name the lock not the tool
  printf '0.3.4\nholder: someone@else pid 1\nsince: 2026-01-01T00:00:00Z\n' \
    > "$TEST_HOME/.gpn/release-in-flight"
  cut
  check '[ "$RC" = 2 ]' "exits 2 when another release holds the lock"
  check 'grep -q "another release holds the repo lock" <<< "$OUT"' "names the held lock"
  check '! grep -q "missing or not executable" <<< "$OUT"' "does not mis-report the tool as missing"
  rm -f "$TEST_HOME/.gpn/release-in-flight"
  teardown
}

t3_digest_mismatch() {
  CURRENT="t3 digest mismatch"
  setup 0.3.4 0.3.5
  set_state 'd["source"]["linux-latest"][0]["digest_override"] = "sha256:" + "d"*64'
  cut
  check '[ "$RC" != 0 ]' "exits non-zero"
  check 'grep -q "sha256 .* != GitHub digest" <<< "$OUT"' "names the mismatch"
  check '[ -z "$(actions)" ]' "aborts BEFORE any upload/rename/delete"
  check '! grep -q UPLOAD "$T/state/actions.log"' "no upload reached the mirror"
  teardown
}

t4_mirror_failure() {
  CURRENT="t4 mirror failure"
  setup 0.3.4 0.3.5
  set_state 'd["fail_upload"] = True'
  local before; before="$(commits)"
  cut
  check '[ "$RC" != 0 ]' "exits non-zero"
  check 'grep -q "FAILED while" <<< "$OUT"' "reports the failing step"
  check '! grep -q "^UPLOAD" "$T/state/actions.log"' "no successful upload"
  check '[ "$(commits)" = "$before" ]' "nothing committed"
  check '[ "$(git -C "$R" status --porcelain -- website/releases.json)" = "" ]' "manifest not rewritten"
  teardown
}

t5_dirty_manifest() {
  CURRENT="t5 dirty releases.json"
  setup 0.3.4 0.3.5
  printf '\n' >> "$R/website/releases.json"
  cut --dry-run
  check '[ "$RC" = 2 ]' "refuses with exit 2 (even for --dry-run)"
  check 'grep -q "REFUSED: website/releases.json is dirty" <<< "$OUT"' "explains why"
  check '[ -z "$(actions)" ]' "no API writes"
  if grep -q "dry run complete" <<< "$OUT"; then bad "proceeded despite a dirty manifest"; else ok "stopped before doing any work"; fi
  teardown
}

t6_full_publish() {
  CURRENT="t6 full publish"
  setup 0.3.4 0.3.5
  cut --timeout 20
  check '[ "$RC" = 0 ]' "exit 0"
  check 'grep -q "released 0.3.5" <<< "$OUT"' "announces 0.3.5"
  check 'grep -q "anonymous download" <<< "$OUT"' "ran the anonymous verification"
  check 'grep -q "matches the signed manifest" <<< "$OUT"' "download sha256 matched"
  check '[ "$(uploads)" = 4 ]' "uploaded two installers + both provenance bundles"
  check '! grep -q "^PATCH .*old-" <(grep -v "^DELETE" "$T/state/actions.log") || grep -q "^DELETE .*\.old-" "$T/state/actions.log"' "superseded copies cleaned up"
  local man_ver; man_ver="$("$PY" -c 'import json,sys;print(json.load(open(sys.argv[1]))["version"])' "$R/website/releases.json")"
  check '[ "$man_ver" = 0.3.5 ]' "releases.json now says 0.3.5"
  check 'grep -q "release: sign 0.3.5" <<< "$(git -C "$R" log --oneline -1)"' "commit message names the version"
  check '[ -z "$(git -C "$R" status --porcelain)" ]' "no uncommitted leftovers"
  check 'git -C "$T/remote.git" log --oneline main | grep -q "release: sign 0.3.5"' "pushed to the remote"
  check '[ "$(git -C "$R" show --pretty=format: --name-only HEAD | grep -v "^$")" = "website/releases.json" ]' "commit touches only the manifest"
  # idempotent second run
  cut
  check '[ "$RC" = 0 ]' "second run exits 0"
  check 'grep -q "already released 0.3.5" <<< "$OUT"' "second run is a quiet no-op"
  teardown
}

t7_version_assertion() {
  CURRENT="t7 --version disagreement"
  setup 0.3.4 0.3.5
  cut --dry-run --version 0.4.0
  check '[ "$RC" != 0 ]' "exits non-zero"
  check 'grep -q "disagrees with the bundles" <<< "$OUT"' "says the assertion failed"
  check '[ -z "$(actions)" ]' "no uploads"
  teardown
}

t8_skip_mirror() {
  CURRENT="t8 --skip-mirror"
  setup 0.3.4 0.3.5
  # pretend the (fixed) sync workflow already copied the new bytes over
  set_state 'd["mirror"]["linux-latest"][0]["file"] = d["source"]["linux-latest"][0]["file"]; d["mirror"]["windows-latest"][0]["file"] = d["source"]["windows-latest"][0]["file"]'
  cut --skip-mirror --timeout 20
  check '[ "$RC" = 0 ]' "exit 0"
  check '[ "$(uploads)" = 0 ]' "did not upload"
  check 'grep -q "skipped (--skip-mirror)" <<< "$OUT"' "says it skipped the mirror"
  teardown
}

t9_ci_gate() {
  CURRENT="t9 CI gate"
  setup 0.3.4 0.3.5
  local full="abcdef1$(printf '0%.0s' $(seq 1 33))"
  # a commit whose CI did not pass must stay unsignable, and must say why
  set_state "d['ci'] = {'$full': {'status': 'completed', 'conclusion': 'cancelled'}}"
  cut --dry-run
  check '[ "$RC" != 0 ]' "refuses a bundle whose CI was cancelled"
  check 'grep -q "CI for abcdef1 is .completed:cancelled." <<< "$OUT"' "names the failing CI verdict"
  check '[ -z "$(actions)" ]' "no API writes"
  check '! grep -q "dry run complete" <<< "$OUT"' "never reached signing"
  # and a commit GitHub reports no run for at all is refused too
  set_state "d['ci'] = {'$full': False}"
  cut --dry-run
  check '[ "$RC" != 0 ]' "refuses a commit with no CI run"
  check 'grep -q "no CI run for commit abcdef1" <<< "$OUT"' "says the run is missing"
  check '[ -z "$(actions)" ]' "still no API writes"
  teardown
}

t10_wrong_tree_aborts() {
  CURRENT="t10 wrong tree aborts before mirroring"
  setup 0.3.4 0.3.5
  # The built assets carry version 0.3.5 but none of the fork-choice code —
  # the exact shape of the incident #193 was filed for. The gate must refuse
  # BEFORE the asset is renamed/uploaded, so nothing undownloadable is public.
  make_wrongtree_bundle "$T/src-linux.tar.gz" 0.3.5
  make_wrongtree_bundle "$T/src-windows.zip" 0.3.5
  cut
  check '[ "$RC" != 0 ]' "exits non-zero"
  check 'grep -q "do not carry the code" <<< "$OUT"' "says the bundles lack the code"
  check 'grep -q "MISS\|does not carry the code" <<< "$OUT"' "names the missing markers"
  check '! grep -qE "^(UPLOAD|RENAME|DELETE)" "$T/state/actions.log"' \
        "no upload/rename/delete reached the mirror"
  teardown
}

t11_docs_only_gap() {
  CURRENT="t11 docs-only gap accepted"
  setup 0.3.4 0.3.5
  # The bundle is stamped with a REAL commit whose only commits since the last
  # green run are docs -- the 0.3.61 shape (d2ee08a after 409e4d3).
  mkdir -p "$R/docs"
  echo "note" > "$R/docs/releases-note.md"
  git -C "$R" add -A && git -C "$R" commit -qm "docs: checklist note"
  echo "more" >> "$R/docs/releases-note.md"
  git -C "$R" add -A && git -C "$R" commit -qm "docs: checklist note 2"
  local head_full head_short anc_full
  head_full="$(git -C "$R" rev-parse HEAD)"
  head_short="$(git -C "$R" rev-parse --short=7 HEAD)"
  anc_full="$(git -C "$R" rev-parse HEAD~2)"
  make_bundle "$T/src-linux.tar.gz" 0.3.5 "$head_short"
  make_bundle "$T/src-windows.zip" 0.3.5 "$head_short"
  set_state "d['commits'] = {'$head_short': '$head_full'}; d['ci'] = {'$head_full': False, '$anc_full': True}"
  cut --dry-run
  check '[ "$RC" = 0 ]' "exit 0 -- a docs-only gap does not block signing"
  check 'grep -q "no CI run for $head_short" <<< "$OUT"' "says the bundle sha has no run"
  check 'grep -q "every commit touches only" <<< "$OUT"' "names the gap as docs-only"
  check 'grep -q "accepting" <<< "$OUT"' "states it accepts the ancestor run"
  check 'grep -q "dry run complete" <<< "$OUT"' "reached signing"
  teardown
}

t12_gap_with_code() {
  CURRENT="t12 gap containing code is refused"
  setup 0.3.4 0.3.5
  mkdir -p "$R/docs" "$R/gpn-agent/src"
  echo note > "$R/docs/x.md"; git -C "$R" add -A; git -C "$R" commit -qm "docs: note"
  # one code file in the gap must still refuse: the binaries are then unverified
  echo 'fn main() {}' > "$R/gpn-agent/src/main.rs"
  git -C "$R" add -A; git -C "$R" commit -qm "feat: code change"
  local head_full head_short anc_full
  head_full="$(git -C "$R" rev-parse HEAD)"; head_short="$(git -C "$R" rev-parse --short=7 HEAD)"
  anc_full="$(git -C "$R" rev-parse HEAD~2)"
  make_bundle "$T/src-linux.tar.gz" 0.3.5 "$head_short"
  make_bundle "$T/src-windows.zip" 0.3.5 "$head_short"
  set_state "d['commits'] = {'$head_short': '$head_full'}; d['ci'] = {'$head_full': False, '$anc_full': True}"
  cut --dry-run
  check '[ "$RC" != 0 ]' "refuses a gap that contains code"
  check 'grep -q "touches files ci.yml BUILDS" <<< "$OUT"' "says the gap is not docs-only"
  check 'grep -q "gpn-agent/src/main.rs" <<< "$OUT"' "names the offending path"
  check '[ -z "$(actions)" ]' "no API writes"
  check '! grep -q "dry run complete" <<< "$OUT"' "never reached signing"
  teardown
}

t13_upload_before_rename() {
  CURRENT="t13 upload under a temp name, then rename"
  setup 0.3.4 0.3.5
  cut --timeout 20
  check '[ "$RC" = 0 ]' "exit 0"
  # The served name must not be renamed aside before the new bytes are uploaded
  # and verified: that order is what made the URL 404 for a whole upload.
  local win_first
  win_first="$(grep ' windows-latest ' "$T/state/actions.log" | head -1)"
  check 'echo "$win_first" | grep -q "^UPLOAD windows-latest gpn-windows.zip.new-"' \
        "first windows action is an upload under a temp name"
  check 'grep -q "^PATCH windows-latest gpn-windows.zip->gpn-windows.zip.old-" "$T/state/actions.log"' \
        "old asset renamed aside only after the upload"
  check 'grep -qE "^PATCH windows-latest gpn-windows.zip.new-[0-9]+->gpn-windows.zip$" "$T/state/actions.log"' \
        "verified temp asset renamed onto the served name"
  check '! grep -q "^DELETE windows-latest gpn-windows.zip$" "$T/state/actions.log"' \
        "the served name is never deleted"
  # and the version is only advertised after the anonymous check passed
  # NB: `cut` is this file's release-cut wrapper — use awk, not cut(1).
  PA_POS="$(grep -n 'anonymous GET 206' <<< "$OUT" | head -1 | awk -F: '{print $1}')"
  PL_POS="$(grep -n 'live manifest is' <<< "$OUT" | head -1 | awk -F: '{print $1}')"
  check '[ -n "$PA_POS" ] && [ -n "$PL_POS" ] && [ "$PA_POS" -lt "$PL_POS" ]' \
        "anonymous 206 check ran before the manifest went live (asset @${PA_POS:-?}, live @${PL_POS:-?})"
  # every served name still resolves to a complete file at the end
  local man_ver
  man_ver="$("$PY" -c 'import json,sys;print(json.load(open(sys.argv[1]))["version"])' "$R/website/releases.json")"
  check '[ "$man_ver" = 0.3.5 ]' "releases.json says 0.3.5"
  check '[ "$(curl -s -o /dev/null -w "%{http_code}" -r 0-1023 "$BASE/download/mirror/gpn/windows-latest/gpn-windows.zip")" = 206 ]' \
        "served windows asset still answers 206 anonymously"
  teardown
}

t14_filename_exact() {
  CURRENT="t14 filename-exact stranger check"
  # The 2026-11-22 shape, reached the way it actually happened: the mirror is
  # assumed in place (--skip-mirror, the sync-workflow path), but the tag holds
  # the *previous* asset renamed aside, so the name the manifest will use does not
  # exist in that release. The cut must say so by name, not fail on a bare 404.
  setup 0.3.4 0.3.5
  set_state "d['mirror']['windows-latest'] = [{'name': 'gpn-windows.zip.old-1795385826', 'file': d['mirror']['windows-latest'][0]['file']}]"
  cut --skip-mirror --timeout 20
  check '[ "$RC" != 0 ]' "the cut refuses rather than sign a manifest naming a missing asset"
  check 'grep -q "does not carry .gpn-windows.zip. exactly" <<< "$OUT"' \
        "the refusal names the filename mismatch, not a bare 404"
  check 'grep -q "gpn-windows.zip.old-1795385826" <<< "$OUT"' \
        "it prints the assets the release actually carries"
  check '[ "$(commits)" -eq 1 ]' "nothing was published (no manifest commit)"
  check '! grep -qE "^released [0-9]" <<< "$OUT"' "the run sure did not claim a release"
  teardown

  # And the standalone §8 command must fail the same way on a live manifest whose
  # asset has since been renamed aside — a §8 tick must be impossible after that,
  # which is exactly the box that was ticked green in 0.3.68.
  setup 0.3.4 0.3.5
  cut --timeout 20
  check '[ "$RC" = 0 ]' "baseline cut publishes"
  set_state "d['mirror']['windows-latest'][0]['name'] = 'gpn-windows.zip.old-1'"
  OUT="$(cd "$R" && ./scripts/release-cut.sh --verify-published 2>&1)"; RC=$?
  check '[ "$RC" != 0 ]' "--verify-published exits non-zero when a filename does not exist"
  check 'grep -q "carries no asset with that exact name" <<< "$OUT"' \
        "it says which side is wrong (manifest name vs release contents)"
  check '! grep -q "PASS:" <<< "$OUT"' "no PASS line"
  teardown

  # A healthy release must pass the same command and produce the §8 lines.
  setup 0.3.4 0.3.5
  cut --timeout 20
  check '[ "$RC" = 0 ]' "baseline cut publishes (second)"
  OUT="$(cd "$R" && ./scripts/release-cut.sh --verify-published --version 0.3.5 2>&1)"; RC=$?
  check '[ "$RC" = 0 ]' "--verify-published passes on a healthy release"
  check 'grep -q "downloaded anonymously" <<< "$OUT"' "it downloaded both assets anonymously"
  check 'grep -q "matches the manifest" <<< "$OUT"' "it compared sha256/size with the manifest"
  OUT="$(cd "$R" && ./scripts/release-cut.sh --verify-published --version 9.9.9 2>&1)"; RC=$?
  check '[ "$RC" != 0 ] && grep -q "serves version 0.3.5, expected 9.9.9" <<< "$OUT"' \
        "a version assertion mismatch fails the stranger check"
  teardown
}

t15_lock_released_on_early_abort() {
  CURRENT="t15 an abort between take and the first step releases the lock (#277)"
  # The 2026-11-25 12:19 shape: the cut takes ~/.gpn/release-in-flight, then
  # refuses before its first `step` (here: the built version is older than the
  # published one). release-lock.sh wrote `holder: user@host pid <its own pid>`,
  # and cleanup() only recognised `release-cut pid <$$>` -- so the lock survived
  # with a dead pid and the pre-commit hook refused every commit afterwards.
  setup 0.3.9 0.3.5
  local lockf="$TEST_HOME/.gpn/release-in-flight"
  cut
  check '[ "$RC" != 0 ]' "the cut refuses (0.3.5 is not newer than 0.3.9)"
  check 'grep -q "not newer than the published" <<< "$OUT"' "refused for the version reason, not something else"
  check '[ ! -f "$lockf" ]' "the commit lock is gone after the abort"
  OUT="$(HOME="$TEST_HOME" "$R/scripts/release-lock.sh" status 2>&1)"
  check 'grep -q "no release in flight" <<< "$OUT"' "release-lock.sh status agrees the repo is free"
  teardown

  # And the ordinary case must not regress: a cut that takes the lock and aborts
  # mid-step (wrong tree, after `step 3b/6`) also leaves nothing behind.
  setup 0.3.4 0.3.5
  make_wrongtree_bundle "$T/src-linux.tar.gz" 0.3.5
  make_wrongtree_bundle "$T/src-windows.zip" 0.3.5
  cut
  check '[ "$RC" != 0 ]' "second cut aborts on the artifact-content gate"
  check '[ ! -f "$TEST_HOME/.gpn/release-in-flight" ]' "no lock left after a mid-step abort either"
  teardown
}

t16_docs_only_descendant() {
  CURRENT="t16 docs-only descendant accepted"
  setup 0.3.4 0.3.5
  # The 0.3.113 shape: code commit + docs commit pushed together, CI ran on
  # the docs head only, bundle stamped with the code commit. The code tree of
  # the bundle sha and the verified head are identical (diff is docs-only).
  mkdir -p "$R/gpn-agent/src" "$R/docs"
  echo 'fn main() {}' > "$R/gpn-agent/src/main.rs"
  git -C "$R" add -A && git -C "$R" commit -qm "feat: code change"
  local code_full code_short
  code_full="$(git -C "$R" rev-parse HEAD)"
  code_short="$(git -C "$R" rev-parse --short=7 HEAD)"
  echo note > "$R/docs/x.md"
  git -C "$R" add -A && git -C "$R" commit -qm "docs: note on top"
  local head_full
  head_full="$(git -C "$R" rev-parse HEAD)"
  make_bundle "$T/src-linux.tar.gz" 0.3.5 "$code_short"
  make_bundle "$T/src-windows.zip" 0.3.5 "$code_short"
  set_state "d['commits'] = {'$code_short': '$code_full'}; d['ci'] = {'$code_full': False, '$head_full': True}"
  cut --dry-run
  check '[ "$RC" = 0 ]' "exit 0 -- a docs-only descendant's green run verifies the code tree"
  check 'grep -q "no CI run for $code_short" <<< "$OUT"' "says the bundle sha has no run"
  check 'grep -q "a later commit" <<< "$OUT"' "names the verified descendant"
  check 'grep -q "dry run complete" <<< "$OUT"' "reached signing"
  teardown
}

t17_descendant_with_code() {
  CURRENT="t17 descendant that changed code is refused"
  setup 0.3.4 0.3.5
  mkdir -p "$R/gpn-agent/src"
  echo 'fn main() {}' > "$R/gpn-agent/src/main.rs"
  git -C "$R" add -A && git -C "$R" commit -qm "feat: code change"
  local code_full code_short
  code_full="$(git -C "$R" rev-parse HEAD)"
  code_short="$(git -C "$R" rev-parse --short=7 HEAD)"
  # a later commit changes code as well -- its green CI cannot vouch for the bundle bytes
  echo 'fn main() { println!("x"); }' > "$R/gpn-agent/src/main.rs"
  git -C "$R" add -A && git -C "$R" commit -qm "feat: later code change"
  local head_full
  head_full="$(git -C "$R" rev-parse HEAD)"
  make_bundle "$T/src-linux.tar.gz" 0.3.5 "$code_short"
  make_bundle "$T/src-windows.zip" 0.3.5 "$code_short"
  set_state "d['commits'] = {'$code_short': '$code_full'}; d['ci'] = {'$code_full': False, '$head_full': True}"
  cut --dry-run
  check '[ "$RC" != 0 ]' "refuses when the verified descendant changed code"
  check '! grep -q "dry run complete" <<< "$OUT"' "never reached signing"
  teardown
}

ALL=(t1_nothing_to_do t2_detection_and_dry_run t2b_lock_messages t3_digest_mismatch t4_mirror_failure
     t5_dirty_manifest t6_full_publish t7_version_assertion t8_skip_mirror
     t9_ci_gate t10_wrong_tree_aborts t11_docs_only_gap t12_gap_with_code
     t13_upload_before_rename t14_filename_exact t15_lock_released_on_early_abort
     t16_docs_only_descendant t17_descendant_with_code)

want=("$@")
printf '\nrelease-cut.sh — %d scenario(s)\n' "${#ALL[@]}"
for t in "${ALL[@]}"; do
  id="${t%%_*}"
  if [ "${#want[@]}" -gt 0 ] && [[ ! " ${want[*]} " =~ " $id " ]]; then continue; fi
  printf '\n▸ %s\n' "$t"
  "$t"
done

printf '\n%d checks passed, %d failed\n' "$PASS" "$FAIL"
if [ "$FAIL" -gt 0 ]; then
  printf 'failures:\n'; printf '  - %s\n' "${FAILED[@]}"; exit 1
fi
exit 0
