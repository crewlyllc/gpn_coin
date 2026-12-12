#!/usr/bin/env bash
# soak-record-daily.sh — the CALL SITE for scripts/soak-record.py (row 273).
#
# Why a wrapper at all: the recorder writes into the repo's docs/, so it has to run from
# the one working clone (~/gpn-loop, owner decision 2026-11-24) and it must not fail the
# timer noisily when the node is briefly down — a missed reading is data, not an outage.
#
# Behaviour:
#   * cd to the clone, run the recorder, append its output to ~/.gpn/soak-record.log
#   * exit 0 on "recorded day N", exit 2 (systemd: failed) on "node unreachable"
#     so `systemctl --user show gpn-soak-record.service -p Result` is truthful
#   * commits + pushes docs/soak-<start>.md itself, immediately after recording
#     (2026-12-11: the old "never commits — the loop commits the doc" left the
#     write uncommitted, and the release loop's mandatory `git reset --hard
#     origin/main` at the top of every run destroyed it — days 9..17 of the
#     2026-11-25 soak were recorded, logged, and then silently lost, leaving the
#     doc at Day 8. Docs-only ⇒ ci.yml paths-ignore ⇒ no CI run.)
#   * a copy of every write is kept in ~/.gpn/soak-backup/ so a reset (or a
#     failed push) can never destroy the numbers again
#
# Installed as gpn-soak-record.timer (daily, user unit) on the fleet host.
set -uo pipefail

repo="${GPN_SOAK_REPO:-$HOME/gpn-loop}"
log="${GPN_SOAK_LOG:-$HOME/.gpn/soak-record.log}"

cd "$repo" || { echo "no clone at $repo" >&2; exit 2; }

out=$(/usr/bin/python3 "$repo/scripts/soak-record.py" 2>&1)
rc=$?
printf '%s %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$out" >> "$log"
echo "$out"

# --- durability: a recorded day must never depend on a later commit -------------
# Runs AFTER the verdict block is written, so both the day section and the regenerated
# verdict land in the same commit (writing the verdict afterwards left the doc dirty
# again, and the next reset took it).
commit_soak_doc() {
  backup="$HOME/.gpn/soak-backup"
  mkdir -p "$backup"
  for f in "$repo"/docs/soak-*.md; do
    [ -e "$f" ] || continue
    cp "$f" "$backup/$(basename "$f").$(date -u +%Y%m%dT%H%M%SZ)"
    git -C "$repo" add -- "$f"
  done

  if ! git -C "$repo" diff --cached --quiet -- 'docs/soak-*.md'; then
    day=$(printf '%s' "$out" | grep -o 'recorded day [0-9]*' | grep -o '[0-9]*' | head -1)
    msg="soak: record day ${day:-N} ($(date -u +%Y-%m-%d)) — daily soak record (docs-only, no CI)"
    if git -C "$repo" -c user.name=gpn-release-bot -c user.email=release@openclaw.local \
         commit -q -m "$msg" -- 'docs/soak-*.md'; then
      # keep the clone in step with origin before pushing (the loop resets it often)
      git -C "$repo" fetch -q origin && \
        git -C "$repo" rebase -q origin/main >/dev/null 2>&1 || \
        git -C "$repo" rebase --abort >/dev/null 2>&1

      pat=""
      [ -r "$HOME/.openclaw/credentials/github-gpn-pat.txt" ] && \
        pat=$(cat "$HOME/.openclaw/credentials/github-gpn-pat.txt")
      pushed=0
      for attempt in 1 2 3; do
        if git -C "$repo" push -q origin HEAD:main 2>/dev/null; then pushed=1; break; fi
        if [ -n "$pat" ] && git -C "$repo" -c 'http.https://github.com/.extraheader=' push -q \
             "https://jeremyzguo:${pat}@github.com/jeremyzguo/gpn_coin.git" HEAD:main 2>/dev/null; then
          pushed=1; break
        fi
        sleep 10
      done
      if [ "$pushed" -eq 1 ]; then
        printf '%s soak-commit pushed: %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$msg" >> "$log"
      else
        # commit stays in local history AND the backup copy exists; say so loudly
        printf '%s SOAK-COMMIT NOT PUSHED (backup: %s) — a reset will hide the day from the doc until it is pushed\n' \
          "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$backup" >> "$log"
        echo "soak: commit created but push failed; backup in $backup" >&2
      fi
    else
      printf '%s soak-commit FAILED (backup: %s)\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$backup" >> "$log"
    fi
  fi
}

# The gate asks six questions and the day sections are prose; generate the verdict block
# from them on every recorded day, so day 7 is read off numbers rather than hand-written.
# Its exit code is 1 whenever the gate is not green yet (all of days 1-6), so it is logged
# and deliberately NOT propagated: a not-yet-green gate is the normal state of a soak.
if [ "$rc" -eq 0 ]; then
  verdict=$(/usr/bin/python3 "$repo/scripts/soak-record.py" --verdict --write-verdict 2>&1)
  vrc=$?
  printf '%s verdict rc=%s %s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$vrc" \
    "$(printf '%s' "$verdict" | tail -1)" >> "$log"
  echo "$verdict" | head -3
  commit_soak_doc
fi

exit "$rc"
