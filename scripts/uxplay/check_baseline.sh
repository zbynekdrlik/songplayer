#!/usr/bin/env bash
# #364: uxplay.exe must run on any x86-64 PC. UxPlay's lib/CMakeLists.txt adds
# `-march=native`, which on a GitHub runner means AVX-512: on resolume-snv
# (Ryzen 9 3900X) the program died at once with 0xc000001d (illegal
# instruction). The smoke test cannot see that, it runs on the same runner.
# Fails when the program holds any AVX / AVX-512 instruction.
#
# Only for uxplay.exe: the codec DLLs carry such code behind a CPU check.
# Usage: check_baseline.sh <uxplay.exe>
set -euo pipefail

exe="${1:?usage: check_baseline.sh <exe>}"
dis="$(mktemp)"
trap 'rm -f "$dis"' EXIT
objdump -d --no-show-raw-insn "$exe" > "$dis"
total="$(grep -cE '^ +[0-9a-f]+:' "$dis" || true)"
if [ "$total" -lt 1000 ]; then
  echo "only $total instructions read from $exe: not a program?" >&2
  exit 1
fi
bad="$(grep -cE '%[yz]mm|%k[1-7]\b|[[:space:]]v[a-z0-9]+ .*%xmm' "$dis" || true)"
if [ "$bad" -ne 0 ]; then
  echo "$exe holds $bad AVX instructions of $total, so it dies on a PC without them. The first ones:" >&2
  grep -m 5 -E '%[yz]mm|%k[1-7]\b|[[:space:]]v[a-z0-9]+ .*%xmm' "$dis" >&2
  exit 1
fi
echo "$exe: $total instructions, no AVX: it runs on any x86-64 PC"
