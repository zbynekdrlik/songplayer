"""What a recording in sync reads, and the A/V verdict against it (#415)."""

import sys
from pathlib import Path

import numpy as np
import pytest

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import av_sync_check as avs
from av_sync_expected import shown_pictures

SLOTS = 600


def _pictures(n: int) -> np.ndarray:
    """A picture whose every pixel is its own number, 10 apart."""
    return np.repeat(np.arange(n, dtype=np.float64) * 10.0, 4).reshape(n, 2, 2)


def _shown(fps: float, times: list[float]) -> list[float]:
    pts = np.arange(100) / fps
    return [
        float(p[0, 0])
        for p in shown_pictures(_pictures(100), pts, np.asarray(times, dtype=float))
    ]


def test_a_30_fps_picture_is_shown_whole_from_1_ms_before_its_time():
    assert _shown(30.0, [1 / 30 - 0.0011, 1 / 30 - 0.0009, 1 / 30, 1.5 / 30]) == [
        0.0,
        10.0,
        10.0,
        10.0,
    ]


@pytest.mark.parametrize("fps", [15.0, 29.97, 59.94])
def test_only_a_rate_between_the_grid_and_its_half_is_blended(fps):
    assert _shown(fps, [10.5 / fps]) == [100.0]


def test_a_25_fps_picture_is_blended_toward_the_next_by_its_place():
    got = _shown(25.0, [0.4, 0.4 + 0.0019, 0.4 + 0.01, 0.4 + 0.03, 0.44 - 0.0005])
    assert got[:2] == [100.0, 100.0]  # its own time, and inside the dead band
    assert got[2:] == pytest.approx([102.5, 107.5, 109.875])


def test_the_last_picture_has_nothing_to_blend_toward():
    assert _shown(25.0, [99 / 25 + 0.02]) == [990.0]


def _song(fps: float) -> tuple[np.ndarray, np.ndarray]:
    """Smoothly moving pictures, so neighbours are alike but never equal."""
    rng = np.random.default_rng(5)
    n = int(40 * fps)
    pts = np.arange(n) / fps
    waves = rng.uniform(0.3, 3.0, size=(12, 1)), rng.uniform(0, 6.28, size=(12, 1))
    level = np.sin(waves[0] * pts * 2.0 + waves[1])  # (12, n)
    patterns = rng.standard_normal((12, 18, 32))
    return np.tensordot(level.T, patterns, axes=1), pts


@pytest.mark.parametrize("fps", [24000 / 1001, 24.0, 25.0, 29.97, 30.0, 59.94])
@pytest.mark.parametrize("late_slots", [0, 1, -1])
def test_one_picture_early_or_late_is_read_as_one_picture_at_every_rate(
    fps, late_slots
):
    """The recording's picture is ``late_slots`` behind its sound."""
    frames, pts = _song(fps)
    rec_pts = np.arange(SLOTS) / 30.0
    sound = 7.0  # the sound's own offset, exact
    rec = shown_pictures(frames, pts, rec_pts + sound - late_slots / 30.0)
    read = avs.video_offset(rec, rec_pts, frames, pts, center_s=sound)["offset_s"]
    expected = avs.expected_av_ms(rec_pts, frames, pts, sound)
    error = (sound - read) * 1000.0 - expected
    assert error == pytest.approx(late_slots * 1000 / 30, abs=2.0)
    status = avs.verdict(0.99, 0.99, 0.01, error, 0)[0]
    assert status == ("pass" if late_slots == 0 else "fail")


def test_a_30_fps_song_in_sync_reads_half_a_picture_early():
    frames, pts = _song(30.0)
    assert avs.expected_av_ms(np.arange(SLOTS) / 30.0, frames, pts, 7.0) == (
        pytest.approx(-16.0, abs=1.5)
    )
