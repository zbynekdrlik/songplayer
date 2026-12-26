"""The monthly check of the web pages' browser (#415)."""

import datetime
import importlib.util
from pathlib import Path

import pytest

ROOT = Path(__file__).resolve().parents[2]
spec = importlib.util.spec_from_file_location(
    "cef_pin_check", ROOT / "scripts/cef_pin_check.py"
)
check = importlib.util.module_from_spec(spec)
spec.loader.exec_module(check)

EARLY = datetime.date(2026, 12, 25)
OURS = ("7871", "a" * 64)


def presets(version, sha):
    vendor = {
        "dependencies": {"cef": {"version": version, "hashes": {"windows-x64": sha}}}
    }
    return {
        "configurePresets": [
            {"name": "x"},
            {"vendor": {"obsproject.com/obs-studio": vendor}},
        ]
    }


def test_the_real_pin_is_read_and_its_end_of_support_is_known():
    branch, sha = check.our_pin(
        (ROOT / "crates/sp-web/src/bundle.rs").read_text("utf-8")
    )
    assert len(sha) == 64
    assert branch in check.SUPPORT_ENDS


def test_a_pin_that_cannot_be_read_is_an_error():
    with pytest.raises(ValueError):
        check.our_pin("nothing")
    with pytest.raises(ValueError):
        check.obs_pin({"configurePresets": [{"name": "x"}]})


def test_the_same_file_long_before_the_end_is_nothing_to_do():
    assert check.to_do(OURS, check.obs_pin(presets(*OURS)), "33.0.3", EARLY) == []


def test_another_file_of_obs_is_named_with_its_sum():
    obs = check.obs_pin(presets("7871", "b" * 64))
    (line,) = check.to_do(OURS, obs, "33.2.0", EARLY)
    assert "OBS 33.2.0" in line and "b" * 64 in line


def test_the_end_of_support_is_named_from_60_days_before():
    first = datetime.date(2027, 2, 12)
    assert check.to_do(OURS, OURS, "x", first - datetime.timedelta(days=1)) == []
    (line,) = check.to_do(OURS, OURS, "x", first)
    assert "2027-04-13" in line


def test_a_branch_with_no_known_end_is_named():
    new = ("8195", "c" * 64)
    (line,) = check.to_do(new, new, "x", EARLY)
    assert "8195" in line


def test_the_workflow_runs_monthly_and_files_only_on_the_to_do_code():
    text = (ROOT / ".github/workflows/cef-pin.yml").read_text("utf-8")
    assert 'cron: "17 6 1 * *"' in text
    assert "scripts/cef_pin_check.py" in text
    assert f'"$code" -ne {check.TO_DO}' in text
