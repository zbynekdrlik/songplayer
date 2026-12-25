#!/usr/bin/env python3
"""Is the browser of the web pages still the one OBS ships (#415)?

SongPlayer takes OBS's CEF build, pinned in `crates/sp-web/src/bundle.rs`.
This compares the pin with the `CMakePresets.json` of OBS's newest full
release, and names the end of support of the pinned Chromium branch from
`WARN_DAYS` before it.

    python3 scripts/cef_pin_check.py

Exit 0: nothing to do; 3: something to do (one line each on stdout); any
other: the check itself failed. Run monthly by `cef-pin.yml`, which opens an
issue on 3.
"""

from __future__ import annotations

import datetime
import json
import re
import sys
import urllib.request
from pathlib import Path

BUNDLE = Path(__file__).resolve().parent.parent / "crates/sp-web/src/bundle.rs"
RELEASE = "https://api.github.com/repos/obsproject/obs-studio/releases/latest"
PRESETS = (
    "https://raw.githubusercontent.com/obsproject/obs-studio/{tag}/CMakePresets.json"
)
# When Chromium's long-term branch gets no more fixes. A new pin adds its own.
SUPPORT_ENDS = {"7871": datetime.date(2027, 4, 13)}
WARN_DAYS = 60
TO_DO = 3


def our_pin(source: str) -> tuple[str, str]:
    """The branch and the sha256 pinned in `bundle.rs`."""
    branch = re.search(r"cef_binary_(\d+)_windows_x64", source)
    sha = re.search(r'CEF_SHA256: &str = "([0-9a-f]{64})"', source)
    if not branch or not sha:
        raise ValueError("bundle.rs: the CEF pin was not found")
    return branch[1], sha[1]


def obs_pin(presets: dict) -> tuple[str, str]:
    """The branch and the sha256 of OBS's Windows x64 file."""
    for preset in presets["configurePresets"]:
        vendor = preset.get("vendor", {}).get("obsproject.com/obs-studio", {})
        cef = vendor.get("dependencies", {}).get("cef")
        if cef:
            return cef["version"], cef["hashes"]["windows-x64"]
    raise ValueError("CMakePresets.json: no cef dependency")


def to_do(
    ours: tuple[str, str], obs: tuple[str, str], tag: str, today: datetime.date
) -> list[str]:
    """What there is to do, one line each."""
    lines = []
    if obs[1] != ours[1]:
        lines.append(
            f"OBS {tag} ships another CEF build: branch {obs[0]}, sha256 {obs[1]} "
            f"(ours: branch {ours[0]}, sha256 {ours[1]})"
        )
    ends = SUPPORT_ENDS.get(ours[0])
    if ends is None:
        lines.append(f"no end of support is written down for our branch {ours[0]}")
    elif today >= ends - datetime.timedelta(days=WARN_DAYS):
        lines.append(f"the support of our branch {ours[0]} ends on {ends}")
    return lines


def fetch(url: str) -> dict:
    request = urllib.request.Request(url, headers={"User-Agent": "cef-pin-check"})
    with urllib.request.urlopen(request, timeout=30) as answer:
        return json.load(answer)


def main() -> int:
    today = datetime.datetime.now(datetime.timezone.utc).date()
    ours = our_pin(BUNDLE.read_text(encoding="utf-8"))
    tag = fetch(RELEASE)["tag_name"]
    lines = to_do(ours, obs_pin(fetch(PRESETS.format(tag=tag))), tag, today)
    print("\n".join(lines) or f"the pin is OBS {tag}'s, branch {ours[0]}")
    return TO_DO if lines else 0


if __name__ == "__main__":
    sys.exit(main())
