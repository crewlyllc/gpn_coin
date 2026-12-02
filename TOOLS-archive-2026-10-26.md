
## Never grep-window a folded YAML scalar (2026-12-02)

`CLIPPY_ALLOWS` in `.github/workflows/ci.yml` is a `>-` folded block spanning ~10 lines. `grep -A6`
returns only the first six, so a hand-built clippy invocation is missing `-A clippy::clone_on_copy`,
`-A clippy::manual_div_ceil`, `-A clippy::assign_op_pattern`, `-A clippy::derivable_impls` and five more.
`cargo clippy --release --workspace --all-targets ... -D warnings` then reports 9 errors in `gpn-shield`
and `pallet-gpn-liveness` that CI has never reported — a FALSE RED that cost a run's budget before the
cause was seen. Parse it instead:

```python
import re; t=open('.github/workflows/ci.yml').read()
m=re.search(r'CLIPPY_ALLOWS: >-\n(.*?)\n\njobs:', t, re.S)
print(' '.join(l.strip() for l in m.group(1).splitlines()))
```

Same trap applies to any `run: >-` block copied by eye. Verified-fixed 2026-12-02: with the full list,
`cargo clippy --release --workspace --all-targets` ⇒ `Finished` in 18.4 s, zero warnings.
