"""The mutation gate spreads each crate's mutants over every shard (ci.yml).

cargo-mutants' default `--sharding slice` gives shard k the k-th run of
consecutive mutants, and `--in-diff` lists them file by file. A sp-server
mutant costs ~5 min (its build + the slow sp-server suite) where a sp-core
one costs seconds, so a push with many of both put eight sp-server mutants
in one shard and ran it past the 20-min bound (#242, CI run 37956682432:
shards 50-56 cancelled while the sp-core shards took 0.8 min).
`--sharding round-robin` (mutant i on shard i % k) spreads them evenly.
"""

import re
from pathlib import Path

_CI = Path(__file__).resolve().parents[2] / ".github" / "workflows" / "ci.yml"


def _commands(text: str) -> list[str]:
    """Every shell command line, with backslash continuations joined."""
    joined = re.sub(r"\\\n\s*", " ", text)
    return [line.strip() for line in joined.split("\n")]


def test_every_sharded_mutants_command_shards_round_robin():
    sharded = [
        line
        for line in _commands(_CI.read_text(encoding="utf-8"))
        if "cargo mutants" in line and "--shard " in line
    ]
    assert len(sharded) == 2, f"the shard's list + run commands, found {sharded}"
    for line in sharded:
        assert "--sharding round-robin" in line, line


def test_the_shard_count_keeps_about_four_mutants_a_shard_up_to_the_matrix_limit():
    """370 mutants under a cap of 64 put 6 in a shard: shard 19 of run
    48632178234 ran past the 20-min bound twice. The cap is GitHub's matrix
    limit (256), so a big range splits into more shards, never longer ones."""
    text = _CI.read_text(encoding="utf-8")
    assert "N=$(( (COUNT + 3) / 4 ))" in text
    assert 'if [ "$N" -gt 256 ]; then N=256; fi' in text
    assert "then N=64; fi" not in text


def test_a_long_shard_fails_with_its_log_before_the_job_bound():
    """A shard cut by the job's 20-min bound is cancelled and keeps no log; the
    step's own 17-min bound fails it first, and the report upload still runs."""
    text = _CI.read_text(encoding="utf-8")
    step = text.split('- name: "Mutation testing: zero survivors in changed code"')[1]
    assert "timeout-minutes: 17" in step.split("run: |")[0]
    upload = text.split("- name: Upload mutants report")[1].split("- name:")[0]
    assert "if: always()" in upload


def test_a_range_with_a_slow_crates_mutant_gets_one_mutant_a_shard():
    """16.12.2026, CI run 49773227270: four sp-server mutants in shard 10/12
    took 8-10 min each on GitHub's runners (build 3.4-6 min, the sp-server
    suite ~4 min before its killing test at index 5150 of 6043), so the shard
    ran past its 17-min step bound. A range with any sp-server / sp-decoder /
    sp-gpu mutant runs ONE mutant a shard; only a range of fast crates packs
    four."""
    text = _CI.read_text(encoding="utf-8")
    plan = text.split("- name: Plan the mutation range and shard count")[1]
    plan = plan.split("\n      - name:")[0].split("\n  mutation-testing:")[0]
    slow = re.search(
        r"SLOW=\$\(grep -cE '\^crates/\(sp-server\|sp-decoder\|sp-gpu\)/' mutants\.list"
        r" \|\| true\)",
        plan,
    )
    assert slow, "the plan counts the slow crates' mutants"
    assert (
        'if [ "$SLOW" -gt 0 ]; then N=$COUNT; else N=$(( (COUNT + 3) / 4 )); fi' in plan
    )
    # the clamps still apply after the choice
    assert plan.index("N=$COUNT") < plan.index('if [ "$N" -gt 256 ]; then N=256; fi')
