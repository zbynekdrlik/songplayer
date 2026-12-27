"""The line of `scripts/window_in_front.py` (#272); the Windows calls run on the box."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import window_in_front


def test_the_program_is_named_without_its_folder():
    image = r"C:\Program Files\Resolume Arena\Arena.exe"
    assert window_in_front.line(image, "JUCE_1a2") == "Arena.exe (JUCE_1a2)"


def test_what_windows_does_not_tell_is_unknown():
    assert window_in_front.line("", "") == "unknown (unknown)"
