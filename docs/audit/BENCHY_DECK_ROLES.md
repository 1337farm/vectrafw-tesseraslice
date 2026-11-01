# Benchy Deck Roles — layers 41–45 (release, verified numbers)

Date (UTC): 2026-11-01
Repo: `/home/fff/vectrafw-tesseraslice`
Method (exact, read-only runs, no code changes):
```bash
export PATH=/home/dan/.cargo/bin:$PATH
cd /home/fff/vectrafw-tesseraslice
VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/3d_benchy.stl "supportless, fast prototype, structural" > /tmp/benchy_audit.txt 2>/tmp/benchy_audit.err; echo EXIT:$?
```
Two independent release runs produced identical deck/global counters
(EXIT:1 — deck gate FAILs, outer-wall gate PASSes). `/tmp` artifacts are
session-local; this file records the numbers so the ledger has on-disk proof.

Profile (from stderr): `layer_h=0.228 outer_w=0.42 inner_w=0.42 perimeters=4 brick=true solid_top=4 solid_bottom=3`.
Global: `outer-wall invariant: PASS 6/6 layers`, `deck-solid invariant: FAIL 96/104 solid layers`.
Deck OW column is empty on all 5 layers (`cat -A` shows `\t\t` before `DS=`).

## Deck layers 41–45 (1st col == layer idx; full TSV lines)

```
41  9.576  636.46 368.58 0.579 889.7  198.0  1:205,2:203,4:19,5:9,11:44,12:409        DS=n/a
42  9.804  638.74 400.92 0.628 954.3  584.5  1:206,2:203,3:11,4:74,5:9,11:43,12:409   DS=FAIL
43  10.032 687.93 430.13 0.625 1060.0 421.7  1:207,2:206,3:11,4:48,5:9,11:168,12:412 DS=FAIL
44  10.260 641.75 479.00 0.746 1136.6 656.7  1:208,2:204,3:11,4:126,5:13,11:166,12:410 DS=FAIL
45  10.488 642.59 288.65 0.449 687.6  1466.9 1:67,2:67,3:72,4:173,5:5,11:168,12:136   DS=FAIL
```

| layer | n3 | n4 | n3+n4 | role4_frac | speck* | OW | DS |
|------:|---:|---:|------:|----------:|:------:|----|----|
| 41 | 0 | 19 | 19 | 1.0000 | 0 (n3==0) | empty | DS=n/a |
| 42 | 11 | 74 | 85 | 0.8706 | 0 | empty | DS=FAIL |
| 43 | 11 | 48 | 59 | 0.8136 | 0 | empty | DS=FAIL |
| 44 | 11 | 126 | 137 | 0.9197 | 0 | empty | DS=FAIL |
| 45 | 72 | 173 | 245 | 0.7061 | 0 | empty | DS=FAIL |

*speck = code heuristic (`audit_print.rs`: 1 iff `n3>0 && n3<5mm && n4>50mm`); all deck specks are 0.
Deck aggregate: n3=105, n4=440, role3_share=0.1927, role4_frac=0.8073.
Deck DS: ok 0 / FAIL 4 / n-a 1. Global DS: ok 8 / FAIL 96 / n-a 107; OW ok 6 / FAIL 0.

## Verdict

**FAIL (BROKEN-004)** — deck role4 0.8073 ≫ 0.02 (~40× over), specks 0 (sub-criterion passes),
DS 0 ok on deck, exit 1. Outer walls present (role 1 ≈ 200mm/layer) but skin (role 3)
is 11mm vs infill 48–173mm: the deck prints sparse + bridge + hole/brick, not solid.
