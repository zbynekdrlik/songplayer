---
paths:
  - "crates/sp-gpu/**"
  - "crates/sp-core/src/fit*.rs"
  - "crates/sp-server/src/playback/program_max*.rs"
  - "crates/sp-server/src/playback/program_output_tests_max.rs"
  - "crates/sp-server/src/api/program_tests_max.rs"
  - "crates/sp-server/src/playback/ndi_feed*.rs"
  - "crates/sp-server/src/playback/program_output_ndi*.rs"
  - "crates/sp-server/src/playback/program_output_tests_ndi*.rs"
  - "crates/sp-server/src/api/program_tests_ndi.rs"
  - "crates/sp-server/src/playback/picture*.rs"
  - "crates/sp-server/src/playback/pacer_tests_gpu.rs"
  - "crates/sp-server/src/playback/frame_buf.rs"
  - "src-tauri/resources/THIRD-PARTY-NOTICES.txt"
  - "e2e/post-deploy-max.spec.ts"
  - "e2e/max-gate*.ts"
  - "e2e/settings-spout.spec.ts"
---

# The `SP-program-MAX` GPU compositor and Spout sender: `crates/sp-gpu` (#223 S1a, S1b) and its runtime wiring (S2)

Design: #223 revision 3, R3-2 (comment 5979609879). `SP-program-MAX` is a
FIXED 3840×2160 canvas (owner, 3.10.2026: "4k", "both outputs static"; since
#251 the runtime `program_max_size` can set another for the wall's A/B,
"Arena loses its OWN frames" below). A 4K
fade costs ~40–45 ms on the CPU, over the 33.3 ms slot, so MAX is composed on
the GPU. This crate is the compositor (device, upload, draw, readback) and,
since S1b, its Spout sender (below); S2 wires both into the program output
(sp-server `playback/program_max.rs` + `program_max_worker.rs`, "Runtime
wiring" below). #239: the same thread also sends the FHD program as the
Spout sender `SP-program` (1920×1080), "The FHD Spout sender" below; #251
step 2: from a SECOND TARGET of the same compositor (one device, one upload
of each picture, both targets drawn at the compose phase). #279 P1b: the
FHD program is that compositor's PRIMARY target and MAX's the ADDED one, and
the FHD target also feeds NDI `SP-program` (a UYVY readback, one slot late:
"NDI `SP-program` from the GPU readback" below). #279 P2: the picture
ring, `GpuFrame` and a composition's ring-frame sides ("The picture ring"
below).

The full text of this rule is in `.claude/rules-reference/gpu-max.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 23: What one boundary draws (`composition.rs`)
  - 25: `Composition::{Black, Picture, Fade { from, to, weight_q8 }}`.
  - 29: `layers()` gives the quads in draw order: the outgoing side (slot `Outgoing`) at `(256 − w)/256`, then the incoming one (slot `Incoming`)…
  - 33: Placement: each target's rule, named ONCE
  - 79: #239 / #267 / #251 step 2: a TARGET is a size and its rule (`Target { width, height, fit }`, `MAX_TARGET` = 3840×2160 `MAX_FIT`…
  - 113: #267 pins: - sp-core `fit_tests.rs`: 4:3, 1:1, 9:16, 16:9, 21:9, odd, tiny, zero, and the u32 cap. - sp-gpu `composition_tests.rs`: MAX…
  - 131: The draw (#388, the owner's ROZHODNUTÉ 15.12.2026 on #388: the bars go transparent on both Spout targets AND NDI, always, no setting…
  - 169: #392 gap 3: a presentation item's MODE places its picture on every target
- 197: Colour, sampling and the CPU reference
- 245: Uploads (`residency.rs`, `win/textures.rs`)
- 301: Device, render target, Spout facts
- 354: The Spout sender (#223 S1b)
  - 359: The vendored SDK (`vendor/spout2`)
  - 407: The sender
    - 409: Name: `SPOUT_SENDER_NAME` = **`SP-program-MAX`**.
    - 412: `SpoutSender::new(&Compositor)` → `send()` after each `compose()`, on the same thread → `SpoutSendStats { send_us }`.
    - 421: Neither the sender nor the `Compositor` is `Send` (nor `Sync`).
    - 428: One SDK call at a time per process
    - 433: `SendTexture` copies the render target into Spout's OWN shared texture (`CreateSharedDX11Texture`: `MISC_SHARED`, not keyed, a legacy…
    - 438: #251 step 3: the shim never calls `SendTexture`.
    - 457: Registration is lazy: Spout lists the sender at its FIRST send (it needs the texture's size and format).
    - 459: `spoutDX::OpenDirectX11(device)` keeps the device pointer WITHOUT AddRef (and AddRefs the immediate context).
    - 464: The shim is primitives; the decisions are `src/spout_state.rs`
    - 470: A second sender with the same name is REFUSED
    - 502: A list that cannot be read at the first send (its 67 ms lock) leaves the sender `Unconfirmed(n)`; the next send checks again, up to…
    - 510: Names: 1..=228 bytes of printable ASCII, no `\` (`check_sender_name`; the shim checks the length and the backslash again).
    - 515: `Drop` deletes the `spoutDX`: `ReleaseSender` takes the name off the list and closes its info map, `CloseDirectX11` flushes and releases…
    - 518: After every send, `GetDeviceRemovedReason`: a lost device is `GpuError::DeviceLost`, as in `compose`.
    - 520: Every shim call that can throw catches every C++ exception (code 4); `size` / `state` cannot throw; `release` runs `~spoutDX` (a throw in a…
  - 524: Spout's registry (`spout_sender_names`, `spout_sender_info`)
  - 543: Spout locks handed over abandoned (#243)
    - 545: **The bug is upstream.** Spout 2.007.017 never releases a named mutex it got with `WAIT_ABANDONED`:
    - 557: Any Spout program that dies mid-lock poisons the box.
    - 571: **What SongPlayer does:**
    - 624: **Reading it on a box:** `NtQueryMutant(OpenMutexW(SYNCHRONIZE | MUTANT_QUERY_STATE, "SpoutSenderNames_mutex"), 1, …)` gives the owner's…
    - 629: When SongPlayer itself dies mid-lock (#243 follow-up, FINDING of 12.10.2026 ~12:58).
    - 716: WARP tests (`tests/spout.rs`, `tests/spout_list.rs`).
  - 740: WARP proof (`tests/spout.rs`, Windows only)
- 777: Runtime wiring: `SP-program-MAX` in the program output (#223 S2)
  - 783: What MAX shows, and where it is offered (`program_output.rs`)
  - 804: The hand-off (`program_max.rs`, `MaxOut`, one per process on `ProgramBus::max`)
  - 825: The `program-max` thread (`program_max_worker.rs`)
    - 827: `run_max_loop(out, gpu)`: `attach`, then `next` → `serve` / `release` / exit.
    - 839: The objects are built ON the thread at the first job (none is `Send`) and dropped senders first (MAX's, then the FHD one), then the…
    - 842: #251 step 2, the per-job order (`attempt`): build what is missing, each unless its own backoff runs (the compositor = `Device`; MAX's…
    - 867: Picture ids (`PictureIds`, `program_max_ids.rs`).
    - 877: **Failures** (recovered where they happen, `output_failed` / `lose_device`, never a panic): - a lost device at compose or send drops both…
    - 898: The log (`LogGate`, pure)
    - 912: Dropping the GPU objects (a lost device, MAX off) also drops the held pictures (`PictureIds::forget`): no decoded frame stays pinned out of…
    - 915: The send leaves at a constant phase
    - 928: The due instant is a slot of the PRIMARY display's refresh, DWM's clock
    - 988: **The compose phase** (#251, SNV 15.10.2026, design on #251, "Design-by" comment 6181037052).
    - 1076: A dropped Spout name is put back
    - 1092: The vblank thread follows the primary
    - 1103: A dark output never spins the thread
    - 1124: No display to pace on = the grid is not judged (#365, owner 9.12.2026).
    - 1135: Where Arena's own frames can be read, they are the grid (#272, 22.12.2026; `program_max_arena.rs`, `_grid.rs`, `_poll.rs`).
    - 1171: Restarts (owner's old Spout worry, verified 9.10.2026):
    - 1186: A forced kill can leave Spout's list to a receiver for good
  - 1189: The setting and the telemetry
  - 1265: The live post-deploy gate (`e2e/post-deploy-max.spec.ts`)
  - 1298: The WARP proof (`program_max_tests_warp.rs`, Windows only)
  - 1327: The FHD Spout sender `SP-program` (#239)
    - 1333: sp-gpu: `SpoutSender::new_fhd(&c, target)` = `SPOUT_FHD_SENDER_NAME` = `SP-program` (Arena: `SPOUT_SP-program`), the sender of the…
    - 1343: #267: its target places by `FHD_FIT` (`aspect_fit`, bars included), never MAX's fill.
    - 1349: The `program-max` thread (`program_max_worker.rs`): while `Wants::fhd` (the setting AND MAX on), the FHD OUTPUT (its sender of the…
    - 1381: After its first good boundary the thread reads Spout's registry entry of the FHD sender once (`MaxSender::listed_size` →…
    - 1386: Setting `program_spout_fhd_enabled` (`sp_core::config`, ON unless `"false"`), applied with MAX's (`start_max` first, then the 5 s task…
    - 1391: `GET /api/v1/program` → `max.fhd {enabled, state, reason, spout_name, listed_width, listed_height, submitted, failed, sender_backoffs…
    - 1405: Nastavenia: fieldset `settings-spout` "Výstupy Spout (Resolume)": `settings-max-enabled` (`program_max_enabled`) and…
    - 1414: Live gate: `post-deploy-max.spec.ts` waits for both senders' first boundary and the listing, then for 30 more on BOTH counts, and applies…
    - 1419: Tests: `program_max_fhd_tests.rs` (rule, records, JSON names, setting, task), `program_max_worker_tests_fhd.rs` (the fake GPU: ONE…
  - 1442: The box gate after the deploy (the main session runs it)
- 1471: Telemetry (`ComposeStats`, behind `max.*_p99`)
- 1521: The capability probe (#279 P0, `probe.rs` + `win/probe.rs`)
- 1573: The UYVY pass (#279 P1a: `uyvy.rs`, `uyvy.hlsl`, `win/uyvy.rs`)
  - 1581: #388: the pass writes UYVA
    - 1586: the pass draws TWO render targets of the same `width/2 × height` texels (MRT): the UYVY texel (`R8G8B8A8_UNORM`, as below) and the pair's…
    - 1592: the shader makes each pixel's colour STRAIGHT first: `saturate(rgb · (a > 0 ? 1/a : 0))` (`uyvy::straight`, the CPU model in f32): the…
    - 1599: `read_uyvy` maps the UYVY staging into `out` (cleared), then APPENDS the alpha staging's rows (`textures::map_rows_into(…, clear)`, which…
    - 1605: `uyvy::reference` = the UYVY rows, then the alpha rows (`uyvy::alpha_pair`: the pair's own alpha bytes, read exactly); `UYVY_TOLERANCE`…
    - 1608: Tests: `uyvy_tests.rs` (`a_pixel_s_colour_is_divided_by_its_alpha`, `the_alpha_texel_is_the_pair_s_own_alphas`, the HLSL source scan of the…
    - 1613: **What it makes.** `Compositor::enable_uyvy(target)`, for a target of EVEN width (`uyvy::uyvy_size`, else `GpuError::UyvyOddWidth`; an id…
    - 1624: **The pass.** One full-target triangle (`SV_VertexID`, no vertex buffer, `pipeline::raster`: no culling).
    - 1633: **Binding order matters.** The pass binds its own RTV FIRST, which takes the program target off the output stage, and only then the…
    - 1640: **In `compose`.** After the targets' draws: the pass, a `CopyResource` into `staging[ring.slot_to_write()]` and its event query, all inside…
    - 1649: **`read_uyvy(&mut out)`.** `Ok(false)`, `out` untouched, before any compose finished since the enable.
    - 1661: **The colour.** `uyvy::RGB_FULL_TO_BT709_LIMITED`: rows Y′, Cb, Cr over the full-range `(r, g, b, 1)`, already divided by 255 (the UNORM…
    - 1667: The CPU model and its tolerance.
    - 1674: **Tests.** Linux `uyvy_tests.rs`, every pin from a scratch Python model with numpy f32: - the rows from KR/KB, the inversion within 1e-9…
    - 1700: For P1b (review round 1, a property, not a defect).
- 1705: NDI `SP-program` from the GPU readback (#279 P1b)
  - 1716: Topology
  - 1755: The readback (`program_max_ndi.rs`, a child of the worker)
  - 1857: The feed (`ndi_feed.rs`, pure, `MaxOut::ndi`)
  - 1872: The delay line (`program_output_ndi.rs`, an impl split of `ProgramOutput`)
    - 1874: `serve` = `split` → `limit` → `feed_outputs` (VBAN, b) → `offer_max` (b) → the quiet wait → `submit_ndi`.
    - 1877: `ndi_source_for(setting, newest, b)` (pure): `gpu` while the setting says `gpu` AND the feed's newest picture is at most…
    - 1884: The way back after a fallback
    - 1907: cpu: `submit_video` (#388: the canvas picture as UYVA, `program_output_canvas.rs`, `program-bus.md`), stamped b.
    - 1909: gpu: the pair held at b − 1 goes out: its audio after the limiter (moved in, no copy; the standby silence for a standby pair), its stamps…
    - 1921: A switch to the GPU holds b and sends nothing (one missing frame).
    - 1922: A switch to the canvas never drops an audio block
    - 1930: The feed's pictures are let go by the sender alone
    - 1942: The last picture (what a missing one repeats): every boundary on the canvas forgets it (after the held pair's flush; no 4 MB picture stays…
    - 1954: The lines (a `stat_window::StateLog<NdiSource>`, pure, the same mechanism as the worker's `LogGate`, which keeps a…
    - 1969: `health.timing.submit_us` is the NDI submit alone from the GPU (at a switch to the canvas, the held pair's submit and b's canvas picture).
    - 1974: The quiet wait (`program_video_quiet.rs`) runs only while MAX is on (`MaxOut::enabled`): with MAX off nothing goes out over Spout for…
    - 1977: The canvas is `FHD_TARGET`'s size in production (a const assert in `program_output_ndi.rs`); the tests use small canvases and fill the feed…
  - 1980: sp-ndi, the setting, the API
  - 2020: Tests
  - 2054: The gates on the box (the main session)
- 2081: The picture ring, `GpuFrame` and `Side::Gpu` (#279 P2)
  - 2093: The decisions are pure (`ring_state.rs`, Linux-tested, gated):
  - 2138: `ring.rs`: the shared state and the frames.
  - 2153: `win/ring.rs` `PictureRing` (glue, out of the gate):
  - 2168: The compositor (`win/sides.rs` `RingSlots`, glue).
  - 2179: `Side { Cpu(Nv12Picture), Gpu(&GpuFrame) }`
  - 2187: sp-server: `playback/picture.rs`.
  - 2204: #279 P3a puts the slots' counts on `GET /api/v1/program` `gpu` and each pipeline's `RingStats` on `status.video_decode.pipelines` (the next…
  - 2209: **Tests.** sp-gpu: `ring_state_tests.rs`, `ring_tests.rs` (a write waits for a drop, threads with a safe-direction window), the `Side` /…
- 2229: The producer device, the GPU sides on the API, the standby black (#279 P3a)
- 2286: Arena loses its OWN frames while it receives `SP-program-MAX` (#251, 19.10.2026)
  - 2292: Measured on SNV (`diag\wall-bridge\sp_onoff_ab.ps1`, `max_ab.ps1`, `recv_ab.ps1`).
  - 2306: A receiving Arena is the cause. The first suspect was the hand-off: since 0.82.0 (PP, no reports) the shim's `SendSynced` holds Spout's…
  - 2316: ANY receive, not SongPlayer's sender
  - 2404: **The size switch:** `program_max_size` = `WxH` (even sides, 640..=3840 × 360..=2160; anything else = the canvas 3840×2160), read with…
  - 2412: **The switch:** `program_max_spout_send` = `synced` (default, unchanged) | `plain` (0.82.0's `SendTexture`) | `release_then_wait` (the…
  - 2439: **The size:** `program_max_size` = `WxH` (trimmed; even sides, the width 640..=3840, the height 360..=2160; anything else, absent included…
  - 2458: How to judge any wall change from now on:
- 2467: HLSL at runtime
- 2477: The gates

<!-- rules-split 2e983a11 99f2a81b 68c7e324 9ce6bc9e 8a08e325 c8b3d162 17e3d3b2 80b48fdc 69b88e01 -->

## Newest sections, in full

## The gates

[… the earlier parts of this section are in the reference file]

- The off-Windows `Compositor` (`stub.rs`) is an uninhabited struct (it
  holds an `Infallible`) with a `PhantomData<*const ()>`, so it is neither
  `Send` nor `Sync`, like the Windows type: code moving it across threads
  fails the Linux build too. `new` / `new_warp` return `Unsupported`; its
  methods are `mutants::skip`, since no value exists to call them on. The
  off-Windows `SpoutSender` is the same (its `new` takes a `&Compositor`,
  which cannot exist); the registry readers return `Unsupported`.
- The C++ (`vendor/spout2`, `src/win/spout_shim.cpp`) is compiled only by
  the `Build (Windows)` job: `build.rs` returns at once for a non-Windows
  `CARGO_CFG_TARGET_OS`. cargo-mutants never mutates `build.rs` (it
  mutates lib/bin targets only).
- `windows` 0.58 signatures are read from the crate source (download it into
  the scratchpad, `rust-workspace.md`). The traps this crate met:
  - `D3D11_TEXTURE2D_DESC.BindFlags` / `CPUAccessFlags` / `MiscFlags`, and
    `D3D11_BUFFER_DESC.BindFlags`, are `u32`, but the constants are `i32`
    newtypes: write `D3D11_BIND_RENDER_TARGET.0 as u32`.
    `RenderTargetWriteMask` is a `u8`.
  - An interface argument takes `&Child` for a parent parameter
    (`&ID3D11Texture2D` where `ID3D11Resource` is asked, `&ID3D11Query` for
    `ID3D11Asynchronous`).
  - `None` for an optional interface or `HMODULE` parameter infers.
  - `GetData` maps `S_FALSE` to `Ok`: read the BOOL it writes.
  - Any binding that ends in `.ok()` reads EVERY non-negative HRESULT as
    `Ok`: `IDXGIKeyedMutex::AcquireSync`'s `WAIT_TIMEOUT` (0x102) and
    `WAIT_ABANDONED` (0x80) included (#279 P0). Where a success code
    means "not acquired", call the vtable entry
    (`(Interface::vtable(x).AcquireSync)(Interface::as_raw(x), ..)`) and
    judge the raw HRESULT in a pure fn (`probe::acquire_step`).
- `tests/warp.rs` is `#![cfg(windows)]`. The `Build (Windows)` job runs it
  (`cargo test --workspace`). Linux compiles it to an empty test binary.
- S2's sp-server side (`playback/program_max.rs`, `program_max_worker.rs`)
  is NOT excluded from the mutation gate: every decision runs on Linux over
  the fake GPU. Only the Windows glue is `mutants::skip`: `spawn_max_thread`
  (`#[cfg(windows)]`), `SpoutGpu::sender` and the two one-line trait impls
  on `Compositor` / `SpoutSender` (off Windows no compositor exists to call
  them on). `SpoutGpu::compositor` stays gated: off Windows it is
  `Unsupported`, which `off_windows_the_production_gpu_is_unsupported`
  pins through the worker. #239: `SpoutGpu::fhd_sender` and the
  `listed_size` impl on `SpoutSender` are glue too (`mutants::skip`).
  #251 step 2: the traits and `SpoutGpu` live in `program_max_gpu.rs`;
  `MaxCompositor for sp_gpu::Compositor`'s `add_target` /
  `remove_target` / `draw_us` are glue too (`mutants::skip`; the WARP
  real-loop test drives them on Windows); `SpoutGpu::fhd_compositor` is
  gone (no second compositor). #279 P1b: its `enable_uyvy` /
  `disable_uyvy` / `read_uyvy` are glue too (the decisions are
  `program_max_ndi.rs`'s, over the fake), and `SpoutGpu::sender` takes
  the MAX target. #243
  follow-up: `SpoutListLock`'s `holder`, `sentinel_ended` and
  `stop_sentinel` are glue too (`mutants::skip`); its `start_sentinel`
  stays gated (`off_windows_the_production_list_is_neither_read_nor_waited_on`),
  and `ListWatch` / `ListSide` carry every decision
  (`program_max_list_tests.rs`, over `FakeList`).
