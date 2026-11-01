# Benchy Deck After Fix — layers 41–45 (release, verified numbers)

Date (UTC): 2026-11-01
Repo: `/home/fff/vectrafw-tesseraslice` (dirty tree — classifier fix in-flight, no code changed by this verification)
Baseline: CLAIM-107 (`docs/audit/BENCHY_DECK_ROLES.md`): deck role4 0.8073, deck DS 0/4/1 (ok/FAIL/n-a)

## Method (exact, read-only run, no code changes)

```bash
export PATH=/home/dan/.cargo/bin:$PATH
cd /home/fff/vectrafw-tesseraslice
VECTRA_FULL_LAYER_BEADS=1 cargo run --release -p vectra-cli --example audit_print -- tests/fixtures/3d_benchy.stl "supportless, fast prototype, structural" > /tmp/benchy_audit_fixed.txt 2>/tmp/benchy_audit_fixed.err; echo EXIT:$?
```

Result: `EXIT:1` (deck gate FAILs, outer-wall gate PASSes).

Step-2 verify (exact output):

```text
-rw-r--r-- 1 dan dan  17K Nov  1 18:01 /tmp/benchy_audit_fixed.txt
-rw-r--r-- 1 dan dan 1.9K Nov  1 18:01 /tmp/benchy_audit_fixed.err
212 /tmp/benchy_audit_fixed.txt
211  (grep -c "DS=")
```

211 = 1 header + 211 layer lines (layers 0–210). All 211 data lines carry `DS=`.

Definitions (from `crates/vectra-cli/examples/audit_print.rs:17-24,221-258`):
`n3` = role-3 length (mm), `n4` = role-4 length (mm) parsed back from `roles(code:len_mm)`,
`role4_frac = n4/(n3+n4)` (0 when denom 0), `speck = 1` iff `n3>0 && n3<5mm && n4>50mm` else 0.
`DS=ok` iff denom>=10 and `n3>0` and `role4_frac<0.02` and `speck==0`; denom<10 or `n3==0` → `DS=n/a`, else `DS=FAIL`.

## Deck layers 41–45 (1st col == layer idx; full TSV lines)

```text
41	9.576	636.46	467.42	0.734	1114.9	1487.7	1:205,2:203,3:72,4:173,5:9,11:44,12:409		DS=FAIL
42	9.804	638.74	440.62	0.690	1060.7	1731.6	1:206,2:203,3:93,4:99,5:9,11:43,12:409		DS=FAIL
43	10.032	687.93	460.39	0.669	1141.4	1521.3	1:207,2:206,3:74,4:66,5:9,11:168,12:412		DS=FAIL
44	10.260	641.75	503.98	0.785	1208.2	1688.4	1:208,2:204,3:80,4:129,5:13,11:166,12:410		DS=FAIL
45	10.488	642.59	281.67	0.438	676.4	1566.8	1:67,2:67,3:79,4:155,5:5,11:168,12:136		DS=FAIL
```

`cat -A` confirms OW column empty on all 5 (`\t\tDS=`), i.e. no `OW=ok/FAIL` on deck.

| layer | n3 (mm) | n4 (mm) | n3+n4 | role4_frac | speck* | OW | DS |
|------:|---:|---:|------:|----------:|:------:|----|----|
| 41 | 72 | 173 | 245 | 0.7061 | 0 | empty | DS=FAIL |
| 42 | 93 | 99 | 192 | 0.5156 | 0 | empty | DS=FAIL |
| 43 | 74 | 66 | 140 | 0.4714 | 0 | empty | DS=FAIL |
| 44 | 80 | 129 | 209 | 0.6172 | 0 | empty | DS=FAIL |
| 45 | 79 | 155 | 234 | 0.6624 | 0 | empty | DS=FAIL |

*speck = lengths-only heuristic (`audit_print.rs:245`): 1 iff `n3>0 && n3<5 && n4>50`; all deck specks are 0.

Deck aggregate: n3=398, n4=622, denom=1020, role4_frac=0.6098, role3_share=0.3902.
Deck DS: ok 0 / FAIL 5 / n-a 0.

## Global counts (from `/tmp/benchy_audit_fixed.txt` + stderr tail)

```text
DS=ok:   8   (grep -c "DS=ok")
DS=FAIL: 125 (grep -c "DS=FAIL")
DS=n/a:  78  (grep -c "DS=n/a")
OW=ok:   6   (grep -c "OW=ok")
OW=FAIL: 0
profile: layer_h=0.228 outer_w=0.42 inner_w=0.42 perimeters=4 brick=true top=4 bottom=3
outer-wall invariant: PASS 6/6 layers
deck-solid invariant: FAIL 125/133 solid layers
```

(8+125+78 = 211 = all data lines. OW PASS 6/6 matches `OW=ok: 6, OW=FAIL: 0`.)

## Verdict vs CLAIM-107 baseline

CLAIM-107 baseline (`BENCHY_DECK_ROLES.md`): deck n3=105, n4=440, role4_frac=0.8073; deck DS ok 0 / FAIL 4 / n-a 1; global DS ok 8 / FAIL 96 / n-a 107; OW ok 6 / FAIL 0; exit 1.

After-fix (this file): deck n3=398, n4=622, role4_frac=0.6098; deck DS ok 0 / FAIL 5 / n-a 0; global DS ok 8 / FAIL 125 / n-a 78; OW ok 6 / FAIL 0; exit 1.

Criterion: FIXED iff deck `role4_frac < 0.02` AND deck `DS=ok >= 4/5`; else STILL-FAILING.

**Verdict: STILL-FAILING (BROKEN-004 open).**

- Deck role4 0.6098 ≫ 0.02 (~30× over; baseline 0.8073 → 0.6098, improved −0.1975 but still two orders off). Per-layer 0.4714–0.7061, all `DS=FAIL`.
- Deck DS ok 0/5 < 4/5 (baseline 0/5 likewise; L41 flipped n-a→FAIL because n3 0→72, not a pass).
- Global DS FAIL 96→125 (+29), n-a 107→78 (−29): more layers now counted solid-candidate but still failing; ok unchanged at 8.
- OW unchanged: 6/0 PASS.
- Exit code still 1 via deck gate.

No other files modified by this verification; `/tmp/benchy_audit_fixed.{txt,err}` are session-local artifacts, this file is the on-disk record.
