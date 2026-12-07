"""#346: the setup script and the gate read ONE NIC standard.

`scripts/setup-prod-pc.ps1` fetches dstack's `docs/nic-standard.json` at the
tag `Get-ProdPcDstackTag` names; SongPlayer's environment gate reads the same
file embedded in the `dstack` crate pinned in `crates/sp-server/Cargo.toml`.
A bump of one without the other would set one standard and gate another.
"""

import hashlib
import re
from pathlib import Path

_REPO = Path(__file__).resolve().parents[2]
_SCRIPT = _REPO / "scripts" / "setup-prod-pc.ps1"
_CARGO = _REPO / "crates" / "sp-server" / "Cargo.toml"
# Kept byte-equal to the pinned crate's file by the Rust test
# `prod_env_audio_wired_tests.rs` (the fixture is the standard at the pin).
_STANDARD = _REPO / "scripts" / "tests" / "fixtures" / "prod-pc" / "nic-standard.json"
_SCRIPT_SHA = re.compile(
    r"function Get-ProdPcNicStandardSha256 \{\s*return '([0-9a-f]{64})'\s*\}"
)

_SCRIPT_TAG = re.compile(
    r"function Get-ProdPcDstackTag \{\s*return '(v\d+\.\d+\.\d+)'\s*\}"
)
_CRATE_TAG = re.compile(
    r'^(dlink|dstack|dstack-resample) = \{ git = "https://github\.com/zbynekdrlik/'
    r'dstack", tag = "(v\d+\.\d+\.\d+)" \}',
    re.MULTILINE,
)


def script_tag(text: str) -> str:
    found = _SCRIPT_TAG.findall(text)
    assert len(found) == 1, f"one Get-ProdPcDstackTag, found {found}"
    return found[0]


def crate_tags(text: str) -> dict:
    return dict(_CRATE_TAG.findall(text))


def test_the_script_reads_the_standard_at_the_crates_dstack_tag():
    crates = crate_tags(_CARGO.read_text())
    assert set(crates) == {"dlink", "dstack", "dstack-resample"}, crates
    assert len(set(crates.values())) == 1, f"the dstack crates differ: {crates}"
    assert script_tag(_SCRIPT.read_text()) == crates["dstack"], (
        "scripts/setup-prod-pc.ps1 Get-ProdPcDstackTag must be the dstack tag "
        f"of crates/sp-server/Cargo.toml ({crates['dstack']})"
    )


def test_the_script_fetches_the_standard_by_that_tag():
    text = _SCRIPT.read_text()
    assert (
        "https://raw.githubusercontent.com/zbynekdrlik/dstack/"
        "$(Get-ProdPcDstackTag)/docs/nic-standard.json"
    ) in text


def test_a_differing_tag_is_seen():
    script = "function Get-ProdPcDstackTag {\n    return 'v0.6.250'\n}\n"
    url = "https://github.com/zbynekdrlik/dstack"
    cargo = f'dstack = {{ git = "{url}", tag = "v0.6.251" }}\n'
    assert script_tag(script) != crate_tags(cargo)["dstack"]
    assert script_tag(script) == "v0.6.250"


def test_the_script_takes_only_the_pinned_file_by_its_sha256():
    # A tag can move; the script refuses a fetched file whose sha256 is not
    # the pinned file's, so the hash it holds must be the fixture's.
    found = _SCRIPT_SHA.findall(_SCRIPT.read_text())
    assert len(found) == 1, f"one Get-ProdPcNicStandardSha256, found {found}"
    assert found[0] == hashlib.sha256(_STANDARD.read_bytes()).hexdigest(), (
        "scripts/setup-prod-pc.ps1 Get-ProdPcNicStandardSha256 must be the sha256 "
        "of scripts/tests/fixtures/prod-pc/nic-standard.json"
    )
