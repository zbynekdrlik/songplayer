---
paths:
  - "crates/sp-server/src/obs/**"
  - "crates/sp-server/src/obs_bridge.rs"
  - "crates/sp-server/tests/common/mod.rs"
  - "crates/sp-server/tests/obs_reconnect.rs"
  - "crates/sp-server/tests/fake_obs_handshake.rs"
  - "crates/sp-server/src/playback/ndi_health.rs"
  - "crates/sp-server/src/playback/ndi_health_expect*.rs"
  - "crates/sp-server/src/playback/ndi_health_log.rs"
  - "crates/sp-server/src/playback/ndi_health_tests*.rs"
  - "crates/sp-server/src/playback/startup_pipelines.rs"
  - "crates/sp-server/src/playback/ndi_discover*.rs"
  - "crates/sp-core/src/program_ndi*.rs"
  - "e2e/health-ndi.spec.ts"
  - "crates/sp-ndi/src/source_finder*.rs"
  - "crates/sp-server/src/api/program_tests_ndi.rs"
  - "e2e/post-deploy.spec.ts"
  - "e2e/ndi-health-gate.ts"
  - "e2e/ndi-health-gate.spec.ts"
  - "e2e/post-deploy-dabing.spec.ts"
  - "e2e/post-deploy-av-sync.spec.ts"
  - "e2e/av-sync-gate.ts"
  - "e2e/av-sync-recorder*.ts"
  - "e2e/av-sync-evidence.ts"
  - "e2e/obs-driver.ts"
  - "crates/sp-recorder/**"
  - "crates/sp-ndi/src/capture.rs"
  - "scripts/av_sync_check.py"
  - "scripts/av_sync_drift.py"
  - "scripts/av_sync_warp.py"
  - "scripts/tests/test_av_sync_check.py"
  - "scripts/tests/test_av_sync_warp.py"
  - "scripts/tests/test_av_sync_profile.py"
  - "scripts/tests/test_av_sync_settle.py"
---

# OBS ↔ NDI health, the `SP-program` receiver, the post-deploy A/V gate

The full text of this rule is in `.claude/rules-reference/obs-ndi-health.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 5: The one NDI sender is `SP-program` (#221 lane 3)
- 35: `/api/v1/ndi/health` = the playlist pipelines' health
- 57: `SP-program` expects a receiver while a source is on program
- 78: `SP-program` must be DISCOVERABLE, not only fed (#305 item 3)
  - 80: What the finder can and cannot see (#309, measured on resolume-snv 12.11.2026).
    - 103: PP 11.11.2026: after a NIC drop the sender, its data port 5961 and its frame counters lived on, receivers already connected kept the count…
    - 111: `sp-ndi` `source_finder.rs`: `NdiSourceFinder` + `RealNdiSourceFinder`, ONE `NDIlib_find_create_v2` instance (`show_local_sources = true`)…
    - 119: `playback/ndi_discover.rs` (pure, mutation-gated; the task and the log lines `mutants::skip`; #357: its finder follows the NDI span, and…
    - 135: #357: a listing in a Dante subnet (`dante_guard::global().subnets()`) is a FAULT, never `discoverable`
    - 152: Served as `ndi.discoverable {state, since_ms, seen_at_ms, read_at_ms, address, on_dante, reads, misses, expected, reason}` on `GET…
    - 160: The dashboard (#357): the HealthBar's red `health-ndi` segment while `ndi.discoverable.state` is `on_dante_network` ("NDI: SP-program na…
    - 168: The post-deploy gate's `programReceiverVerdict` requires `ndi.discoverable.state === "discoverable"` (`on_dante_network`, `starting`…
    - 178: `degraded_reason` can now be non-null with `source: null` (nothing on program, the source still not findable): a reader of the program API…
    - 181: Known limit, for the box acceptance: an in-process finder may be answered from the runtime's own registry rather than the OS mDNS view.
    - 185: Tests: `ndi_discover_tests.rs` (name, Dante, the listing chosen — any Dante entry —, the grace and the 3-read loss on the monotonic clock…
- 193: `SP-program`'s port is pinned across a restart (#196)
- 227: The cutover (0.71.0-dev.16) — what a deploy of lane 3 changes outside SongPlayer
- 259: One restart per push (#196 round 2)
- 269: No OBS on resolume-snv (#415, the owner 22.12.2026)
- 277: #410 deleted the #213 remote control's path through the OBS client
- 285: Mutation gate: `obs/**` is EXCLUDED
- 293: E2E dark gate (post-deploy suite) — on `SP-program` (#127, #221 B4 step 6)
- 298: cg OBS's program is NOT read any more (#221 L6)
- 324: Reading the health snapshot's `state` — `Playing` already means "on program" (#154)
- 335: Post-deploy A/V gate (#147) — lipsync + audio dropouts on the REAL output
  - 337: Rule: no change to decode, pacing, the mixer, NDI or the audio path merges unless this gate is green.
    - 345: **Where it runs:** `e2e/post-deploy-av-sync.spec.ts`, inside the E2E job's "Feature-level Playwright (post-deploy spec)" step…
    - 356: The recorder (#415): `sp_program_recorder`, crate `crates/sp-recorder` (placement by stamp, the counts, Dante, what it cannot see, why a true zero reads −17 to −24 ms)
    - 415: Takes (max 3): what is repeated and what never
    - 430: Evidence of a take that did not pass (a public artifact)
    - 437: `afterAll`
    - 442: **Original sidecars:** `/api/v1/playlists/{id}/videos` has NO `file_path`.
    - 447: **Analysis:** `scripts/av_sync_check.py` runs under the gate's OWN venv (`SP_AVSYNC_PYTHON` =…
    - 542: ffmpeg window decode: `-copyts` with `-ss`/`-t` as INPUT options (before `-i`).
    - 552: Never hardcode the AAC priming subtraction.
    - 557: **Verdict / exit:** - `pass` (0): |A/V − expected| ≤ 20 ms and 0 dropouts. - `fail` (1): over 20 ms or any dropout. - `cannot_measure` (2): low…
    - 562: **Reading the output:** the CI log shows the full JSON and one line: `AV-SYNC status=… analysed_from_s=… av_ms=… audio_corr=… rate_ppm=……
    - 603: Clock-rate drift is COMPENSATED before the audio verdict (#147, `av_sync_warp.py`).
    - 636: Per-segment profile — drift vs jump (diagnostics only, #147).
    - 734: **Tested:** the pure functions are covered by pytest on synthetic click-train plus flash-frame fixtures in Eval Checks (numpy only). - The…
    - 777: **Blind spot:** the reference is the sidecar pair itself.
    - 779: Unverified until the first box run:
    - 784: **Do not "fix" a red gate** by raising 40 ms, lowering 0.9/0.95, or skipping on exit 2.
- 787: The A/V gate's playlist (#285, 1.11.2026)

<!-- rules-split 593c5245 17bfae39 5edf5b42 9ce6bc9e a2f2de0c 9b212fd3 82bfb0f7 ed83a008 c394a9a8 932870e4 8c236950 21f37679 -->

## Newest sections, in full

## Post-deploy A/V gate (#147) — lipsync + audio dropouts on the REAL output

**Rule: no change to decode, pacing, the mixer, NDI or the audio path merges
unless this gate is green.** The owner saw a major lipsync regression while
every other gate was green. This gate is the one that measures a real output
end to end. Until #221 B4 step 6 that was what the wall took (cg OBS's
program); since #221 lane 3 it records SongPlayer's PROGRAM, `SP-program`,
the output every consumer takes, and since #415 with its own recorder, so no
OBS takes part.

[… the earlier parts of this section are in the reference file]

- **Clock-rate drift is COMPENSATED before the audio verdict (#147,
  `av_sync_warp.py`).** SongPlayer's genlocked output and the OBS audio clock
  that recorded the program until #415 ran at slightly different rates (the
  recorder has no clock of its own: a rate read now is SongPlayer's). Push run
  36081072389 recorded the ORIGINAL with a perfectly smooth +16.8 ppm walk:
  −3.35 → +12.43 samples at 48 kHz over 19.6 s, local corr 0.985–0.999, no
  steps. Correlated at ONE lag, those 0.33 ms decorrelate everything above
  ~1 kHz at SR 8 kHz: corr 0.84 → `cannot_measure`, and the fixed-lag scan
  reads 89 "glitches". The playback was fine. So `analyze_audio` works like
  this:
  - It keeps the global lag.
  - It fits `deviation(i) = a + b·i` over 0.25 s windows. Each window gets a
    normalized xcorr searched ±50 ms, and the peak is refined by sinc
    interpolation to 1/64 sample.
  - When |rate| ≤ 200 ppm AND the max window residual ≤ 0.5 ms, it resamples
    the original onto the recording with a Blackman-windowed sinc. It never
    uses `np.interp`: linear interpolation attenuates the band the gate
    checks.
  - corr, the dropout scan and the glitch scan then run against that WARPED
    original. `audio.offset_s` (and so `av_ms`) is the fitted offset at the
    recording's MIDPOINT, which matches the picture's global alignment.
  - A step/slip (it cannot fit a line), > 200 ppm, or < 8 measurable windows
    stays UNWARPED. The old one-lag analysis then decides, and
    `rate_ppm`/`fit_residual_ms` are reported as the fault sign. A real
    resync still fails.
  - JSON: `audio.rate_ppm`, `fit_residual_ms`, `fit_windows`, `warped` and
    `corr_unwarped`.
  - Offline on the evidence take: corr 0.833 → 0.996, glitches 99 → 0, rate
    +16.68 ppm, residual 0.007 ms.
  - Thresholds are UNCHANGED: 0.9, 0.8, the dropout rules and 40 ms.
  - Tests: `test_av_sync_warp.py`. It uses an ANALYTIC tone-sum original, so
    a drifted recording is exact at every sample and independent of the warp
    under test. Never build a drift fixture with the warp itself.
- **Per-segment profile — drift vs jump (diagnostics only, #147).** One
  whole-take A/V number cannot tell a clock that drifts from a resync that
  jumps. Release run 36068121677 read av_ms 60.5, corr 0.899 and glitches
  only from 12.5 s. The JSON therefore carries two extra fields:
  - `segments` (`segment_profile` in `av_sync_check.py`): one row per 2 s
    window of the recording. Each row has:
    - `t_s` / `t_end_s`: the window, in recording time;
    - `audio_offset_s` + `audio_corr`: that window's audio cross-correlated
      against the original, searched ±300 ms around the global audio offset;
    - `video_offset_s` + `video_match` + `video_contrast` +
      `video_plateau_ms`: the same global video alignment, restricted to the
      window's frames, ±300 ms around the global video offset;
    - `video_ok`: contrast ≥ 0.002 AND a plateau no wider than 1.5 frames
      of the COARSER frame clock (source or recording). A 60 fps source
      recorded at 30 fps resolves only 33 ms, so the limit is 50 ms, not
      25 ms. A still or nearly static shot fails it: with a flat curve, or
      a wide plateau whose edges drop only at the search limits (e.g.
      233 ms), the window's video offset is just the plateau centre. That
      can be tens of ms off, so its `av_ms` is not a measurement;
    - `av_ms` and `errors` (why a side is `null` there: silence, no frames,
      no shift).
  - `drift` (`drift_and_step` in `av_sync_drift.py`): fitted over the GOOD
    windows (`windows_used` of `windows_total`). A good window has
    `audio_corr ≥ 0.8` and `video_ok`.
    - `drift_ms_per_10s` is the least-squares slope of `av_ms`.
    - `max_step_ms` is the largest `av_ms` change between neighbouring good
      windows. `step_gap_s` is `[end of the earlier, start of the later]`
      window, and `step_at_s` its middle.
      - A zero-width gap means the jump is on that window boundary. A jump
        inside a window lands on one side of it.
      - A gap one window wide means the straddling window was excluded.
      - A wider gap means several windows were excluded: the jump is
        somewhere inside the gap, not necessarily at its middle.
    - `outlier_steps` counts the LASTING outlier steps. An outlier step is
      ≥ 20 ms and ≥ 3× the median step. It is lasting unless an adjacent step
      undoes it (their sum is < half of it): the two edges of a one-window
      spike cancel.
    - The fit gets its own step term there (`step_modeled: true`) only when
      that step is the ONE lasting outlier and each side keeps ≥ 2 good
      windows. The fit is `level + slope·t + step·[t ≥ t_k+1]`, with the
      slope fitted jointly. Results:
      - A drift followed by ONE resync reads its own slope plus the step,
        e.g. −5 ms/window with a pull-back reads −25 ms/10 s. This is the
        typical fault shape, a one-cycle sawtooth.
      - A jump next to one bad window is still a jump.
      - A steady drift (equal steps) and a one-window spike, anywhere
        (including next to an end window), are never split.
      - **`outlier_steps ≥ 2`** (two resyncs: out and back, same direction,
        or periodic) means no step is modelled, and the slope is NOT a clock
        drift. Out and back reads ≈ 0, and two same-direction jumps read
        ~+80 ms/10 s. Read the per-window `av_ms`.
    - A jump in the first or last good window cannot be modelled. It shows
      as `max_step_ms`, and it bends the slope.
    - A resync close to the 20 ms floor reads bimodally under per-window
      noise. With ±5–7 ms, a −5 ms/window drift plus a 30 ms pull-back
      (a raw step of 25 ms) is modelled in ~75–85 % of takes. Otherwise it
      reads ≈ −4 instead of −25 ms/10 s. Near the floor, read the rows.
    - `coverage_low: true` means fewer than 70 % of the windows are good.
      The fit then describes only part of the take.
  - How to read it:
    - **Steady drift** (an unsynchronized clock, #148 / #55): a slope, small
      equal steps, `step_modeled: false`. 50 ms over 20 s reads ≈ 25 ms/10 s.
    - **Jump / resync:** `step_modeled: true`, `max_step_ms` ≈ the jump at
      `step_at_s`, slope ≈ 0.
    - **Constant offset** (e.g. a fixed latency): slope ≈ 0, no step, every
      window's `av_ms` ≈ the global one.
    - **A window with low `audio_corr`** is either where the audio itself
      changed (glitches, a gap: compare its `t_s` with `glitch_times_s`) or
      a drift fast enough to smear the window (next point). Its raw
      `av_ms` is still in `segments`: when `coverage_low` is set or the low
      windows sit at one end, read their `av_ms` trend. The fit leaves them
      out, so a drift that STARTS mid-take can read "no drift, no step" over
      the good windows alone.
  - Per-window `av_ms` jitters by a few ms when the picture has few cuts:
    a 2 s window has far fewer frames than the whole take. Read a trend
    over several windows, not one window.
  - **Limit, measured on the pytest fixture (25.9.2026):** a drift smears
    the alignment inside ONE 2 s window by ±(ppm × 1 µs). How much smear
    the per-window correlation survives depends on how high the audio's
    energy goes. Values are median window corr and good windows of 10:
    - white noise up to 4 kHz: 50 ppm → 0.83 (6), 100 ppm → 0.62 (0);
    - noise up to 2 kHz: 100 ppm → 0.86 (10), 200 ppm → 0.68 (0);
    - noise up to 1 kHz: 200 ppm → 0.90 (10), 300 ppm → 0.82 (8),
      500 ppm → 0.61 (0);
    - noise up to 500 Hz: 500 ppm → 0.87 (10).

    Whenever windows are used, the slope is right: e.g. 1 kHz at 300 ppm
    reads 3.0 ms/10 s. The pytest
    `test_a_realistic_clock_drift_on_music_band_audio` pins 1 kHz at
    100 ppm.

    Music at 8 kHz carries most of its energy below 1 kHz. A clock error of
    a few hundred ppm can still push bright material under 0.8. `drift` then
    stays `null` (or `coverage_low`) instead of fitting a slope through
    windows that do not match. Read the raw per-window `av_ms` then.
  - The verdict and its thresholds do not read these fields. A profile
    error is reported as `drift.error` and on stderr, and never moves the
    verdict.
- **Tested:** the pure functions are covered by pytest on synthetic click-train
  plus flash-frame fixtures in Eval Checks (numpy only).
  - The segment profile (`test_av_sync_profile.py`) uses bass-band noise and
    a moving picture. It covers:
    - drift, a jump, in-sync, and a realistic 100 ppm drift on 1 kHz audio;
    - drift + resync, two resyncs (`outlier_steps` 2), spikes, and the
      end-window guards;
    - an excluded low-corr window, and coverage;
    - still and nearly static windows (not `video_ok`);
    - 60 fps (doubled and real) and 24 fps sources recorded at 30 fps
      (`video_ok`).
  - The recorder: `cargo test -p sp-recorder` (placement, counts, downscale,
    file, report). The gate's own decisions (`av-sync-recorder.spec.ts`,
    `av-sync-gate.spec.ts`, `av-sync-evidence.spec.ts`) run in the mock suite.
  - The settle (`test_av_sync_settle.py`, #268) covers:
    - the analysed part and its frames;
    - a take whose first 30 s slew at −1000 ppm passes from 30 s and reads
      `cannot_measure` whole;
    - the `settle` rows;
    - the slew note: named at 1000 ppm, not for a step, a warpable rate or
      no fit;
    - `main`'s option.

    Its analytic original is MUSIC-band (60–1000 Hz). At 1000 ppm a flat
    60–3400 Hz band puts 0.25 s windows at corr 0.58–0.70, on the warp's 0.6
    floor, which no recorded take does (0.98–0.995).
  - `scripts/tests/conftest.py` puts `scripts/` on `sys.path`, as on the
    box, so a script's sibling import (`av_sync_check` → `av_sync_drift`)
    resolves when a test loads the script by file path.
  - The ffmpeg I/O layer is untested in CI by design, because that job has no
    ffmpeg. It was checked locally against ffmpeg-muxed mkv and mp4 AAC
    "recordings" with known offsets (+120 → 116, 0 → −3/−4, −80 → −83 ms,
    and an 85 ms zeroed stretch → a dropout), with both ffmpeg 6.1 and the
    BtbN master build.
  - The real ffmpeg path of the profile was checked locally (ffmpeg 6.1,
    25.9.2026). The original was a testsrc2 1920×960 at 25 fps plus pink
    noise low-passed to 1.5 kHz. The recording was an mkv letterboxed to
    1080 at 30 fps, AAC, whose audio jumps +60 ms at rec 12 s. The result:
    - windows 1–6 read −17.0 ms and 7–10 read +43.0 ms;
    - every window had corr ≥ 0.98 and a 6 ms video plateau;
    - `max_step_ms=60.0 step_at_s=11.979 step_modeled=true`, drift 0.0;
    - the whole-take verdict was `cannot_measure` (corr 0.596), as on the
      release run.
- **Blind spot:** the reference is the sidecar pair itself. An offset baked
  into the sidecars at download/normalize time is invisible to this gate.
- **Unverified until the first box run:** the thresholds (0.95 match, 0.002
  contrast) have not been measured with the global method on a real OBS
  recording. Static overlays in the sp-slow scene (title text, logos) lower
  the match. Read the first run's `AV-SYNC` line before trusting a red or a
  green.
- **Do not "fix" a red gate** by raising 40 ms, lowering 0.9/0.95, or skipping
  on exit 2. Find what moved the audio or the picture.

## The A/V gate's playlist (#285, 1.11.2026)

The gate compares the program with the song's original sidecars, so it plays a
scene whose playlist has no gain or enabled EQ band (`pickFlatAudioScene`,
`e2e/obs-baseline-scene.ts`: `sp-slow`, `sp-worship`, `sp-presence`, then any
other flat one). The operator's ytslow at -21 dB + high-pass read as
`audio_corr` 0.669, `glitches` 396 of 400. The gate never changes his settings.
