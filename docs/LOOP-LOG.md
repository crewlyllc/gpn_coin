## 17:58 PT 0.3.87 — box 318 TICKED: windows build 46326509606 published a zip that carries all six helpers

**A0.** `origin/main` HEAD `1fbc840a` (docs-only) ⇒ `GET /actions/runs?head_sha=1fbc840af96014d6658f7115ad476b774c162ad2` ⇒ `total_count: 0` — expected under `paths-ignore`, nothing to act on. The in-flight build from last run finished `completed success` at 01:43:54Z.

**Box worked:** §3b **318** (first unticked, line 401) — now ticked. Evidence: run 46326509606 `completed success`; `windows-latest` `gpn-windows.zip` asset id **810649675**, **264,002,640 B**, created **01:43:05Z** (updated 01:43:46Z), digest `sha256:adcace042ebbe60ad17ae9f41e240a32ab11dc07e1a59ca688b1ffa1b3ef859f`; downloaded with `Accept: application/octet-stream`, local sha256 identical; `Expand-Archive -Force` under pwsh 7.4.6 ⇒ `Get-ChildItem -Recurse -Filter *.py` lists all six — `gpn_audio_mark.py`, `gpn_audio.py`, `gpn_diffuse.py`, `gpn_finetune.py`, `gpn_provenance.py`, `gpn_servemodel.py`. Combined with the linux-bundle listing and the deployed-AP `200 {"verified":true,"job_id":6612}` already recorded, the box's `done when` is fully met. The `9526585a` shell fix (GITHUB_PATH + `shell: pwsh`) is confirmed by the build actually running end to end and replacing the asset.

**Next run:** first unticked box is **319** (`node.log` cap on a real Windows install) — needs box 1; 320 (dashboard state) also box-1. No blockers, no [TRIAGE] items.

