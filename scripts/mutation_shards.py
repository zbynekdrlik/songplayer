#!/usr/bin/env python3
"""Which mutants the dev push's mutation gate still has to test, and which of
them one shard takes (ci.yml `mutation-plan` / `mutation-testing`, #417).

`rest`: the range's mutants without those an earlier run of the same range
already caught (or found unviable) in a file that has not changed since. A
range is only left behind when all its shards are green, so before this one
surviving mutant made the next push test every other one again: 896 mutants,
two hours of every runner the account has.

`share`: one shard's mutants, handed to cargo-mutants by `--iterate`, which
skips what `previously_caught.txt` names. (`--examine-re` cannot pick them: it
lets every "delete field" mutant through.) They are written there and never to
`caught.txt`, which `rest` reads: a shard that was cut before its first mutant
must not report the others' as caught.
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


def verdicts(report: Path) -> set[str]:
    """The mutants a run's downloaded shard reports settle."""
    return {
        name
        for kind in ("caught.txt", "unviable.txt")
        for path in report.rglob(kind)
        for name in lines(path)
    }


def blob(repo: Path, commit: str, path: str) -> str | None:
    """The content id of `path` at `commit`; None when it is not there."""
    done = subprocess.run(
        ["git", "-C", str(repo), "rev-parse", "--verify", "-q", f"{commit}:{path}"],
        capture_output=True,
        text=True,
        check=False,
    )
    return done.stdout.strip() if done.returncode == 0 else None


def rest(mutants: list[str], reports: Path, repo: Path, head: str) -> list[str]:
    """`mutants` less those settled at a commit (a folder of `reports` named by
    it) where their file was what it is at `head`."""
    settled: set[str] = set()
    for report in sorted(p for p in reports.iterdir() if p.is_dir()):
        same: dict[str, bool] = {}
        for name in verdicts(report):
            source = source_of(name)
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
    args = parser.parse_args(argv)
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
