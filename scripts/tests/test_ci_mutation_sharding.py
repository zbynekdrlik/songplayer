"""The mutation gate spreads each crate's mutants over every shard (ci.yml),
tests none a second time and leaves runners to the other projects (#417).

A sp-server mutant costs ~5 min (its build + the slow sp-server suite) where a
sp-core one costs seconds, and they are listed file by file: shards of
consecutive mutants put eight sp-server ones in one and ran it past the 20-min
bound (#242, CI run 37956682432: shards 50-56 cancelled while the sp-core
shards took 0.8 min). Mutant i goes to shard i % k instead.
"""

import re
import subprocess
import sys
import tomllib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import mutation_shards  # noqa: E402

_CI = Path(__file__).resolve().parents[2] / ".github" / "workflows" / "ci.yml"


def _commands(text: str) -> list[str]:
    """Every shell command line, with backslash continuations joined."""
    joined = re.sub(r"\\\n\s*", " ", text)
    return [line.strip() for line in joined.split("\n")]


def test_a_shard_runs_the_mutants_the_plan_left_to_it_and_no_others():
    runs = [
        line
        for line in _commands(_CI.read_text(encoding="utf-8"))
        if line.startswith("cargo mutants") and "--iterate" in line
    ]
    assert len(runs) == 2, f"the shard's list + run commands, found {runs}"
    for line in runs:
        assert "--in-diff push.diff" in line and "--output mutants-out" in line, line
    assert "--shard " not in " ".join(runs)
    assert "diff <(sort own.list) <(sort listed.list)" in _CI.read_text("utf-8")


def test_every_list_of_names_is_plain_text():
    """`CARGO_TERM_COLOR: always` coloured the names, so none matched a report's
    and every shard refused its list (CI run 51276982125)."""
    lists = [
        line
        for line in _commands(_CI.read_text(encoding="utf-8"))
        if "cargo mutants" in line and "--list" in line
    ]
    assert len(lists) == 2, lists
    for line in lists:
        assert "--colors never" in line, line


def test_the_gate_leaves_runners_to_the_other_projects():
    text = _CI.read_text(encoding="utf-8").split("\n  mutation-testing:")[1]
    assert "max-parallel: 10\n" in text.split("steps:")[0]


def test_every_mutant_is_on_exactly_one_shard():
    names = [f"crates/a/src/x.rs:{i}:1: replace f" for i in range(11)]
    shares = [mutation_shards.share(names, f"{i}/4") for i in range(4)]
    assert shares[1] == [names[1], names[5], names[9]]
    assert sorted(sum(shares, [])) == sorted(names)
    assert mutation_shards.share(names[:2], "3/4") == []


def _git(repo: Path, *args: str) -> str:
    who = ["-c", "user.name=t", "-c", "user.email=t@example.com"]
    done = subprocess.run(
        ["git", "-C", str(repo), *who, *args],
        capture_output=True,
        text=True,
        check=True,
    )
    return done.stdout.strip()


def test_only_what_was_caught_in_an_unchanged_file_is_left_out(tmp_path):
    repo, reports = tmp_path / "repo", tmp_path / "reports"
    repo.mkdir()
    _git(repo, "init", "-q")
    for name in ("same.rs", "edited.rs"):
        (repo / name).write_text("fn a() {}\n")
    _git(repo, "add", ".")
    _git(repo, "commit", "-qm", "one")
    commit = _git(repo, "rev-parse", "HEAD")
    (repo / "edited.rs").write_text("fn b() {}\n")
    _git(repo, "commit", "-qam", "two")

    def at(name: str, line: int) -> str:
        return f"{name}:{line}:1: replace a"

    for shard, kind, names in [
        (0, "caught.txt", [at("same.rs", 1), at("edited.rs", 1)]),
        (1, "unviable.txt", [at("same.rs", 2)]),
        (1, "missed.txt", [at("same.rs", 3)]),
        (2, "timeout.txt", [at("same.rs", 4)]),
        (2, "previously_caught.txt", [at("same.rs", 5)]),
    ]:
        report = reports / commit / f"mutants-report-shard-{shard}" / "mutants.out"
        report.mkdir(parents=True, exist_ok=True)
        (report / kind).write_text("".join(f"{x}\n" for x in names))
    mutants = [at("same.rs", i) for i in range(1, 7)] + [at("edited.rs", 1)]
    left = mutation_shards.rest(mutants, reports, repo, "HEAD")
    assert left == [at("same.rs", i) for i in (3, 4, 5, 6)] + [at("edited.rs", 1)]


def _reported(reports: Path, commit: str, kind: str, names: list[str]) -> None:
    report = reports / commit / "mutants-report-shard-0" / "mutants.out"
    report.mkdir(parents=True, exist_ok=True)
    (report / kind).write_text("".join(f"{x}\n" for x in names))


def _crates(tmp_path: Path) -> tuple[Path, Path, str]:
    """A repo of two crates, its version in the files that name it."""
    repo, reports = tmp_path / "repo", tmp_path / "reports"
    for crate in ("a", "b"):
        (repo / "crates" / crate / "src").mkdir(parents=True)
        (repo / "crates" / crate / "src" / "f.rs").write_text("fn f() {}\n")
        (repo / "crates" / crate / "src" / "f_tests.rs").write_text("one\ntwo\n")
    (repo / "VERSION").write_text("1.0.0-dev.1\n")
    (repo / "Cargo.lock").write_text('own "1.0.0-dev.1"\nmio "1.2.0"\n')
    _git(repo, "init", "-q")
    _git(repo, "add", ".")
    _git(repo, "commit", "-qm", "one")
    return repo, reports, _git(repo, "rev-parse", "HEAD")


A, B = "crates/a/src/f.rs:1:1: replace f", "crates/b/src/f.rs:1:1: replace f"


def test_a_caught_mutant_is_tested_again_when_its_crates_tests_lose_a_line(tmp_path):
    repo, reports, commit = _crates(tmp_path)
    _reported(reports, commit, "caught.txt", [A, B])
    tests = repo / "crates" / "a" / "src" / "f_tests.rs"
    tests.write_text("one\ntwo\nthree\n")
    _git(repo, "commit", "-qam", "a test more")
    assert mutation_shards.rest([A, B], reports, repo, "HEAD") == []
    tests.write_text("one\nthree\n")
    _git(repo, "commit", "-qam", "a test less")
    assert mutation_shards.rest([A, B], reports, repo, "HEAD") == [A]


def test_a_moved_dependency_settles_nothing_and_a_version_bump_does(tmp_path):
    repo, reports, commit = _crates(tmp_path)
    _reported(reports, commit, "caught.txt", [A, B])
    (repo / "VERSION").write_text("1.0.0\n")
    (repo / "Cargo.lock").write_text('own "1.0.0"\nmio "1.2.0"\n')
    _git(repo, "commit", "-qam", "release")
    assert mutation_shards.rest([A, B], reports, repo, "HEAD") == []
    (repo / "Cargo.lock").write_text('own "1.0.0"\nmio "1.2.6"\n')
    _git(repo, "commit", "-qam", "mio")
    assert mutation_shards.rest([A, B], reports, repo, "HEAD") == [A, B]


def test_the_dashboards_dependencies_do_not_count(tmp_path):
    """It is no member of the workspace the mutants are tested in."""
    repo, reports, commit = _crates(tmp_path)
    _reported(reports, commit, "caught.txt", [A, B])
    (repo / "sp-ui").mkdir()
    (repo / "sp-ui" / "Cargo.toml").write_text('web-sys = "0.3"\n')
    _git(repo, "add", ".")
    _git(repo, "commit", "-qm", "ui")
    assert mutation_shards.rest([A, B], reports, repo, "HEAD") == []


def test_the_newest_verdict_on_a_mutant_counts(tmp_path):
    repo, reports, first = _crates(tmp_path)
    commits = [first]
    for text in ("two", "three"):
        (repo / "note").write_text(text)
        _git(repo, "add", ".")
        _git(repo, "commit", "-qm", text)
        commits.append(_git(repo, "rev-parse", "HEAD"))
    _reported(reports, commits[0], "caught.txt", [A])
    _reported(reports, commits[0], "missed.txt", [B])
    _reported(reports, commits[1], "timeout.txt", [A])
    _reported(reports, commits[1], "caught.txt", [B])
    assert mutation_shards.rest([A, B], reports, repo, "HEAD") == [A]


def test_a_commit_whose_tests_failed_settles_nothing():
    """`--baseline=skip`: under a broken test every mutant reads as caught."""
    plan = _CI.read_text(encoding="utf-8")
    assert "check-runs?check_name=Test" in plan
    base = plan.index('if [ "$verdict" = "green" ] && tests_passed "$sha"; then')
    reports = plan.index(
        'if grep -qx "$sha" range.commits && tests_passed "$sha"; then'
    )
    assert plan.index("tests_passed() {") < base < reports


def test_a_shard_never_reports_the_others_mutants_as_caught(tmp_path):
    names = [f"a.rs:{i}:1: replace f" for i in range(4)]
    for file, content in (("all", names), ("rest", names[1:])):
        (tmp_path / file).write_text("".join(f"{x}\n" for x in content))
    out = tmp_path / "mutants-out"
    args = ["share", "--all", str(tmp_path / "all"), "--rest", str(tmp_path / "rest")]
    args += ["--shard", "0/2", "--out", str(tmp_path / "own"), "--output", str(out)]
    assert mutation_shards.main(args) == 0
    assert mutation_shards.lines(tmp_path / "own") == [names[1], names[3]]
    skipped = out / "mutants.out" / "previously_caught.txt"
    assert mutation_shards.lines(skipped) == [names[0], names[2]]
    assert mutation_shards.verdicts(out) == set()


def test_a_mutants_own_tests_run_before_the_others():
    """The sp-server suite is close to cargo-mutants' 300 s bound: in name
    order the tests of `web_host` had not started when it hit."""
    text = mutation_shards.own_tests_first(
        [
            "crates/sp-server/src/web_host/proxy.rs:45:33: replace * with /",
            "crates/sp-server/src/web_host/mod.rs:9:1: replace f",
            "crates/sp-core/src/wall.rs:1:1: replace g",
            "crates/sp-core/src/lib.rs:1:1: replace h",
        ]
    )
    rules = [
        (x["filter"], x["priority"])
        for x in tomllib.loads(text)["profile"]["default"]["overrides"]
    ]
    assert rules == [
        ("test(/^wall::/)", 80),
        ("test(/^web_host::/)", 80),
        ("test(/^web_host::proxy::/)", 80),
    ]
    ci = _CI.read_text(encoding="utf-8")
    order = "scripts/mutation_shards.py order --own own.list >> .config/nextest.toml"
    run = ci.index("--baseline=skip --test-tool=nextest")
    assert ci.index("--out own.list") < ci.index(order) < run


def test_a_parent_module_comes_after_the_mutants_own():
    text = mutation_shards.own_tests_first(
        ["crates/sp-server/src/presentation/web_address.rs:121:40: replace x"]
    )
    rules = [
        (x["filter"], x["priority"])
        for x in tomllib.loads(text)["profile"]["default"]["overrides"]
    ]
    assert rules == [
        ("test(/^presentation::web_address::/)", 80),
        ("test(/^presentation::/)", 70),
    ]


def test_the_windows_only_files_are_left_out_by_path():
    """`exclude_re` lets every "delete field" mutant through."""
    config = tomllib.loads((_CI.parents[2] / ".cargo" / "mutants.toml").read_text())
    globs = config["exclude_globs"]
    assert "crates/sp-web/src/win/**" in globs
    assert "crates/sp-keeper/src/win.rs" in globs
    assert "crates/sp-keeper/src/children.rs" in globs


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
        r"SLOW=\$\(grep -cE '\^crates/\(sp-server\|sp-decoder\|sp-gpu\)/' rest\.list"
        r" \|\| true\)",
        plan,
    )
    assert slow, "the plan counts the slow crates' mutants"
    assert (
        'if [ "$SLOW" -gt 0 ]; then N=$COUNT; else N=$(( (COUNT + 3) / 4 )); fi' in plan
    )
    # the clamps still apply after the choice
    assert plan.index("N=$COUNT") < plan.index('if [ "$N" -gt 256 ]; then N=256; fi')


def test_no_test_module_is_mutated():
    """#417: cargo-mutants skips a module by a plain `#[cfg(test)]` alone."""
    mutated = [
        file.name
        for file in sorted((_CI.parents[2] / "crates").rglob("*.rs"))
        if re.search(
            r"^\s*#\[cfg\(a(ll|ny)\([^\]]*\btest\b", file.read_text("utf-8"), re.M
        )
    ]
    assert mutated == []
