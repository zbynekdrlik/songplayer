"""What a recording in perfect sync reads (#415).

``video_offset`` centres the plateau of the shifts at which the recording still
matches the original. A picture is on screen for a whole frame time, so a
recording in sync does not read 0: about -17 ms at 30 fps, -20 to -22 ms at 24
and 25 fps. The reading depends on the song (its rate, the blend of a rate the
grid does not divide), so it is not a constant. ``shown_pictures`` builds the
pictures the pacer shows for sound that is in sync, and the caller measures
them exactly as the recording. The difference is the error.
"""

from __future__ import annotations

import numpy as np

SLOT_S = 1.0 / 30.0  # SP-program's grid
# ``pacer_due.rs`` ROUNDING_100NS: a picture is due up to 1 ms before its time.
ROUNDING_S = 0.001
# ``pacer_blend.rs`` BLEND_DEAD_BAND_100NS.
BLEND_DEAD_BAND_S = 0.002


def shown_pictures(
    orig_frames: np.ndarray, orig_pts: np.ndarray, times: np.ndarray
) -> np.ndarray:
    """The picture the pacer shows at each media time in ``times``.

    The newest one due, blended toward the next one when the distance between
    the two lies strictly inside one to two slots (``is_blended_gap``).
    """
    frames = np.asarray(orig_frames, dtype=np.float64)
    pts = np.asarray(orig_pts, dtype=np.float64)
    times = np.asarray(times, dtype=np.float64)
    last = len(pts) - 1
    gap = np.append(np.diff(pts), np.inf)
    blended = (gap > SLOT_S + BLEND_DEAD_BAND_S) & (
        gap < 2 * SLOT_S - BLEND_DEAD_BAND_S
    )

    due = np.clip(np.searchsorted(pts, times, side="right") - 1, 0, last)
    early = np.clip(np.searchsorted(pts, times + ROUNDING_S, side="right") - 1, 0, last)
    shown = np.where(blended[due], due, early)

    into = times - pts[shown]
    weight = np.where(
        blended[shown] & (into >= BLEND_DEAD_BAND_S), into / gap[shown], 0.0
    ).reshape(-1, *[1] * (frames.ndim - 1))
    following = np.minimum(shown + 1, last)
    return frames[shown] * (1.0 - weight) + frames[following] * weight
