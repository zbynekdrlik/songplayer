---
paths:
  - "crates/sp-server/src/stems/**"
  - "crates/sp-decoder/src/audio/stem_mix*.rs"
  - "crates/sp-decoder/src/peak_limiter*.rs"
  - "crates/sp-decoder/src/audio/symphonia_reader*.rs"
  - "crates/sp-decoder/src/split_sync*.rs"
  - "scripts/stem_worker.py"
  - "crates/sp-server/src/embedded_scripts.rs"
  - "scripts/tests/test_stem_*.py"
  - "scripts/tests/stem_fakes.py"
---

# Karaoke stem separation (#14) — separator choice, gotchas, architecture

Karaoke mode lowers or isolates vocals during playback by mixing two ML-separated
stems into the wall's NDI audio. Stems are generated once, in the background, and
stored next to the mix sidecar.

The full text of this rule is in `.claude/rules-reference/karaoke-stems.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 9: Separator: Mel-Band RoFormer "Kim" (`vocals_mel_band_roformer.ckpt`, MIT)
- 32: Gotchas (measured, do not relearn the hard way)
- 53: #184 — the peak limiter after the sum (`sp-decoder/src/peak_limiter.rs`, was a clamp at ±1.0)
  - 61: **Ceiling 0.98** (−0.18 dBFS). It is stereo-linked: one gain per frame, from the frame's highest |sample|.
  - 63: Instant attack, no lookahead.
  - 68: **Release.** The REDUCTION (`1 − gain`) decays by `1 − 1/(0.050 s · rate)` per frame.
  - 72: **The ceiling is exact.** Each scaled sample is clamped to ±0.98: the f32 gain alone (`1 − (1 − 0.98/peak)`) left about one over in four a…
  - 76: **Bit-identical at rest.** A gain of exactly 1.0 gives `x · 1.0 = x`.
  - 82: **State.** A field of the reader, so it carries across blocks.
  - 84: **On the box:** the 1 Hz `stem-mix level` line ends with `limited=N`, the frames scaled since the song opened.
  - 91: Why it is not under `audio/`.
  - 113: **Tests.** A test that wants the reader's output to EQUAL its gain must use a signal under the ceiling (the ramp tests read it off 0.5 and…
- 120: #184 G5 — bounded audio read-ahead (any read-ahead = fader latency)
  - 137: The deadline is the decoder's `audio_lead_ms`, so the DECODER's share of the fader latency depends on the path (#148 v4):
  - 161: The audio's end (#257): `SplitSyncedDecoder::audio_ended`.
- 179: #184 round G2 — each reader FAMILY owns its memory; NO global "active kind" (SUPERSEDES round G1)
- 211: #184 round G — ONE mixer console (SUPERSEDES the karaoke-MODE model below)
  - 217: Model = `sp_core::mixer_model`
  - 232: Live control = `stems::control::MixControl`
  - 239: API = `GET/PATCH /api/v1/mix`
  - 244: UI = `components/live_mixer.rs`
  - 251: Everything below is the pre-round-G history; read it for the #186 seam mechanics but treat…
  - 255: Round-G gotchas (cost a review round):
- 267: Architecture
  - 269: #186 — MODES ARE LIVE GAIN PRESETS, NEVER A REOPEN. The mixer opens every stream that exists ONCE; a preset change only writes gain atomics.
  - 279: Mixing (`sp_decoder::StemMixReader`, `audio/stem_mix.rs`)
  - 289: Live control (`crate::stems::control::KaraokeControl`)
  - 299: Reader seam (`crate::stems::reader::open_audio_stream`)
  - 306: Modes (`sp_core::playback::KaraokeMode`):
  - 309: Priority regime (#162, `lyrics/heavy_plan.rs`) — superseded the idle-only gate.
  - 326: CPU-plan timeouts are ×4 the GPU-sized base (#162, `heavy_step_timeout` in `heavy_plan.rs`).
  - 341: #171 SUPERSEDES the ×4 whole-song ceiling for ISOLATION + SEPARATION with a RESUMABLE + STALL-based timeout (mtl KEEPS the ×4…
  - 397: Sequential heavy-step guard (#162 07:40 crash, `lyrics/heavy_slot.rs`) — the box must NEVER be overloaded.
  - 421: Heavy-slot priority — a dub job preempts a background separation (#184 G0.1, `lyrics/heavy_slot.rs` + `stems/worker_yield.rs`).
  - 444: In-use-first tiered queue (#195, `db/models_stems_priority.rs` + `stems/queue_tiers.rs`).
  - 475: Worker (`crate::stems::StemWorker`)
  - 483: Mid-job abort watcher (#161, `idle_gate_abort.rs`) — GPU jobs only (#162):
  - 490: Duration cap (`STEM_MAX_DURATION_MS`, `stems/worker.rs`) — cap history 15 → 120 min.
  - 519: **DB (V24):** `videos.{vocals_file_path, instrumental_file_path, stem_status, stem_attempts, stem_next_attempt_at}`.
  - 523: **API:** `GET/POST /api/v1/karaoke` → `EngineCommand::SetKaraoke` → `PlaybackEngine::set_karaoke` (write the live gain atomics via the…
- 528: Per-song stems state contract (#177) — #181 D2 MUST keep it
  - 534: State enum (`db::models_stems::StemsState`, pure `stems_state_of`):
  - 547: **Now-playing source:** `now_playing::global()` (a process-global registry the engine writes on `Started`, clears on Stop — a Pause KEEPS…
  - 554: **Videos payload:** `Video.stems_state` is additive + `#[serde(default)]`; populated by `api/videos.rs` (NOT `row_to_video`) from…
  - 558: **Enqueue:** `POST /api/v1/stems/{id}/enqueue` (`models_stems::enqueue_stems`) resets the row to eligible (`stem_status=NULL, attempts=0…
  - 563: **UI gate:** the mode `<select>` + vocal-gain slider are `disabled` unless the selected song's `stems_state == "ready"`; the enqueue button…
- 568: Mutation gotchas for the mixer (learned #186)
  - 572: A reader CHOICE that only differs by TYPE is not observable through `AudioStream`
  - 585: An even-division ramp can't distinguish snap-comparison mutants.
  - 590: A sentinel-value mutant needs a test at the COLLIDING value (#177).
  - 597: A boolean-operator mutant in a FILTER predicate needs a row where inclusion hinges on THAT operator (#177).
- 607: Reading the live stems queue on win-resolume (no sqlite3 on the box)
- 627: Re-measuring a separator candidate (dev2)
- 635: #168 — bounding the separation child's page-fault storm (retained mimalloc heap)
  - 646: The venv interpreter is an APP-OWNED COPY, never the system exe.
  - 659: The MIMALLOC env trio (`heavy_alloc_env.rs`), applied to the SEPARATION child only
  - 669: `mimalloc.dll`, NOT `mimalloc-override.dll`.
  - 684: Reading `heavy child faults/s`.
- 694: #207 — streaming separation (memory is O(segment), never O(video))
  - 696: **The cap.** The separation child runs inside a per-child Windows Job Object with `JOB_OBJECT_LIMIT_PROCESS_MEMORY` = **10 GiB**…
  - 704: Why whole-video arrays failed every video longer than ~35 min.
  - 720: Now (`scripts/stem_worker.py`; the header read, the window read and the overlap-add are `scripts/audio_window.py`'s since the #233 release…
  - 751: Rule: never load the whole mix or build a whole-length output array in the heavy child.
- 759: Publishing a stem SongPlayer holds open (#207, `win_replace`)
- 796: Audio readers after a seek: the first sample IS the target (#148 v3)
  - 807: **Where the trim lives:** `symphonia_reader.rs` — `seek` stores `skip_frames` via the pure `seek_start(required, actual, position_ms, tb)`…
  - 813: Seek with `SeekTo::TimeStamp`, never `SeekTo::Time`.
  - 819: `StemMixReader` has no trim of its own
  - 823: Don't label with `actual_ts` instead of trimming
  - 825: Tests use sample-index ramps
  - 832: A real symphonia FLAC seek never needs a trim longer than one packet, so the multi-packet path is unit-tested by arming `skip_frames`…

<!-- rules-split 041d0b04 7ca18ec8 63fd6c6a 9ce6bc9e 0e195149 8ae27c47 300e31ed 695638ab 101a8ba3 759e1359 a51cfef3 112d28a7 4327b2a5 6f9c5fd2 56ddb211 a7a6c7c4 a0909c5c 94ac24e0 a484f554 f63b9782 61be4899 bf888419 8f48b4e2 44c21cd4 12ed984e a4fead50 db439940 f2014a5c 1b7377e0 4cde003c 759d54be 30ed41aa 84becf01 ce227373 9c05613b 7f58426e -->

## Newest sections, in full

## #168 — bounding the separation child's page-fault storm (retained mimalloc heap)

[… the earlier parts of this section are in the reference file]

- **The venv interpreter is an APP-OWNED COPY, never the system exe.** On the box
  `lyrics_venv\Scripts\python.exe` is CPython's venv REDIRECTOR; the process that
  actually runs torch is the shared `C:\Program Files\Python312\python.exe`. You
  must NEVER patch/inject the system exe (six other processes share it). Instead
  `bootstrap_venv_exe.rs` copies `python.exe` + `python3*.dll` + `vcruntime140*.dll`
  from `pyvenv.cfg`'s `home` INTO `Scripts\` (the pre-3.7.2 "copies" layout, which
  CPython's getpath still honours via `pyvenv.cfg`), replacing the redirector, then
  runs `minject --force --inplace` on that copy. It runs from `bootstrap.rs` after
  `is_ready`, is idempotent (an already-injected interpreter is left untouched —
  re-copying a pristine exe over an injected one would wipe the injection every
  boot), and is WARN-and-continue (a missing DLL / failed inject never blocks the
  bootstrap; the child just runs unretained).

- **The MIMALLOC env trio (`heavy_alloc_env.rs`), applied to the SEPARATION child
  only** (next to `gpu_policy::env_for_child` in `stems/separator.rs`; the dub
  child is light, the mtl venv untouched): `MIMALLOC_PURGE_DELAY=-1` (never
  decommit freed pages back to the OS — the load-bearing knob; `0` brings the
  storm back), `MIMALLOC_ARENA_EAGER_COMMIT=1`, `MIMALLOC_RESERVE_OS_MEMORY`
  (reserve+commit one arena up front so the first-touch fault cost is paid ONCE;
  #168 shipped 4 GiB, the `heavy_alloc_reserve_gib` default is 2 GiB since #207).
  Fits under the 10 GiB per-child Job Object cap; numerically invisible to the
  model. These are env NO-OPS unless the interpreter carries the mimalloc override.

- **`mimalloc.dll`, NOT `mimalloc-override.dll`.** The CMake **Release** output of
  the shared override target at the pinned tag (v2.2.7) is `mimalloc.dll`
  (`mi_libname = "mimalloc"`), which is ALSO minject's DEFAULT injection target.
  The CI `build-tauri` step builds it from the pinned tag with
  `-DMI_OVERRIDE=ON -DMI_BUILD_STATIC=OFF -DMI_BUILD_OBJECT=OFF -DMI_BUILD_TESTS=OFF`
  and stages `mimalloc.dll` + the repo's prebuilt `bin/mimalloc-redirect.dll` +
  `bin/minject.exe` into `src-tauri/resources/mimalloc/`; `bundle.resources`
  ships them next to the app's exe (`resources\mimalloc\`; `MediaPlayer.exe`
  since #361), where the bootstrap resolves them from `current_exe()`'s dir
  (sp-server is embedded in the app's exe, so `current_exe()` IS it, whatever
  its name). Re-pin: list
  `microsoft/mimalloc` v2.2.x tags, then READ that tag's `CMakeLists.txt`
  (`mi_libname`) + `bin/readme.md` (minject default) — the DLL name is not a
  constant to assume.

- **Reading `heavy child faults/s`.** `heavy_faults.rs` samples the heavy child's
  cumulative `PageFaultCount` (`GetProcessMemoryInfo`) every 5 s and logs
  `heavy child faults/s=N (pid …)`; the sampler is spawned by
  `heavy_slot.rs::assign_child_job` and aborted by the `ChildJobGuard`'s Drop when
  the child exits. The counter reads the RIGHT process only BECAUSE the venv now
  spawns the real interpreter (not the redirector). Acceptance: during a cpu-idle
  separation this line — and `Get-Counter '\Process(python*)\Page Faults/sec'` —
  should read ≤ 20k (down from ~193k) with the boot log showing
  `mimalloc override active`.

## #207 — streaming separation (memory is O(segment), never O(video))

**The cap.** The separation child runs inside a per-child Windows Job Object
with `JOB_OBJECT_LIMIT_PROCESS_MEMORY` = **10 GiB**
(`heavy_slot.rs::CHILD_JOB_MEMORY_LIMIT_BYTES`). The #168 mimalloc arena
reserve (the `heavy_alloc_reserve_gib` setting: 2 GiB on the box since 24.9.
and the default since 5.10., committed but never touched) counts against the
same 10 GiB.
Error 1455 from the job cap ignores how much commit the host has free.

**Why whole-video arrays failed every video longer than ~35 min.** Before #207,
`cmd_separate` held three whole-length arrays:
- `librosa.load(mix, sr=None)` kept the whole mix for the entire run. A 70 min
  stereo float32 mix is ≈ 1.6 GB.
- `_stitch_paths` read EVERY segment WAV at once, and `_stitch_segments` built a
  full-length float64 output plus a full-length `wsum`.
- `_write_array_48k_stereo` copied the output again (`np.clip`, then
  soundfile's PCM_24 conversion).

On 24.9. 16 of 31 separations failed, on 5 videos of 36–71 min (330, 332, 328,
149, 150). Video 150 (61.8 min) died on
`Unable to allocate 1.33 GiB for an array with shape (177922440,) and data type float64`,
which is 61.8 min × 48 kHz, one channel as float64, with several copies alive.
The host had ~35 GB of commit free at the time, so the per-child cap was the
limit, not the box.

**Now (`scripts/stem_worker.py`; the header read, the window read and the
overlap-add are `scripts/audio_window.py`'s since the #233 release review,
shared with the lyrics worker and shipped next to both):**
- **Input.** `_audio_info` reads only the header (rate, frames). The window
  plan trusts that count, so an empty or UNKNOWN count raises `ValueError`. A
  FLAC from a piped encoder has STREAMINFO total = 0, which libsndfile reports
  as a ~2^63 sentinel; without the check, `_segment_bounds` would loop into
  the memory cap.
  `_read_window(path, in_sr, start_s, end_s)` reads one window with `sf.read`
  `start`/`stop`. It uses the SAME `round(t*sr)` bounds and the same float32
  `(n[, ch])` layout as the old slice. librosa's `sr=None` load is itself a
  soundfile float32 read, so the samples are identical.
- **Output.** `_StreamingStitchWriter` overlap-adds with the same linear weights
  and the same float64 accumulation order as `_stitch_segments`, and
  weight-normalises. It writes every sample before the next segment's start as
  a clipped float32 block to a PCM_24 FLAC `.tmp`, and holds ONLY the overlap
  tail (`max_retained_samples` == overlap, whatever the segment count).
  - It publishes only after all declared segments have been added, with
    `win_replace.replace_file` (the POSIX rename), never `os.replace`: see
    "Publishing a stem SongPlayer holds open" below.
  - On any failure (an exception, too few segments, or a failed final close
    or rename) it retries the close so the handle is released, removes the
    `.tmp`, and leaves the final sidecar untouched.
  - Its output is **bit-identical** to
    `_write_array_48k_stereo(_stitch_segments(...))`.
- `_stitch_to_flac` feeds the per-segment WAVs one at a time: vocals first,
  then instrumental, the same order as before.
- `_stitch_segments` and `_write_array_48k_stereo` stay ONLY as the reference
  the tests compare against (`scripts/tests/test_stem_streaming.py`). The child
  never calls them.

**Rule: never load the whole mix or build a whole-length output array in the
heavy child.** This covers `librosa.load` of the mix, `np.concatenate` of all
segments, a `total`-sized `np.zeros`, and `sf.read` / `sf.write` of a whole
stem. Anything that grows with video length fails for long videos under the
10 GiB cap. The per-window working set (a 30 s window, the separator,
`_load_48k_stereo` of one separated window, and the 2 s tail) is the budget.
The resumable per-segment work dir (#171) is unchanged.

## Publishing a stem SongPlayer holds open (#207, `win_replace`)

SongPlayer holds BOTH stem sidecars open whenever the song is loaded, even
paused: `stems/reader.rs::open_audio_stream` opens them with Rust std, which
shares READ|WRITE|DELETE. On Windows `os.replace` is
`MoveFileExW(MOVEFILE_REPLACE_EXISTING)`, which fails with `[WinError 5]
Access is denied` while any other handle has the target open. So a
re-separation of a loaded song could not publish its stems; the dub hit
the same wall first (#184 round F2, `dabing.md`).

- **Both publishes go through `win_replace.replace_file`**: the streaming
  writer's `close` and the reference `_write_array_48k_stereo`. It is the
  dub's POSIX-semantics rename (`FileRenameInfoEx`), so the open reader keeps
  the old stem and the next song open gets the new one.
- **The per-segment scratch WAVs keep `os.replace`.** They live in the work
  dir and no reader opens them; only a published sidecar needs the POSIX
  rename (the same split as `dub_worker` / `lyrics_worker`).
- **A refused POSIX rename** (a reader without share-delete, a volume without
  `FileRenameInfoEx`) fails the run loudly; the previous stem stays and the
  `.tmp` is removed.
- **Shipping.** `stem_worker.py` imports `win_replace` at module load, so the
  stem worker writes `win_replace.py` next to it: `stems/scripts.rs::
  embedded_tool_scripts` = `[stem_worker.py, win_replace.py, audio_window.py]`, written by
  `StemWorker::ensure_script` through the shared
  `embedded_scripts::materialise` (the dub worker uses the same helper).
  A missing `win_replace.py` would fail every separation at import.
  `materialise` holds one process-wide async lock per pass: both workers
  ship `win_replace.py` and call it on their own schedule (the stem worker
  before it queues for the heavy slot), so without the lock one could
  rewrite the file after a deploy while the other's child imports it. With
  the lock plus "write only when the content differs", the second caller
  never writes, whatever the timing.
- **Tests.** `scripts/tests/test_stem_publish.py` emulates the Windows rule on
  Linux (`windows_rename` fixture: `os.replace` onto a held path raises the
  WinError 5 `PermissionError`, the POSIX rename succeeds and is recorded).
  The `cmd_separate` fake model stack is shared in `scripts/tests/stem_fakes.py`.

## Audio readers after a seek: the first sample IS the target (#148 v3)

symphonia's `SeekMode::Accurate` FLAC seek lands on the packet (FLAC block,
~85-96 ms) that CONTAINS the target and returns `SeekedTo { actual_ts,
required_ts }`. The CALLER must drop `required_ts - actual_ts` frames. Before
#148 v3 `SymphoniaAudioReader::seek` ignored it: the first chunk started at the
block boundary but was labelled with the requested position, so after any seek
(resume-after-pause `start_position_ms`, dashboard scrub) the audio played up to
~90 ms LATE against the picture for the rest of the song, and stems with
different block sizes started on different samples.

- **Where the trim lives:** `symphonia_reader.rs` — `seek` stores
  `skip_frames` via the pure `seek_start(required, actual, position_ms, tb)`;
  `decode_packet` runs `trim_leading_frames` and skips a packet emptied by the
  trim (the trim may span several packets). The first emitted chunk's label is
  then TRUE. An overshoot (`actual > required`, allowed by symphonia on odd
  streams) trims nothing and labels the chunk at `actual_ts`.
- **Seek with `SeekTo::TimeStamp`, never `SeekTo::Time`.** `Time::from(Duration)`
  goes through f64 seconds: 0.288 s × 48 000 = 13 823.99… and symphonia
  truncates it to 13 823 — one frame early, and one frame off `StemMixReader`'s
  integer `position_ms * rate / 1000`. `ms_to_ts` computes the frame in exact
  integer maths. The ramp tests assert EXACT equality (the decode is bit-exact),
  so any tolerance you are tempted to add hides this class of bug.
- **`StemMixReader` has no trim of its own** — its `seek` re-anchors
  `emitted_frames = position_ms * rate / 1000`, which is right ONLY because every
  sub-reader now starts exactly at the target. Never "fix" misaligned stems in the
  mixer; fix the sub-reader.
- **Don't label with `actual_ts` instead of trimming** (rejected in the design):
  each stem file has its own block geometry, so labels would differ per stem.
- **Tests use sample-index ramps**, not the silent fixture (silence can't show
  a misalignment): `tests/fixtures/ramp_{4096,4608}.flac` are 24-bit stereo
  48 kHz where frame `n` encodes L=`n`, R=`-n` (decoded f32 = `n / 2^23`;
  recover with `(s as f64 * 2^23).round()`). The two files differ only in FLAC
  block size — that is what makes the stem-mix alignment test bite. Regenerate
  with `tests/fixtures/regen.sh` (ffmpeg `aevalsrc`, `-bits_per_raw_sample 24
  -frame_size <N> -lpc_type fixed`).
- A real symphonia FLAC seek never needs a trim longer than one packet, so the
  multi-packet path is unit-tested by arming `skip_frames` directly on a real
  decoder (`symphonia_reader_tests.rs`).
