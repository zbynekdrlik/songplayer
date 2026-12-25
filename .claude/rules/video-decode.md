---
paths:
  - "crates/sp-decoder/src/video/**"
  - "crates/sp-decoder/src/hw_decode*.rs"
  - "crates/sp-decoder/src/nv12_visible*.rs"
  - "crates/sp-decoder/tests/mf_*.rs"
  - "crates/sp-gpu/src/win/video_device.rs"
  - "crates/sp-gpu/tests/video_device.rs"
  - "crates/sp-server/src/playback/video_decode*.rs"
  - "crates/sp-server/src/playback/pipeline_paced*.rs"
  - "crates/sp-server/src/playback/gpu_resident*.rs"
  - "crates/sp-gpu/src/win/producer.rs"
  - "crates/sp-server/src/playback/paced_producer*.rs"
  - "crates/sp-core/src/config_video_decode.rs"
  - "crates/sp-server/src/playback/gpu_clocks/**"
  - "crates/sp-core/src/gpu_clocks*.rs"
  - "e2e/gpu-clocks-gate*.ts"
  - "e2e/post-deploy-gpu-clocks.spec.ts"
---

# The Media Foundation video reader: software and opt-in hardware decode (#223 S3b)

Design: #223 revision 3, R3-4 point 2 (comment 5979609879); the S0 result
that asked for it (comment 5981771378: 4K AV1 95 %, 4K VP9 93 % of the
frame period in software); the anchors and MF facts (comment 5990523303).

The full text of this rule is in `.claude/rules-reference/video-decode.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 9: The modes
- 39: The software picture is its VISIBLE aperture (#388 review item 3)
- 66: Reading a GPU picture back (`video/dxgi_frame.rs`)
  - 68: The buffer is an `IMFDXGIBuffer` (`GetResource` → the texture → `GetDesc`: its `Height` = the surface rows, its `Format`) and an…
  - 71: `Lock2DSize(MF2DBuffer_LockFlags_Read, …)` copies the slice to the CPU and maps it: scanline 0, the pitch, and the mapping's bounds.
  - 75: The mapped surface is Direct3D's NV12 layout: `Height` luma rows `pitch` apart, then the UV plane at `pitch × Height`.
  - 79: `hw_decode::SurfaceLayout::check` refuses, before any byte is read: a format other than NV12 (103; a 10-bit stream decodes into P010, 104)…
  - 88: `SurfaceCopy::copy` packs the picture in the SOFTWARE path's layout: stride = one chroma row (`nv12_chroma_row(width)`), `height` luma…
  - 95: The picture's size is the STREAM's, never the current type's on the D3D11 path
- 110: The decode cap (#282): a picture larger than `max_resolution` is decoded scaled
  - 125: **Automatic.** Setting `max_resolution` back to automatic restores 3840×2160 with no code change, WITH hardware decode on (SNV, PP).
    - 130: a picture wider than 16:9 at 2160 rows (DCI 4096×2160 → 3840×2026) is scaled on the GPU;
    - 132: anything taller than 2160 rows (a portrait 2160×3840 → 1216×2160) is scaled too;
    - 134: on a box with `video_hw_decode` off (automatic = 1440), every 4K file is scaled on the CPU.
    - 137: **One knob.** `max_resolution` (Nastavenia "Najvyššie rozlíšenie (sťahovanie aj prehrávanie)", with the hint…
    - 145: **The size** (`hw_decode::scaled_size`, pure, mutation-gated): the box is cap × 16/9 wide and cap tall, both rounded down to even…
    - 153: **The open** (`video/mf_reader.rs::create`, the scaled half in `video/mf_reader_scaled.rs` and the Media Foundation reads in…
    - 167: **The scaled output type** (`mf_scaled::ScaledType::apply`) carries: - `MF_MT_FRAME_SIZE` = the scaled size; - `MF_MT_PIXEL_ASPECT_RATIO` =…
    - 194: Never a dead song, no green strip.
    - 233: One INFO per scaled open: `mf_reader: opened scaled to the decode cap (#282); the decoder's own path is not visible behind the video…
    - 260: **The first scaled picture** (#282 follow-up): the decoder MFT found at the open is kept and its output type read again ONCE there, then…
    - 272: The reader's `scaled_from()` is the stream's own size; `scaled_decoder_output()` and `scaled_open_facts()` (doc-hidden, `ScaledOpenFacts`…
    - 275: **Where the code lives:** the reader's scaled half (`open_scaled`, its log lines, the first picture's re-read, the accessors) is the CHILD…
    - 285: **The reference size.** With scaling, `visible_size`'s reference is the REQUESTED size (`hw_decode::visible_reference`), never the native…
    - 288: **The path label.** A scaled picture lies in the video processor's texture, which carries no `D3D11_BIND_DECODER`, so it tells nothing of…
    - 300: A mid-stream software reopen keeps the cap
    - 310: Which readers take the cap.
    - 318: **Telemetry:** `status.video_decode.max_height` (the cap in force), `scaled_opens`, `scale_refusals` (`hw_counters()`, process-wide, any…
    - 321: **Tests:** `hw_decode_tests_scale.rs` (Linux; every pin from a scratch model that also killed each listed mutant), `video_decode_tests.rs`…
    - 386: Box checks (CI cannot run the D3D path):
- 426: Which path really decoded (read from the pictures, not from the mode)
- 459: Never a dead song
- 491: The setting and the telemetry (`sp-server/src/playback/video_decode.rs`)
- 529: GPU-resident decode (#279 P3a)
  - 537: the producer's per-song INFO (`path="ram"`: a string field, quoted by the log's formatter) with its `codec()` read (`GetNativeMediaType`…
  - 541: on the `program-max` thread (the timing-critical one): MAX's standby black composed as Black (`gpu-max.md`: the same pixels, fewer uploads…
  - 546: `GET /api/v1/program` builds `gpu` (`MaxOut::gpu_status`: a second clone of the 900-compose window under that same lock, which each compose…
  - 550: the song's mode is read on the paced EMIT thread at its open (`PipelineGpu::song_mode()`), while its decode cap is still read on the decode…
  - 553: the settings task reads `video_decode` and `program_ndi_source` too: an unreadable one now also holds back a `video_hw_decode` change (the…
  - 556: each `/api/v1/ndi/health` row takes the table's lock to read `gpu_decoded`; the idle heartbeat calls `release_idle` (nothing to let go…
  - 559: the log lines: the reader's open INFO names `mode`, the bench's start line logs `mode` where it logged `hw`, and the settings task's INFO…
  - 563: the bench's report carries `gpu_resident` and `ring` (`diag-bench.md`).
  - 565: A GPU-decoded song has its live preview since P3b (`preview.md`)
    - 567: **The setting** `video_decode` (`sp_core::config::video_decode`: exactly `gpu`, trimmed, is `VideoDecode::Gpu`, anything else software) is…
    - 572: **The precondition** (`gpu_resident::Resident::of`): `gpu` takes effect only while `program_ndi_source` = `gpu`, because the CPU canvas…
    - 579: When `gpu` stops taking effect
    - 637: **The decode cap** (review round 1): `gpu` in effect takes the hardware decode's cap (`max_resolution` automatic = 2160) even with…
    - 640: The deliberate additions to the design, for the main session to ratify on #279 in one ROZHODNUTÉ
    - 646: **The producer** (`sp_gpu::ProducerGpu`, `gpu-max.md`) is ONE `VideoDevice` and the pipeline's 20-slot `PictureRing` on it, one per…
    - 677: **The open** (`open_with(path, GpuResident(p), cap)`): `HwSession` (`video/hw_session.rs`) resets its DXGI device manager to the PRODUCER's…
    - 686: **Each picture** (`video/mf_reader_resident.rs::surface_picture`, a child of `mf_reader.rs`, through `DxgiSurface::picture`; the choice is…
    - 701: **Never a dead song.** A copy that fails is a decode error (`BufferLock "GPU ring: …"`), so `FallbackGate` reopens the file in software…
    - 710: **sp-server** (`gpu_resident.rs`, `paced_producer.rs`): - a ring frame becomes `Picture::Gpu` (`to_paced_frame`); - the producer reports…
    - 721: **The ring's 30 slots** (`RING_CAPACITY`: 12 + 8 + the program's queue of 10) hold, from ONE pipeline: the 12 queued frames, the producer's…
    - 736: A ring killed while its producer's device is healthy
    - 752: **Tests:** - sp-decoder `tests/mf_gpu_resident.rs` (Windows, WARP): a decoder-like 2-slice 640×368 NV12 array on the producer's device, its…
    - 777: Box gates (the main session), in the design's order (#279 comment 6244390810, "Box gates"; the plan §7 and §9 P3a). Each step starts only…
- 1709: Tests and gates
  - 1711: `src/video/` is `cfg(windows)` and OUT of the mutation gate (`.cargo/mutants.toml`).
  - 1717: WARP refuses the video device on CI, so no WARP reader runs on the D3D path there.
  - 1727: What proves the hardware path.
  - 1735: `tests/mf_hw_decode.rs` (Windows): a `Hardware` open of the H.264 fixture must decode every picture byte-identical to the software reader…
  - 1758: The DXGI readback runs on a REAL surface, since no decoder reaches it on CI: `a_dxgi_surface_is_read_back_into_the_software_layout` makes…
  - 1772: The mid-stream fall back from the D3D path cannot be reached on CI.
  - 1781: `sp-gpu/tests/video_device.rs` (Windows): WARP makes a BGRA device but refuses the same call with the video flag, and…
  - 1794: Both CI test jobs run `cargo test --no-fail-fast` (#223 S3b: the failing `mf_hw_decode` binary had stopped the run before sp-gpu's and…
  - 1798: `windows` 0.58 traps met here: `IMF2DBuffer2::Lock2DSize` takes `MF2DBuffer_LockFlags_Read` and five out-pointers; `IMFDXGIBuffer…
- 1809: A box without the VP9 / AV1 Video Extensions opens no YouTube file (#229, 6.10.2026)
- 1821: Never toggle `video_hw_decode` for an A/B on resolume-snv (#317, 13.11.2026)
- 1831: A lower GPU priority for the decode device does not help the wall (#330, measured, removed)
- 1841: The GPU's clocks are held while video plays (#317, 19.12.2026)
  - 1843: **The cause** (#317 comment 7868248010, A/B/A/B on resolume-snv): the END of a 3840×2160 hardware decode (a pause, a song change, a cut…
  - 1860: Where: only where it was measured.
  - 1867: **What is held, when** (`playback/gpu_clocks/`):
    - 1869: **The clocks** (`choice.rs`, pure): the highest supported memory clock; at it, the supported graphics clock nearest to 85 % of the card's…
    - 1873: **Held** from the first pipeline whose own `transport` is `Playing`, on program or off (`NdiHealthRegistry::any_decoding`: a heartbeat, so…
    - 1880: While the switch is on the clocks are SongPlayer's.
    - 1886: The graphics clock first.
    - 1889: **A refusal** is one WARN and the reason in the status, asked again after 1 min doubling to 1 h; the same answer again is quiet.
    - 1892: Another program frees them
    - 1900: A card that throttles is left alone:
    - 1909: What the status cannot see:
    - 1912: A driver call that does not return
  - 1916: **How:** `nvml.dll` from its full System32 path (`win.rs`, thin; what `nvidia-smi -lgc` / `-lmc` call), only in the helper process, never in SongPlayer's…
  - 1947: **Read it:** `GET /api/v1/status` `gpu_clocks {enabled, state, graphics_mhz, memory_mhz, running_graphics_mhz, running_memory_mhz…
  - 1954: **The switch** `gpu_clocks_hold`: OFF unless exactly `"true"`, read every 5 s; Nastavenia "Držať takty grafiky, kým hrá video" (unchecked…
  - 1958: **The gate** `e2e/post-deploy-gpu-clocks.spec.ts` (SNV; the verdict `gpu-clocks-gate.ts`): three times a cached 3840×2160 song plays ~9 s…

<!-- rules-split fb44bf4a 5e06a0e9 3fe4c60c 68a39264 77845493 0f98cbf6 d25c4af0 85db914b 7bfbd9a2 fc40cb09 fd6867dd 0577685b 1aefa1a0 166554f2 76c574bc 4c29e94b c4f2782a 6da83b65 05b4cfac 42f1305d ad208c7a ae3ecee5 1e65d51c 89118b0d 5b18995d 75bf866d ec6b94b6 287402dd e004cbb5 -->

## Newest sections, in full

## A box without the VP9 / AV1 Video Extensions opens no YouTube file (#229, 6.10.2026)

Media Foundation decodes VP9 and AV1 only through the Store's VP9 / AV1
Video Extensions. A Windows 11 IoT LTSC box (resolume-pp) has neither. On it,
every cached video fails to open in both modes: the hardware open falls back,
then software fails with "No video: SetCurrentMediaType failed: No suitable
transform". Before blaming the reader, check `Get-AppxPackage -AllUsers` for
`Microsoft.VP9VideoExtensions` / `Microsoft.AV1VideoExtension`. SNV runs VP9
1.2.20.0 and AV1 2.0.35.0. `win-resolume-ops` "PP site" has the winget
install.


## Never toggle `video_hw_decode` for an A/B on resolume-snv (#317, 13.11.2026)

Software decode (`video_hw_decode` = false) tripled SP-program's NDI submit
time for as long as it ran (20–29 ms max per 15 s bucket vs 6.8–7.6 ms on the
D3D11 path), and the one Dante pump loss of 12–13.11 (`out-4`, `missed=5`)
came 22 s after a software-decoded open. The cause is not separated (a
Dante-network change elsewhere ran the same night), but the audio risk is
real, so this setting is no A/B lever on SNV. Separate the steps of a song
change another way (timestamps, or moving the title text-set in time).

## A lower GPU priority for the decode device does not help the wall (#330, measured, removed)

`IDXGIDevice::SetGPUThreadPriority(−7)` on every decode `VideoDevice`
(the compositor untouched) was built (d2392bc7) and A/B/A ×2'd on SNV
21.11.2026 04:04–07:25Z, ytfast AV1 on program, 40 min blocks, the −7 read
back on the device: wall-bridge's 8–20 ms slow shows per hour read 264 / 1257
/ 948 / 892 / 243 (0 / −7 / 0 / −7 / 0), the 10 s windows 65 / 55 / 44 / 63 /
60 — no effect, the counts follow the song. Reverted (6e518e64, b0c8f288).
Never ship a decode-device priority knob again without a new reason.

## The GPU's clocks are held while video plays (#317, 19.12.2026)

**The cause** (#317 comment 7868248010, A/B/A/B on resolume-snv): the END of
a 3840×2160 hardware decode (a pause, a song change, a cut away) makes the
NVIDIA driver set the GPU's clocks anew 2.2–3.0 s later, and the whole GPU
stands still 40–190 ms: Arena, MAX and the wall with it.

| GPU clocks | 4K ends that stalled MAX | longest |
|---|---|---|
| free | 16 of 16 | 186 ms |
| fixed at 1800 / 9501 MHz | 0 of 16 | – |

- Only a 3840×2160 source does it: 8 of 8, and 0 of 8 at 1080p, 1440p,
  3840×1632, 3840×1776, 3840×2032.
- Not enough: the memory clock alone (6 of 6 still stall), the graphics clock
  held to a RANGE (1600–1980 left 8–11 ms).
- The cost: +12 W while held. Fixing or freeing them stalls nothing
  (≤ 12 ms).

**Where: only where it was measured.** The switch `gpu_clocks_hold` is OFF
unless exactly `"true"` (owner's decision of 19.12.2026, review of the
branch): `true` is stored on resolume-snv, where the stall and the hold were
measured. resolume-pp is a notebook card (RTX 3070 Ti Laptop, boost
1035–1485 MHz) where neither was measured: it stays off until its next
power-on's measurement; its post-deploy subset only logs `gpu_clocks`.

**What is held, when** (`playback/gpu_clocks/`):

- **The clocks** (`choice.rs`, pure): the highest supported memory clock; at
  it, the supported graphics clock nearest to 85 % of the card's maximum, the
  higher of two equally near. Only a clock the card lists is ever set: an
  empty list is a refusal.
- **Held** from the first pipeline whose own `transport` is `Playing`, on
  program or off (`NdiHealthRegistry::any_decoding`: a heartbeat, so up to
  5 s + 1 s after the ▶). **Freed** 10 min after the last one stopped, at once
  when `gpu_clocks_hold` goes off, and at a clean exit (the exit waits ≤ 3 s,
  `exit_wait::wait_ended`) or a kill of SongPlayer (the helper's stdin
  ends). `hold.rs`, pure. A presentation that plays counts
  too, a standing photo included.
- **While the switch is on the clocks are SongPlayer's.** A helper that was
  killed itself (a deploy ends it by name right after SongPlayer) can leave
  them fixed; the next start takes them over, or frees them 10 min after its
  start when nothing played. A lock made by hand goes
  the same way. With the switch OFF from the start nothing is touched, so
  that is the state for an A/B by hand.
- **The graphics clock first.** A card that refuses it is left as it is (the
  memory alone does not help), one that refuses only the memory (laptops)
  stays `held_partly`.
- **A refusal** is one WARN and the reason in the status, asked again after
  1 min doubling to 1 h; the same answer again is quiet. `no_nvidia` (no
  `nvml.dll`, no driver, no card) the same.
- **Another program frees them** (`nvidia-smi -rgc`): NVML has no call that
  reads a locked range back, so the CURRENT clocks are read every 10 s (a
  card that cannot say them: also only every 10 s, never judged). Three reads
  in a row more than 45 MHz off show `moved` (`hold::Watch`), and the clocks
  are set again 1 min after they were set, then 2, 4 … up to 1 h after each
  re-apply (four hours of a card that keeps them elsewhere: 8 re-applies, not
  240), one WARN; only 10 min on the set clocks without a break start the
  wait over and make a new move news again (a card that hovers is told once).
- **A card that throttles is left alone:** the graphics clock under the set
  one AND NVML's clocks event reasons name a power cap (0x4), a hardware
  slowdown (0x8), heat (0x20 / 0x40) or a power brake (0x80)
  (`nvml::THROTTLE_REASONS`, read through `nvmlDeviceGetCurrentClocksEventReasons`
  or, on an older driver, `…ThrottleReasons`; both optional). It shows
  `throttled` with the reasons in `error`, one WARN, and is never set again
  (that would change nothing). A low MEMORY clock is never a throttle. A
  throttle and a move count as one run off the set clocks; the status shows
  the last one.
- **What the status cannot see:** freed clocks that happen to run within
  45 MHz of the set ones, and a throttle on a driver that names no reason
  (read as freed: set again, ever less often).
- **A driver call that does not return**: a helper that has not answered for
  10 s (`hold::HUNG_AFTER`) is a lost one (below): killed, one WARN, the
  status' `error` "… an NVML call has not returned for N s".

**How:** `nvml.dll` from its full System32 path (`win.rs`, thin; what
`nvidia-smi -lgc` / `-lmc` call), a step a second, **only in the helper
process, never in SongPlayer's**: on 22.12.2026 the display driver of
resolume-snv reset, `nvml.dll` faulted (0xc0000005) and took MediaPlayer.exe
0.119.0 down mid-playback; `nvidia-smi.exe` crashed at the same offset. Never
load NVML into SongPlayer again, not even to read a value.

- **The helper** (`helper.rs`) is `sp-audio-host.exe --gpu-clocks`: the exe
  the installer ships and both deploys end by name, in a process apart from
  the ASIO host's (two `sp-audio-host.exe` on SNV are right). It runs while
  the switch is on, or until it freed what is fixed; switched off = no process.
- **The pipes** (`wire.rs`): once a second one JSON line of inputs on its
  stdin, one line of status and events on its stdout. SongPlayer's
  `gpu-clocks` thread (`link.rs`) logs and publishes them; nothing in playback
  waits for it.
- **The end of its stdin** makes it free the clocks and end, within 3 s even
  when a driver call hangs. So it must be in NO kill-on-close job (the ASIO
  host is in one): that would kill it before it frees them.
- **A lost helper** (it died, hung, said rubbish, could not be started): one
  WARN with the exit code, state `refused` and the `error`, the next one after
  5, 10, 20 s … 1 h (5 s again after a run of 10 min or a change of the
  switch); it takes the clocks over (`--owed`). A crash in a driver reset is
  expected: it shows no dialog and leaves no dump (`SetErrorMode`).
- `process_tests.rs` runs all of this with real processes on Linux.

`nvml.rs` cites NVIDIA's `nvml.h` and picks the card by the compositor's rule
(`pick_adapter`). `worker.rs` is the state machine over the `Card` trait,
tested over `fake.rs` on an injected clock; `win.rs` is out of CI's reach (no
NVIDIA card there): it was type-checked for Windows and run on Linux against a
fake library compiled from NVIDIA's own header.

**Read it:** `GET /api/v1/status` `gpu_clocks {enabled, state, graphics_mhz,
memory_mhz, running_graphics_mhz, running_memory_mhz, since_ms, error}`:
`graphics_mhz` / `memory_mhz` are what SongPlayer FIXED, `running_*` what the
card last said it runs at (never the set clocks claimed as running). State
`off` | `idle` | `held` | `held_partly` | `throttled` | `moved` | `refused` |
`no_nvidia`. By hand: `win-resolume-ops`, "The GPU's clocks".

**The switch** `gpu_clocks_hold`: OFF unless exactly `"true"`, read every 5 s;
Nastavenia "Držať takty grafiky, kým hrá video" (unchecked by default, "Zapnúť
len na PC, kde sa to overilo."), sent only when changed.

**The gate** `e2e/post-deploy-gpu-clocks.spec.ts` (SNV; the verdict
`gpu-clocks-gate.ts`): three times a cached 3840×2160 song plays ~9 s on a
playlist that is off program and does not play, then is paused; the clocks
must read `held` (a switch that is not `true` fails by its name), a song that
fell back to software (`open_fallbacks`, `mid_stream_fallbacks`,
`mf_software` rose) fails its round, and a step ≥ 20 ms late in
`max.late_events` in the 5 s after the pause in TWO of the three rounds fails
the gate (a single one is logged with its time). The song is picked at random
among the cached 3840×2160 ones, found by `video_width` / `video_height` on
`GET /api/v1/playlists/{id}/videos` (V34's columns, `null` for a song from
before V34 or from a peer). No such song = a failure by name, never a skip. It
never cuts, and leaves the playlist alone when an operator puts it on program;
its cleanup pauses the playlist unless a read says it is on air (a read that
fails pauses it too).
A looping playlist is never used (its remembered song would change).
