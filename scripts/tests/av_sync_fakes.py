"""The picture side of a take whose picture and sound agree (#415), for the
tests that replace ``av_sync_check._measure_video``."""

import numpy as np
from av_sync_expected import shown_pictures

FPS = 30.0
SONG_S = 61.0


def in_sync_video(avs, audio_s: float, start_s: float, end_s: float) -> dict:
    """What ``_measure_video`` answers for a recording from ``start_s`` to
    ``end_s`` that shows what the pacer shows at the sound's media time
    (``audio_s`` = the recording's 0 in the song)."""
    rng = np.random.default_rng(5)
    pts = np.arange(int(SONG_S * FPS)) / FPS
    speed, phase = rng.uniform(0.3, 3.0, (24, 1)), rng.uniform(0, 6.28, (24, 1))
    level = np.sin(speed * pts * 2.0 + phase)
    frames = (128.0 + 100.0 * level.T).reshape(len(pts), 4, 6)
    rec_pts = np.arange(int(start_s * FPS), int(end_s * FPS)) / FPS
    rec = shown_pictures(frames, pts, rec_pts + audio_s)
    read = avs.video_offset(rec, rec_pts, frames, pts, center_s=audio_s)
    return {
        "frames": len(rec_pts),
        "_offset_exact": read["offset_s"],
        "_match_exact": read["match"],
        "_contrast_exact": read["contrast"],
        "_frames": (rec, rec_pts, frames, pts),
    }
