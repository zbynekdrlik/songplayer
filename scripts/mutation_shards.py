#!/usr/bin/env python3
"""Which mutants the dev push's mutation gate still has to test, and which of
them one shard takes (ci.yml `mutation-plan` / `mutation-testing`, #417).

`rest`: the range's mutants without those an earlier run of the same range
already caught (or found unviable), as long as the file has not changed since,
its crate's test files lost no line and no dependency moved. The workflow hands
over only the reports of commits whose `Test` job passed: the shards skip the
baseline, so under a broken test every mutant reads as caught. A
range is only left behind when all its shards are green, so before this one
surviving mutant made the next push test every other one again: 896 mutants,
two hours of every runner the account has.

`share`: one shard's mutants, handed to cargo-mutants by `--iterate`, which
skips what `previously_caught.txt` names. (`--examine-re` cannot pick them: it
lets every "delete field" mutant through.) They are written there and never to
`caught.txt`, which `rest` reads: a shard that was cut before its first mutant
must not report the others' as caught.

`order`: the nextest overrides that run a shard's own modules' tests first.
"""

import argparse
import subprocess
import sys
from pathlib import Path


def lines(path: Path) -> list[str]:
    return [x for x in path.read_text(encoding="utf-8").splitlines() if x]


def source_of(mutant: str) -> str:
    """The file a mutant's name (`path:line:col: what`) is in."""
    return mutant.split(":", 1)[0]


def verdicts(
    report: Path, kinds: tuple[str, ...] = ("caught.txt", "unviable.txt")
) -> set[str]:
    """The mutants a run's downloaded shard reports settle (or name in `kinds`)."""
    return {
        name for kind in kinds for path in report.rglob(kind) for name in lines(path)
    }


def git(repo: Path, *args: str) -> str:
    done = subprocess.run(
        ["git", "-C", str(repo), *args], capture_output=True, text=True, check=True
    )
    return done.stdout


def blob(repo: Path, commit: str, path: str) -> str | None:
    """The content id of `path` at `commit`; None when it is not there."""
    done = subprocess.run(
        ["git", "-C", str(repo), "rev-parse", "--verify", "-q", f"{commit}:{path}"],
        capture_output=True,
        text=True,
        check=False,
    )
    return done.stdout.strip() if done.returncode == 0 else None


def crate_of(path: str) -> str:
    """`crates/sp-core/src/x.rs` -> `crates/sp-core`."""
    return "/".join(path.split("/")[:2])


def dependencies(repo: Path, commit: str) -> dict[str, str]:
    """The workspace's Cargo.toml and Cargo.lock files at `commit`, without our
    own version."""
    names = git(repo, "ls-tree", "-r", "--name-only", commit).splitlines()
    version = "own"
    if "VERSION" in names:
        version = git(repo, "show", f"{commit}:VERSION").strip()
    return {
        name: git(repo, "show", f"{commit}:{name}").replace(f'"{version}"', '"own"')
        for name in names
        if name.split("/")[-1] in ("Cargo.toml", "Cargo.lock")
        and (name.startswith("crates/") or "/" not in name)
    }


def weakened(repo: Path, then: str, head: str) -> set[str]:
    """The crates whose test files lost a line between the two commits."""
    crates = set()
    for row in git(repo, "diff", "--numstat", "--no-renames", then, head).splitlines():
        _, removed, path = row.split("\t")
        if "test" in path and removed != "0":
            crates.add(crate_of(path))
    return crates


def rest(mutants: list[str], reports: Path, repo: Path, head: str) -> list[str]:
    """`mutants` less those settled at a commit (a folder of `reports` named by
    it) where their file was what it is at `head`, their crate's tests lost
    nothing since and the dependencies are the same. Oldest commit first: a
    newer run that missed a mutant takes an older verdict back."""
    settled: set[str] = set()
    found = [p for p in reports.iterdir() if p.is_dir()]
    if not found:
        return mutants
    needs = dependencies(repo, head)
    for report in sorted(
        found, key=lambda p: int(git(repo, "rev-list", "--count", p.name))
    ):
        settled -= verdicts(report, ("missed.txt", "timeout.txt"))
        if dependencies(repo, report.name) != needs:
            continue
        weak = weakened(repo, report.name, head)
        same: dict[str, bool] = {}
        for name in verdicts(report):
            source = source_of(name)
            if crate_of(source) in weak:
                continue
            if source not in same:
                then = blob(repo, report.name, source)
                same[source] = then is not None and then == blob(repo, head, source)
            if same[source]:
                settled.add(name)
    return [name for name in mutants if name not in settled]


def share(left: list[str], shard: str) -> list[str]:
    """Shard `i/n`: every n-th mutant, so each file's spread over all shards."""
    i, n = (int(x) for x in shard.split("/"))
    if not 0 <= i < n:
        raise ValueError(f"no such shard: {shard}")
    return left[i::n]


def module_of(source: str) -> list[str]:
    """`crates/x/src/web_host/proxy.rs` -> `["web_host", "proxy"]`."""
    parts = source.split("/src/", 1)[-1].removesuffix(".rs").split("/")
    return parts[:-1] if parts[-1] in ("mod", "lib", "main") else parts


def own_tests_first(own: list[str]) -> str:
    """nextest overrides that start the tests of a shard's mutated modules, then
    of their parent modules, before all others: a whole sp-server run takes
    nearly cargo-mutants' 300 s, and nextest goes by name."""
    modules = {tuple(module_of(source_of(name))) for name in own} - {()}
    parents = {m[:-1] for m in modules if len(m) > 1} - modules
    return "".join(
        "\n[[profile.default.overrides]]\n"
        f"filter = 'test(/^{'::'.join(module)}::/)'\npriority = {priority}\n"
        for priority, found in ((80, modules), (70, parents))
        for module in sorted(found)
    )


def write(path: Path, names: list[str]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text("".join(f"{name}\n" for name in names), encoding="utf-8")


def main(argv: list[str]) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    left = commands.add_parser("rest")
    left.add_argument("--reports", type=Path, required=True)
    left.add_argument("--head", default="HEAD")
    left.add_argument("--out", type=Path, required=True)
    mine = commands.add_parser("share")
    mine.add_argument("--rest", type=Path, required=True)
    mine.add_argument("--shard", required=True)
    mine.add_argument("--out", type=Path, required=True)
    mine.add_argument("--output", type=Path, required=True)
    for command in (left, mine):
        command.add_argument("--all", type=Path, required=True)
    order = commands.add_parser("order")
    order.add_argument("--own", type=Path, required=True)
    args = parser.parse_args(argv)
    if args.command == "order":
        print(own_tests_first(lines(args.own)), end="")
        return 0
    mutants = lines(args.all)
    if args.command == "rest":
        remaining = rest(mutants, args.reports, Path.cwd(), args.head)
        write(args.out, remaining)
        print(f"{len(mutants) - len(remaining)} of {len(mutants)} already settled")
        return 0
    own = share(lines(args.rest), args.shard)
    write(args.out, own)
    skipped = set(mutants) - set(own)
    write(
        args.output / "mutants.out" / "previously_caught.txt",
        [name for name in mutants if name in skipped],
    )
    print(f"shard {args.shard}: {len(own)} mutants")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
