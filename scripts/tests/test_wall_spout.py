"""Tests for scripts/wall_spout.py and ``wall_frames``' Spout capture (#272):
the wall is off the desktop, so the gate reads Arena's Spout output. A fake
sender stands in for SpoutGL (Windows only); the capture runs through the
real ``find_clip``, ``capture_region`` and ``cell_sums``.
"""

from __future__ import annotations

import json
import math

import numpy as np
import pytest

import wall_analysis as wa
import wall_frames as wf
import wall_locate as wl
import wall_spout as ws
from wall_fakes import dxcam_capture, frame


class FakeSender:
    """A sender showing ``pictures`` in turn, one per read; the last stays."""

    def __init__(self, pictures: list[np.ndarray]) -> None:
        self.pictures = pictures
        self.size = (pictures[0].shape[1], pictures[0].shape[0])
        self.boxes: list[tuple[int, int, int, int]] = []
        self.received = 0

    def receive(self) -> None:
        self.received += 1

    def read(self, region: tuple[int, int, int, int]) -> bytes:
        assert self.received == len(self.boxes) + 1, "a read without a receive"
        self.boxes.append(region)
        left, top, right, bottom = region
        picture = self.pictures[min(len(self.boxes) - 1, len(self.pictures) - 1)]
        return np.stack([picture[top:bottom, left:right]] * 4, axis=2).tobytes()


def test_the_acquire_window_ends_at_the_receive_not_at_a_slow_read(monkeypatch):
    # CI 41083008317: each new picture's read-back waits ~4 ms on the GPU, and
    # stamping after it left 0 intervals timed.
    clock = [0.0]
    monkeypatch.setattr(wf.time, "perf_counter", lambda: clock[0])

    class SlowRead(FakeSender):
        def receive(self) -> None:
            clock[0] += 0.0003
            super().receive()

        def read(self, region):
            clock[0] += 0.004
            return super().read(region)

    camera = ws.NewPictures(SlowRead(plain(1)))
    acquired = wf.time_acquire(camera)
    camera.grab()
    assert acquired[0] == pytest.approx(0.0003)
    assert clock[0] == pytest.approx(0.0043)


def spout_take(
    steps_ms: list[float],
    moving_clock: bool = False,
    slow: dict[int, float] | None = None,
    received: dict[int, float] | None = None,
) -> dict:
    """A 30 fps take from Arena's sender: one picture per boundary after
    each interval, read by polls 0.6 ms apart; ``slow``: the pictures whose
    poll came later than that after the one before it (ms); ``received``:
    those whose receive took longer than 0.4 ms."""
    times = [0.0]
    for step in steps_ms:
        times.append(times[-1] + step / 1000)
    blind = [0.0006] * len(times)
    for picture, ms in (slow or {}).items():
        blind[picture] = ms / 1000
    late = [0.0004] * len(times)
    for picture, ms in (received or {}).items():
        late[picture] = ms / 1000
    readings = [wa.Reading("ok", 100 + n, None, 0, 1) for n in range(len(times))]
    return wa.analyse(
        readings,
        30,
        times=times,
        refresh_hz=60.0,
        blind=blind,
        late=late,
        span=(times[0] - 0.02, times[-1] + 0.02),
        time_error=wf.SPOUT_TIME_ERROR,
        moving_clock=moving_clock,
    )


def jitter(n: int) -> list[float]:
    # SNV: intervals around 33.3 ms, 4 ms off and back, 33.3 on average.
    return [33.33 + (4 if k % 2 else -4) for k in range(n)]


def test_arena_s_render_jitter_reads_clean_at_the_spout_time_error():
    report = spout_take(jitter(400))
    assert report["refreshes"]["inconsistent"] == 0
    assert report["refreshes"]["uneven"] == 0
    assert report["verdict"] == "clean"


def test_a_slip_still_reads_as_judder_at_the_spout_time_error():
    steps = jitter(200) + [50.0, 16.67] + jitter(200)
    report = spout_take(steps)
    assert report["refreshes"]["uneven"] == 2
    a, b = report["refreshes"]["uneven_samples"]
    assert b == a + 1
    assert report["verdict"] == "defects"
    long, short = report["refreshes"]["uneven_boundaries"]
    assert short["boundary"] == long["boundary"] + 1
    assert (long["refreshes"], short["refreshes"]) == (3, 1)
    # #330: each names the sample it began at, the reader's key to its UTC.
    assert [long["sample"], short["sample"]] == report["refreshes"]["uneven_samples"]


# #272, resolume-snv 23.12.2026: SP-program-MAX is sent on Arena's own frames,
# and Arena's clock steps by up to 8 ms, many seconds apart. The interval over
# a step fits no whole number of the display's refreshes.
STEP_MS = 40.6


def test_a_step_of_the_clock_the_sends_follow_is_no_contradiction():
    steps = jitter(200) + [STEP_MS] + jitter(200)
    fixed = spout_take(steps)["refreshes"]
    assert (fixed["inconsistent"], fixed["clock_moves"]) == (1, 0)
    report = spout_take(steps, moving_clock=True)
    moved = report["refreshes"]
    assert (moved["inconsistent"], moved["uneven"], moved["clock_moves"]) == (0, 0, 1)
    assert moved["judged"] == fixed["judged"] + 1
    assert report["verdict"] == "clean"


def test_a_moving_clock_hides_no_slip():
    # Off by most of a refresh: one picture too few or too many.
    for held_ms, refreshes in ((43.0, 3), (23.0, 1), (50.0, 3), (16.67, 1)):
        steps = jitter(200) + [held_ms] + jitter(200)
        report = spout_take(steps, moving_clock=True)
        held = report["refreshes"]["uneven_boundaries"]
        assert [b["refreshes"] for b in held] == [refreshes], held_ms
        assert report["refreshes"]["clock_moves"] == 0
        assert report["verdict"] == "defects"


# #272, resolume-snv 26.12.2026: 2 of 6 takes had one such boundary, and the
# release run 51940740562 failed on one. (held ms, slow poll's picture, ms)
STEADY = [33.33] * 200


@pytest.mark.parametrize(
    ("held_ms", "slow"),
    [(39.6, {200: 5.0}), (27.4, {200: 1.2, 201: 4.5})],
)
def test_a_poll_a_few_ms_late_leaves_no_boundary_open_on_a_moving_clock(held_ms, slow):
    steps = STEADY + [held_ms] + STEADY
    fixed = spout_take(steps, slow=slow)["refreshes"]
    assert (fixed["unresolved"], fixed["clock_moves"]) == (1, 0)
    report = spout_take(steps, moving_clock=True, slow=slow)
    held = report["refreshes"]
    assert (held["unresolved"], held["uneven"], held["clock_moves"]) == (0, 0, 1)
    assert held["judged"] == fixed["judged"] + 1
    assert report["verdict"] == "clean"


def test_a_slip_beside_a_late_poll_is_a_slip():
    # Nearest to 3 refreshes, though 2 is possible too.
    steps = STEADY + [43.5] + STEADY
    slow = {200: 0.8, 201: 4.5}
    assert spout_take(steps, slow=slow)["refreshes"]["unresolved"] == 1
    held = spout_take(steps, moving_clock=True, slow=slow)["refreshes"]
    assert [b["refreshes"] for b in held["uneven_boundaries"]] == [3]
    assert (held["unresolved"], held["clock_moves"]) == (0, 0)


def test_a_poll_7_ms_late_leaves_the_boundary_open():
    # Held 3 refreshes; its first poll 7.27 ms late and the instants off by
    # 2.23 and -2.07 ms make it look like 2 (review of 26.12.2026).
    steps = STEADY + [50.0 - 7.27 - 4.3] + STEADY
    report = spout_take(steps, moving_clock=True, slow={200: 7.27})
    assert report["refreshes"]["clock_moves"] == 0
    assert report["verdict"] == "incomplete"


def test_a_slow_receive_turns_no_proven_slip_into_a_move_of_the_clock():
    steps = STEADY + [41.0] + STEADY
    report = spout_take(steps, moving_clock=True, received={201: 25.0})
    held = report["refreshes"]
    assert [b["refreshes"] for b in held["uneven_boundaries"]][:1] == [3]
    assert held["clock_moves"] == 0


def test_a_poll_half_a_refresh_late_leaves_the_boundary_open():
    # Its instant says too little for a nearest count.
    for held_ms, slow in (
        (39.6, {200: 9.0}),
        (27.4, {201: 9.0}),
        (39.6, {200: 5.0, 201: 5.0}),
        (39.6, {200: 40.0}),
    ):
        steps = STEADY + [held_ms] + STEADY
        report = spout_take(steps, moving_clock=True, slow=slow)
        assert report["refreshes"]["unresolved"] >= 1, slow
        assert report["verdict"] == "incomplete", slow


def on_a_slow_arena(hz: float, seconds: float = 40.0) -> list[float]:
    """The instants of a 30 fps clip sent on Arena's own frames while Arena
    runs at ``hz``: each picture on the first frame after its boundary."""
    period = 1 / hz
    return [
        math.ceil((n / 30 + 0.004) / period) * period for n in range(int(seconds * 30))
    ]


@pytest.mark.parametrize("hz", [59.854, 59.7, 59.55])
def test_a_slow_arena_makes_one_short_hold_for_each_refresh_it_loses(hz):
    # #272, CI 51855372808: Arena at 59.854 Hz, 6 and 5 pictures held short.
    # The gate takes off exactly these (`arenaLostRefreshes`).
    times = on_a_slow_arena(hz)
    wa.check_present_rate(times, 60, [0.0005] * len(times), moving_clock=True)
    steps = [(b - a) * 1000 for a, b in zip(times, times[1:])]
    held = spout_take(steps, moving_clock=True)["refreshes"]
    assert held["uneven"] == pytest.approx(40 * (60 - hz), abs=1)
    assert {b["refreshes"] for b in held["uneven_boundaries"]} == {1}
    assert (held["inconsistent"], held["unresolved"]) == (0, 0)


def test_the_list_holds_every_boundary_of_arena_s_budget():
    # The gate counts slips from this list and fails a take whose list is
    # shorter than `uneven`, so it must hold 20 slips of two boundaries each.
    slip = [50.0, 16.67] + jitter(20)
    report = spout_take(jitter(200) + slip * 21)
    assert report["refreshes"]["uneven"] == 42
    assert len(report["refreshes"]["uneven_boundaries"]) == 42


def test_a_freeze_reports_its_length():
    report = spout_take(jitter(200) + [5000.0] + jitter(200))
    held = report["refreshes"]["uneven_boundaries"]
    assert [b["refreshes"] >= 290 for b in held] == [True]


def plain(*levels: int) -> list[np.ndarray]:
    return [np.full((4, 6), v, dtype=np.uint8) for v in levels]


def test_a_read_of_the_same_bytes_is_a_poll_with_nothing_new():
    camera = ws.NewPictures(FakeSender(plain(1, 1, 2, 2, 1)))
    first = camera.grab()
    assert first.shape == (4, 6, 4)
    assert camera.grab() is None
    assert camera.grab() is not None
    assert camera.grab() is None
    # Back to an earlier picture is new: only the last read counts.
    assert camera.grab() is not None


def test_a_region_is_read_as_rows_top_first_and_a_new_region_is_never_held():
    picture = np.arange(24, dtype=np.uint8).reshape(4, 6)
    sender = FakeSender([picture])
    camera = ws.NewPictures(sender)
    whole = camera.grab()
    part = camera.grab(region=(1, 2, 4, 4))
    assert sender.boxes == [(0, 0, 6, 4), (1, 2, 4, 4)]
    assert np.array_equal(part[..., 0], picture[2:4, 1:4])
    assert np.array_equal(whole[..., 0], picture)


@pytest.mark.parametrize(
    "region", [(-1, 0, 3, 3), (0, -1, 3, 3), (0, 0, 7, 3), (0, 0, 3, 5), (3, 0, 3, 3)]
)
def test_a_region_outside_the_sender_is_refused(region):
    with pytest.raises(ValueError, match="not inside 6x4"):
        ws.NewPictures(FakeSender(plain(1))).grab(region=region)


def test_a_copy_cut_by_a_seam_is_left_out_by_its_narrower_cell():
    # SNV 30.10.2026: 60, 60 and 58.33 px; the last read a blend at each change
    # of a bit its samples sat next to.
    whole = [wl.Copy(float(x), 60.0, ()) for x in (60, 1260)]
    cut = wl.Copy(3631.0, 58.33, ())
    assert wf.same_scale([*whole, cut]) == whole
    assert wf.same_scale([cut, *whole]) == whole
    # A tie: the larger cells, whose reading no seam shortened.
    assert wf.same_scale([whole[0], cut, wl.Copy(4800.0, 58.33, ()), whole[1]]) == [
        whole[0],
        whole[1],
    ]
    assert wf.same_scale([]) == []
    # Within the share: one scale.
    near = [wl.Copy(0.0, 60.0, ()), wl.Copy(900.0, 59.5, ())]
    assert wf.same_scale(near) == near


def test_a_capture_reads_only_the_middle_rows_of_the_strips():
    picture = frame(100, 30)
    copies = wf.clip_copies(picture)
    full, _ = wl.capture_region(copies, picture.shape)
    box, inside = wl.capture_region(copies, picture.shape, 6)
    assert (box[0], box[2]) == (full[0], full[2])
    assert box[3] - box[1] == 6
    assert full[1] < box[1] and box[3] < full[3]
    left, top, right, bottom = box
    seen = picture[top:bottom, left:right]
    assert wf.read_sums(wl.cell_sums(seen, inside), inside).index == 100


def test_rows_the_strips_do_not_share_leave_the_region_as_it_was():
    picture = frame(100, 30)
    copies = wf.clip_copies(picture)
    assert (
        wl.capture_region(copies, picture.shape, 2)[0][3]
        - (wl.capture_region(copies, picture.shape, 2)[0][1])
        == 2
    )
    moved = []
    for k, copy in enumerate(copies[:2]):
        s0, s1 = copy.strips[0]
        moved.append(wl.replace(copy, strips=((s0 + k * (s1 - s0 - 1), s1 + k),)))
    assert (
        wl.capture_region(moved, picture.shape, 2)[0]
        == (wl.capture_region(moved, picture.shape)[0])
    )


def test_a_spout_capture_finds_the_clip_then_polls_only_its_rows(monkeypatch):
    closed.clear()
    pictures = [frame(n, 30) for n in range(100, 130)]
    sender = FakeSender(pictures)
    monkeypatch.setattr(wf, "SPOUT_ROWS", 6)
    monkeypatch.setattr(
        wf, "GlSender", lambda name: Closing(sender) if name == "Arena" else None
    )
    times, sums, _polls, ended, located = wf.capture_spout("Arena", None, 0.2)
    assert located is not None and located.report()["copies"] == wl.MAX_COPIES
    box = located.region
    assert box[3] - box[1] == 6
    assert sender.boxes[0] == (0, 0, sender.size[0], sender.size[1])
    assert set(sender.boxes[1:]) == {box}
    assert len(times) == len(sums) == len(ended) >= 2
    copies = list(located.copies)
    assert [wf.read_sums(s, copies).ok for s in sums] == [True] * len(sums)
    assert all(a <= b for a, b in zip(times, ended))
    assert closed == [sender]


closed: list[FakeSender] = []


class Closing:
    def __init__(self, sender: FakeSender) -> None:
        self.sender = sender
        self.size = sender.size

    def receive(self):
        self.sender.receive()

    def read(self, region):
        return self.sender.read(region)

    def close(self):
        closed.append(self.sender)


def test_a_failed_capture_still_releases_the_receiver(monkeypatch):
    closed.clear()
    sender = FakeSender([frame(100, 30)])
    monkeypatch.setattr(wf, "GlSender", lambda name: Closing(sender))

    def broken(*args, **kwargs):
        raise RuntimeError("sender changed")

    monkeypatch.setattr(wf, "capture_camera", broken)
    with pytest.raises(RuntimeError, match="sender changed"):
        wf.capture_spout("Arena", None, 0.1)
    assert closed == [sender]


def test_a_spout_poll_that_finds_nothing_does_not_sleep_a_millisecond(monkeypatch):
    slept: list[float] = []
    monkeypatch.setattr(wf.time, "sleep", slept.append)
    sender = FakeSender([frame(100, 30)])
    monkeypatch.setattr(wf, "LOCATE_S", 1.0)
    monkeypatch.setattr(wf, "GlSender", lambda name: Closing(sender))
    wf.capture_spout("Arena", None, 0.01)
    assert slept and set(slept) == {0.0}


def test_empty_spout_polls_keep_a_gap_that_a_timed_interval_allows(monkeypatch):
    sender = FakeSender([frame(100, 30)])
    monkeypatch.setattr(wf, "GlSender", lambda name: Closing(sender))
    times, _sums, polls, _ended, _located = wf.capture_spout("Arena", None, 0.02)
    gaps = [b - a for a, b in zip(polls, polls[1:]) if a not in times]
    assert gaps and min(gaps) >= wf.SPOUT_POLL_GAP_S
    assert wf.SPOUT_POLL_GAP_S + 0.00063 < 0.1 / 60


def spout_run(monkeypatch, capsys, result, *extra) -> tuple[int, str, str]:
    seen = []

    def fake(sender, region, seconds):
        seen.append((sender, region, seconds))
        return result

    monkeypatch.setattr(wf, "capture_spout", fake)
    code = wf.main(
        ["--fps", "30", "--refresh-hz", "60", "--seconds", "9"]
        + ["--spout", "Arena - Screen 2", *extra]
    )
    assert seen == [("Arena - Screen 2", None, 9.0)]
    out, err = capsys.readouterr()
    return code, out, err


def test_main_judges_a_spout_capture_as_a_dxcam_one(monkeypatch, capsys):
    code, out, _ = spout_run(
        monkeypatch, capsys, dxcam_capture(), "--min-boundaries", "5"
    )
    assert code == 0
    assert json.loads(out)["verdict"] == "clean"


def test_main_reads_a_sender_on_a_moving_clock_only_when_told(monkeypatch, capsys):
    told = []
    real = wf.analyse

    def spy(*args, **kwargs):
        told.append(kwargs["moving_clock"])
        return real(*args, **kwargs)

    monkeypatch.setattr(wf, "analyse", spy)
    spout_run(monkeypatch, capsys, dxcam_capture())
    spout_run(monkeypatch, capsys, dxcam_capture(), "--moving-clock")
    assert told == [False, True]


def test_main_names_the_sender_when_no_copy_shows(monkeypatch, capsys):
    code, out, err = spout_run(monkeypatch, capsys, ([], [], [], [], None))
    assert code == wf.EXIT_NOTHING_DECODED
    assert "found on sender 'Arena - Screen 2' in" in err
    assert json.loads(out)["located"] is None


def test_a_spout_capture_failure_is_a_capture_failure(monkeypatch, capsys):
    def fake(sender, region, seconds):
        raise RuntimeError("no Spout sender 'Arena - Screen 2'; listed: []")

    monkeypatch.setattr(wf, "capture_spout", fake)
    code = wf.main(["--fps", "30", "--refresh-hz", "60", "--spout", "Arena - Screen 2"])
    assert code == wf.EXIT_FAILED
    assert "no Spout sender" in capsys.readouterr().err


def test_locked_is_refused_with_spout(capsys):
    with pytest.raises(SystemExit) as stop:
        wf.main(["--fps", "30", "--refresh-hz", "60", "--locked", "--spout", "A"])
    assert stop.value.code == 2
    assert "--locked" in capsys.readouterr().err
