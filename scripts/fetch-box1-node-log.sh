#!/bin/bash
# fetch-box1-node-log.sh — foreign attribution source for the cadence gate (row 408).
#
# Why: on the live testnet the canonical chain is authored on box 1 (GPU), so a stall
# that creates a block gap is written in box 1's node.log and nowhere in this host's
# journal. cadence-gate-watch.sh runs this command as GPN_CADENCE_FOREIGN_FETCH and
# attributes gaps from its stdout *and* from the local journal.
#
# Host-local prerequisite: scripts/box1.sh lives in the OpenClaw workspace (see TOOLS.md),
# not in this repo. Override the path with GPN_BOX1_SSH if it moves.
set -u
ssh_helper="${GPN_BOX1_SSH:-$HOME/.openclaw/workspace/scripts/box1.sh}"
if [ ! -x "$ssh_helper" ]; then
  echo "fetch-box1-node-log: $ssh_helper is missing or not executable" >&2
  exit 1
fi
exec "$ssh_helper" 'Get-Content C:\gpn\node.log -Tail 4000'
