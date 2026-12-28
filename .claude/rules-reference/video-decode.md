# Full text of `.claude/rules/video-decode.md` (kept by `airuleset.py rules-split`)

# The Media Foundation video reader: GPU-resident, software when that cannot be (#223 S3b, #279)

Design: #223 revision 3, R3-4 point 2 (comment 5979609879); the S0 result
that asked for it (comment 5981771378: 4K AV1 95 %, 4K VP9 93 % of the
frame period in software); the anchors and MF facts (comment 5990523303); the GPU-resident path and the end
of its settings: #279 comments 6244390810 and 8142563232 (P5).

## The modes

`MediaFoundationVideoReader::open_with(path, DecodeMode)`:

- **`GpuResident(Arc<ProducerGpu>)`** (#279): what EVERY song opens in,
  with no setting for it. The reader gets the pipeline's producer device
  (`sp_gpu::ProducerGpu`: the compositor's adapter rule `pick_adapter`,
  made with `D3D11_CREATE_DEVICE_VIDEO_SUPPORT`, multithread-protected)
  through a DXGI device manager (`MFCreateDXGIDeviceManager` +
  `ResetDevice`, `MF_SOURCE_READER_D3D_MANAGER`). The decoder MFT then
  decodes with DXVA (NVDEC) and hands each picture over as a sample with
  ONE `MFCreateDXGISurfaceBuffer` buffer over a slice of its
  `D3D11_BIND_DECODER` texture array; the reader COPIES it into a slot of
  the producer's ring. No byte comes to RAM ("GPU-resident decode" below).
- **`Software`** (the type's default): what a song gets with no producer
  (off Windows, no device, the card's memory full, the 30 s backoff) and
  what every fall back ends in. A source reader with
  `MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS` and NO
  Direct3D device, NV12 negotiated, each sample
  `ConvertToContiguousBuffer` + `Lock` into a `frame_pool` buffer, stride
  `MF_MT_DEFAULT_STRIDE`. Without a device manager Microsoft's decoder MFTs
  get no Direct3D device and decode on the CPU: S0 measured exactly that on
  the box. (A vendor's own hardware decoder MFT could decode on its GPU into
  system memory without a device; the reader would still report
  `software` for its pictures: system memory is all it can see.)
- The mode depends on the FILE alone. An item that fades (#376, #392) stays
  on the card: its frames carry the fade (`GpuFrame::into_faded`) and the
  compositor applies it (`gpu-max.md`).
- #279 P5 deleted the read-back mode (`Hardware`, `Lock2DSize`) with the
  settings `video_hw_decode` and `video_decode`; migration V60 deletes their
  rows.

## The software picture is its VISIBLE aperture (#388 review item 3)

- Since #388 a presentation photo is imported at its own aspect, so its
  width is often no multiple of 16 (3001×4003 → 810×1080, 816×1088
  coded). Media Foundation's software H.264 decoder turns its current type
  to the PADDED size at the first picture (CI run 39081688670: 160×120 →
  160×128, the native aperture shown), and the software reader took each
  picture's size from that type: the padding went out as picture (a strip
  the photo does not have, its aspect off; 1080p H.264 songs decoded in
  software were 1088 rows).
- `lock_video_buffer` now reads the current type (size, stride,
  `MF_MT_MINIMUM_DISPLAY_APERTURE`, `mf_scaled::area_of`) BEFORE the lock
  and copies only the visible picture: `sp_decoder::nv12_visible::
  visible_copy` (pure, crate root, Linux-tested, in the mutation gate):
  the aperture at the origin, else the reader's `reference` (the native
  size, or a scaled open's requested one) by `hw_decode::visible_size`,
  the D3D path's own rule. Its luma rows are the buffer's first ones, its
  chroma rows copied from `stride × decoded height` (after ALL the decoded
  luma rows), the stride kept. No padding, or a buffer too short for the
  decoded layout: handed over as before.
- Windows pin: `tests/mf_padded_photo.rs` decodes `fixtures/
  photo_202x120.mp4` (made as the import makes a photo, `regen.sh`; 208×128
  coded) through the software reader and compares its 202×120 with
  ffmpeg's decode byte for byte (`photo_202x120.nv12`): a wrong size,
  stride, chroma offset or edge fails. The 160×120 fixture's
  `decodes_first_nv12_frame` still admits 120..=136 rows; it now reads 120.

## The picture's size on the D3D11 path

- **The picture's size is the STREAM's, never the current type's on the
  D3D11 path** (#223 follow-up, 9.10.2026: a green strip at the bottom of
  some songs on the wall and in Presenter). NVDEC pads the surface AND the
  current type's `MF_MT_FRAME_SIZE` to 16 rows: the decode bench on
  the D3D11 path gave 1920×1080 AV1 → 1920×1088, 2048×858 → 2048×864,
  2560×1350 → 2560×1360 (software: the stream's size), and those rows are
  no picture (Y = U = V = 0 = green). The reader reads the native
  (compressed) type's `MF_MT_FRAME_SIZE` at open (`native_frame_size`) and
  hands every D3D11 picture over at `hw_decode::visible_size(decoded,
  native)`: the top-left native-size rect when it fits, else the decoded
  size. Every height that is not a multiple of 16 was hit (AV1 1080p, the
  1350 / 1098 / 1182 / 858 widescreen songs); 1440 / 1280 / 1072 / 720
  were not. Check a fix on the box with the bench (with and without `resident`
  must report the same size).

## The decode cap (#282): a picture larger than `max_resolution` is decoded scaled

Design: #282 comment 6233842555 (Approach 1); the lane's implementation
note, comment 6233930202 (its "+15 rows on the D3D path" and "a scaled
D3D picture counts as hardware" were superseded by review rounds 1–2,
below). Asked as a lever until #279 (the GPU-resident path): the wall's
jumps back follow the bytes SongPlayer moves (#251 comment 6232632646).
The owner then made it a permanent switch per site (ROZHODNUTÉ on #282,
17.10.2026: "musi byt sposob to zmenit"), so `max_resolution` caps
download AND decode for good. SNV runs it at 1440 since 17.10.2026 15:09Z
(the box A/B on #282: 10-15× fewer jumps back under NVENC, from two ABA
rounds of 40 s takes on one AV1 song: a regression check, not a proof of a
frame-exact path). The follow-up lane's design is #282 comment
6241829405.

**Automatic.** `max_resolution` empty = 2160 (`DEFAULT_MAX_RESOLUTION`). The
rule is the download's, so automatic still scales two kinds of file (review
rounds 1–2):

- a picture wider than 16:9 at 2160 rows (DCI 4096×2160 → 3840×2026) is
  scaled on the GPU;
- anything taller than 2160 rows (a portrait 2160×3840 → 1216×2160) is
  scaled too.

- **One knob.** `max_resolution` (Nastavenia "Najvyššie rozlíšenie
  (sťahovanie aj prehrávanie)", with the hint `settings-max-resolution-hint`:
  the owner's per-site switch when 4K is a problem) caps decode through the download's own rule
  `downloader::format::max_resolution(raw)`: automatic = 2160; a number
  clamped to 480..=2160. The 5 s settings task (`video_decode.rs`) applies
  it (`DecodeCap`); the paced producer opens each song with
  `open_with(path, mode, Some(cap))`. A playing song keeps its reader.
- **The size** (`hw_decode::scaled_size`, pure, mutation-gated): the box is
  cap × 16/9 wide and cap tall, both rounded down to even (`decode_box`;
  1080 → 1920×1080, 480 → 852×480). A picture inside it → `None`: it opens
  EXACTLY as before. A larger one is scaled by min(box w / w, box h / h):
  the side that binds takes the box's size, the other is rounded to the
  nearest even (a tie upwards), each ≥ 2. 3840×2160 at 1080 → 1920×1080;
  3840×1606 → 1920×804; 4096×2160 at 2160 → 3840×2026. The cross products
  are u128 (no overflow at any `u32`).
- **The open** (`video/mf_reader.rs::create`, the scaled half in
  `video/mf_reader_scaled.rs` and the Media Foundation reads in
  `video/mf_scaled.rs`): the first source reader is made as before and only
  read for the native type (no output type set yet, so no decoder MFT is
  loaded). A scaled open makes a SECOND reader (`open_scaled` →
  `source_reader(.., advanced)`) with
  `MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING` = 1
  (`MF_READWRITE_DISABLE_CONVERTERS` must stay unset). Microsoft: the
  source reader then inserts a video processor and "attempts to match" the
  output type's frame rate, frame size, interlace mode, pixel aspect and
  subtype (for the pixel aspect, see the next bullet).
  On the D3D path it is D3D11-aware and scales on the GPU before the copy
  into the ring. In software it scales on the CPU.
- **The scaled output type** (`mf_scaled::ScaledType::apply`) carries:
  - `MF_MT_FRAME_SIZE` = the scaled size;
  - `MF_MT_PIXEL_ASPECT_RATIO` = `hw_decode::scaled_pixel_aspect`, the
    native display aspect kept exactly (3840×1606 → 1920×804 is 804:803).
    Whether the reader keeps it is unproven for our NV12 output. Wine's
    Windows-run `test_source_reader_aspect_ratio`
    (`dlls/mfreadwrite/tests/mfplat.c`, "Aspect ratio in output type is
    ignored") shows an ARGB32 output's ratio absent from the current type
    (with no frame size the reader rescales by the INPUT's aspect; with
    one, the frame size wins). CI's software 66×50 edge bands prove the
    picture fills the frame, not which attribute fills it: 66×50 at 100:99
    is the native 4:3, so either way the same picture comes out. The
    negotiated ratio is printed by the CI log (`out_pixel_aspect`, the
    software path) and by the box's open INFO (`pixel_aspect_out`, the
    D3D11 path);
  - the native type's `MF_MT_YUV_MATRIX` and `MF_MT_VIDEO_NOMINAL_RANGE`
    when it has them, so that the processor need not convert colour. That
    is the intent, unproven: Microsoft's matched attributes do not list
    colour, and the box's hue check is the proof. A size-based default,
    e.g. BT.601 for an SD output, would shift the hues the compositor
    reads as BT.709.

  It carries NO frame rate (review round 2). A rate of ours could start
  the processor's frame-rate conversion when the decoder reports another
  rate, putting a periodic repeated picture on the wall. The reader reports
  the processor type's rate, else the native type's
  (`hw_decode::scaled_frame_rate`), never the 29.97 guess for a scaled open.
- **Never a dead song, no green strip.** Each of these is a refusal:
  - the negotiated type is not EXACTLY the requested size
    (`hw_decode::scale_took`), on the D3D path too. Behind the processor
    the output type is ours and the picture fills it, so a padded type
    would be picture the copy cuts off;
  - the decoder's padding could reach the processor
    (`hw_decode::scaled_open_safe`, the green strip; review round 3). The
    decoder's output type is read from the reader's chain at open
    (`IMFSourceReaderEx::GetTransformForStream` → the
    `MFT_CATEGORY_VIDEO_DECODER` → `GetOutputCurrentType(0)`: its
    `MF_MT_FRAME_SIZE` and `MF_MT_MINIMUM_DISPLAY_APERTURE`):
    - padding seen at open without exactly the native aperture refuses;
    - on the D3D path NVDEC may learn its padded size only at the first
      frame, AFTER this check (a VP9 / AV1 sample entry carries no frame
      header). So there a stream that is not whole 16-pixel blocks
      (3840×1606, 2560×1350) is scaled only when the decoder already shows
      the native aperture at open, and an unreadable chain refuses it.
      NVDEC's 16-row padding cannot reach whole blocks (3840×2160,
      2560×1440, 4096×2160), so the 16:9 majority keeps the lever UNLESS
      the decoder shows padding at open without the native aperture: that
      refuses on any size. Seen on SNV (17.10.2026, AV1 3840×2160, D3D11):
      the decoder showed `3840×2160`, no aperture, at open;
    - in software only the padding seen at open refuses, and an unreadable
      chain is let through with a WARN naming the file (the same WARN
      lets a D3D11 stream of whole blocks through; it names `path`). What
      is PROVEN of the software decoders: CI run 39040435639 printed the
      runner's H.264 software decoder (the line names no MFT) showing
      `160×120`, no aperture, AT OPEN for the fixture coded 160×128; at
      its FIRST PICTURE the same decoder turns to `160×128` WITH the native
      aperture `(0, 0, 160×120)` and range 2 (CI run 39081688670's `at the
      first picture` lines), so its padding never reaches the processor.
      The VP9 / AV1 software decoders are not proven;
  - Media Foundation refuses the attribute or the type.

  A refusal logs WARN `mf_reader: the scaled open was refused; this file
  decodes at its own size` (the error names the negotiated size or the
  decoder's output), counts `scale_refusals` +1, and configures the first
  reader unscaled. A padded TEXTURE with an exact type is fine: the copy
  takes the even box of the visible size.
- One INFO per scaled open: `mf_reader: opened scaled to the decode cap
  (#282); the decoder's own path is not visible behind the video
  processor`, `scaled_opens` +1. Its fields:
  - `from`, `to`, `pixel_aspect`, `path` (D3D11 / software);
  - `decoder`: what the decoder hands the processor, `Ok(DecoderOutput
    {size, aperture, colour})` or why the chain could not be read;
  - `chain`: the source reader's transforms in order (`Decoder`,
    `VideoProcessor`, `Other(<category GUID>)`, or the `Error` that ended
    the walk);
  - `native_aperture`: the native type's `MF_MT_GEOMETRIC_APERTURE`;
  - `colour_native` / `colour_out` / `colour_decoder`: the matrix and the
    nominal range (`MF_MT_YUV_MATRIX`: 1 = BT.709, 2 = BT.601;
    `MF_MT_VIDEO_NOMINAL_RANGE`: 1 = full, 2 = 16..235) of the native type
    (put on the scaled type), the negotiated scaled type and the decoder's
    output. Whether `colour_out` keeps each value the native type states
    (ours, `ScaledType::apply`) is NOT proven: the reader may drop it as it
    drops an ARGB32 output's pixel aspect (above). The CI test fails only
    where the native type states a value and the scaled type states
    another; the CI fixture most likely states none. Only two STATED,
    unequal values of `colour_out` and `colour_decoder` suggest a
    conversion; an unstated (`None`) side says nothing (the processor then
    takes some default of its own: reasoned, not measured). The proof
    stays the hue check against the uncapped song;
  - `pixel_aspect_out`: the negotiated type's pixel aspect
    (`out_pixel_aspect`; `None` = not stated, or Media Foundation did
    not answer).

- **The first scaled picture** (#282 follow-up): the decoder MFT found at
  the open is kept and its output type read again ONCE there, then let go,
  with no `GetTransformForStream` call mid-stream (Microsoft: drain the
  reader before calling it). One INFO `mf_reader: the decoder's output at
  the first scaled picture (#282)` with `at_open`, `at_first_picture` and
  `padding_in_reach` (`hw_decode::padding_reaches_processor` on the new
  type against the stream's own size; also in the facts,
  `first_picture_padding_in_reach`). On the box, `padding_in_reach=true`
  is where the green strip is expected (NVDEC padded after the open's
  check; that the processor crops only by `MF_MT_MINIMUM_DISPLAY_APERTURE`
  was reasoned in review, not measured): look at that file's bottom rows
  on MAX.
- The reader's `scaled_from()` is the stream's own size;
  `scaled_decoder_output()` and `scaled_open_facts()` (doc-hidden,
  `ScaledOpenFacts`, `video/mod.rs` re-exports it) are what the open read.
- **Where the code lives:** the reader's scaled half (`open_scaled`, its
  log lines, the first picture's re-read, the accessors) is the CHILD
  module `video/mf_reader_scaled.rs` (`#[path = "mf_reader_scaled.rs"]
  mod scaled;` inside `mf_reader.rs`, resolved next to it). As a child it
  reaches the reader's private fields and `source_reader` / `configure`,
  so `mf_reader.rs` (900 lines) stayed under the cap with no field made
  `pub(super)`. The chain walk and the Media Foundation reads are
  `mf_scaled.rs` (`read_chain`: every transform up to
  `MF_E_INVALIDINDEX`, the first decoder's output; Microsoft: a decoder
  sits at index 0).
- **The reference size.** With scaling, `visible_size`'s reference is the
  REQUESTED size (`hw_decode::visible_reference`), never the native one
  (it never fits a scaled surface).
- **The path label.** A scaled picture lies in the video processor's
  texture, which carries no `D3D11_BIND_DECODER`, so it tells nothing of
  the DECODER's path. `DecodePath::of_surface(bind_flags, scaled)` labels
  every DXGI surface of a scaled open `hardware` (the bench's
  `decode_path`: on the GPU), and `hw_decode::decoder_path_visible` keeps
  its first picture out of `gpu_decodes` AND `mf_software` (no "hardware
  decode active" INFO, no "MF decodes this file in software" WARN). So
  with the cap in force the 16.10 software-decode guard (`mf_software`)
  is blind for scaled songs: a decoder MFT falling back to software behind
  the processor (a GPU with no decoder for the codec) shows only in the
  bench's timings (a scaled 4K hardware run far slower than ~20 ms a
  picture is not NVDEC).
- **A mid-stream software reopen keeps the cap** (`max_height` on the
  reader) but judges the scale afresh on the new decoder
  (`scaled_open_safe`), so the size can change mid-song EITHER way: a
  D3D11 open that scaled, then a refused reopen, goes on at the stream's
  own size; a D3D11 open that was refused (not whole blocks, no aperture
  shown), then a software reopen that scales, goes on at the scaled
  size. The compositor places any size. It counts in `scaled_opens` (or
  `scale_refusals`) again, and the reopen's first picture re-reads its
  own decoder. CI pins the software one: `tests/mf_decode_cap.rs`
  `a_reopen_after_a_decode_error_keeps_the_decode_cap`.
- **Which readers take the cap.** The paced producer and the decode bench
  (the cap in force: set `max_resolution` back to automatic to bench a 4K
  sample at 4K; the report
  carries `max_height` and `scaled_from`). The video upgrade's facts and
  the repair's codec open with `None`: they measure the FILE (a 4K file
  read at 1080 would look 1080 to the upgrade worker, which would download
  it again).
- **Telemetry:** `status.video_decode.max_height` (the cap in force),
  `scaled_opens`, `scale_refusals` (`hw_counters()`, process-wide, any
  mode; `gpu_decodes` / `mf_software` count no scaled open).
- **Tests:** `hw_decode_tests_scale.rs` (Linux; every pin from a scratch
  model that also killed each listed mutant), `video_decode_tests.rs` (the
  cap from the setting, the JSON names), `diag/decode_bench_tests.rs` (the
  report's two facts), and on Windows `tests/mf_decode_cap.rs`:
  - the software reader on the 160×120 fixture (coded 160×128) with a cap
    of 60 hands every picture over at 80×60 (stride 80, `scaled_from`
    160×120, one scaled open);
  - the timestamps and the frame rate (as a ratio) equal the unscaled
    reader's;
  - the picture is compared region by region: a 4×4 grid of luma means
    and the four edge bands, tolerance 6. Reviewer-measured maxima over all
    90 pictures with ffmpeg stand-ins:
    - correct scalers: grid ≤ 4.95 (fast_bilinear; the others ≤ 2.9),
      bands ≤ 1.34;
    - defects: ≥ 7.0 (a 1-column pillarbox on the grid; its bands 38), a
      range conversion 10.8.

    One whole-picture mean cannot see a range conversion here, because the
    fixture's mean (111.4) sits near that conversion's fixed point (113.3);
  - a cap of 50 (66×50, pixel aspect 100:99) must fill the frame: edge
    bands, tolerance 10, correct ≤ 7.2, a 1 px letterbox ≥ 25;
  - caps of 120 and 2160 change nothing (no facts either);
  - an injected refusal (`refuse_next_scaled_open_for_test`, doc-hidden)
    plays the file unscaled with `scale_refusals` +1. The hook returns a
    guard (`ScaledOpenRefusal`, `#[must_use]`) whose drop disarms it, so
    a test that panics before its open never refuses a sibling's
    (`a_dropped_refusal_guard_refuses_no_later_scaled_open`);
  - a seek on a scaled reader (60 pictures, then back to the middle)
    lands where the unscaled reader's lands, every picture after it
    80×60, nothing reopened;
  - an injected decode error on a scaled reader: the software reopen is
    scaled too (`scaled_opens` +1), no picture lost or doubled.

  Each scaled open writes to stderr (the CI log) what MF negotiated and
  its whole `ScaledOpenFacts`, and after the first picture the decoder's
  output at the open and at the first picture. Every scaled open made
  through the `open_scaled` helper asserts:
  - the chain is the decoder at index 0 and a transform (not an `Error`)
    after it;
  - the decoder's output was read (`scaled_decoder_output()` Some);
  - where the native type states a colour value, the negotiated type
    states no other (the CI fixture most likely states none: no VUI
    signal type, no `colr` box, so this is most likely vacuous there).

  The tests that decode from the first picture (cap 60, cap 50, the
  seek, the reopen's second open) also assert the re-read (`Some(Ok)`)
  and that the padding check ran. Two runner premises sit in their own
  tests, each proven only once its first CI run passes, so a runner that
  disagrees fails there alone:
  - `the_first_picture_shows_no_decoder_padding_in_reach` pins
    `first_picture_padding_in_reach` `Some(false)`. The fixture fills its
    frame, so this pins that the check reads the stream's own size. Its
    premise: the decoder shows its crop as
    `MF_MT_MINIMUM_DISPLAY_APERTURE`, or no padding at all (Wine's H.264
    decoder tests);
  - `a_scaled_open_lists_the_video_processor_in_its_chain` pins the
    processor's CATEGORY. Evidence for the chain's shape: Microsoft (a
    decoder at index 0) and Wine's conformance tests, which run against
    Windows (`dlls/mfreadwrite/tests/mfplat.c`: "the video processor can
    be accessed at index 1 with
    MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING", index 2 =
    `MF_E_INVALIDINDEX`; with no conversion needed, the decoder alone).
    Neither proves the category on Windows (Wine's own reader reports
    `MFT_CATEGORY_VIDEO_PROCESSOR`); if the test fails, the stderr line
    before it names the chain.
- **Box checks (CI cannot run the D3D path):**
  - PATCH `max_resolution` to 1080 and wait 5 s. Then run the decode
    bench with `"resident": true` on a 4K sample, for EACH 4K codec (VP9, AV1,
    H.264), over the whole file (`ended: end_of_stream`), and again with
    the setting back to automatic. Expect:
    - `width` / `height` = the scaled size, with `scaled_from` and
      `max_height` set;
    - `frames` and `source_fps` equal to the uncapped run's. Unequal
      means frame-rate conversion: a repeated picture;
    - a mean well under the uncapped run's;
    - the log's `opened scaled to the decode cap` line says `path="D3D11"`
      and names the `decoder` output, the `chain` (a `VideoProcessor`
      after the `Decoder`), the colours (two stated, unequal values of
      `colour_out` and `colour_decoder` suggest a conversion: check the
      hues) and `pixel_aspect_out` (the D3D11 path's answer to whether the
      reader keeps the output ratio); the `at the first scaled picture`
      line says
      `at_first_picture=Ok(…)` and `padding_in_reach=false` (a failed
      re-read also prints `false`).
  - Play a 4K song: `status.video_decode.scaled_opens` +1 and
    `scale_refusals` +0. A refusal's WARN names the negotiated size or the
    decoder's padding. `pipelines[].ring.vram_mb` is that of the
    scaled size.
  - A widescreen 4K song whose rows are not a multiple of 16 (3840×1606:
    NVDEC pads to 1616): it is scaled only if the decoder showed the native
    aperture at open (the INFO's `decoder`), else refused (WARN,
    `scale_refusals`) and played at 4K as before. When it plays scaled,
    always look at MAX's / the wall's bottom rows for a green line (the
    check runs at open, the decoder's type can change at the first
    frame; the `at the first scaled picture` INFO's
    `padding_in_reach=true` is that case, by the model).

    The exact fix if such songs must scale too (review round 1): ONE
    reader with `IMFSourceReaderEx::AddTransformForStream`, inserting a
    `CLSID_VideoProcessorMFT` whose `IMFVideoProcessorControl::
    SetSourceRectangle` is the native picture, so the geometry is ours.
  - A 2560×1350 or 3840×1606 song at 1080 (a fraction of a pixel off the
    aspect): check for a black column or row at MAX's / the wall's edges.
    Check the colours too: no hue shift against the uncapped song.

## Which path really decoded (read from the pictures, not from the mode)

- The path is INFERRED from each picture (never from the mode): a picture
  in a DECODER texture is taken to have come out of the GPU decoder. CI
  never sees a real decoder texture (no GPU, and WARP refuses the video
  device, below); the box bench is the proof (`diag-bench.md`: cross-check a
  `"software"` label against
  the timings). In detail: a DXGI surface whose texture carries
  `D3D11_BIND_DECODER` (0x200; Microsoft: a DXVA decoder's output array
  "should include the D3D11_BIND_DECODER flag") counts as the GPU
  decoder's. A system-memory picture, or one a software decoder uploaded
  into a texture without that flag, does not (`DecodePath::of_picture(bind
  flags)`).
  Microsoft's "Supporting Direct3D 11 Video Decoding in Media Foundation":
  a decoder that finds no configuration on the device "must fall back to
  software decoding" (the device manager is withdrawn, the type
  renegotiated). So a `GpuResident` reader can decode in software without any
  error: the box's GPU without a decoder for a codec. (Not `windows-latest`'s
  WARP: it refuses the video device at feature level 11.x, so a reader on it
  falls back at open.)
- `decode_path()` = the last picture's path, `None` before the first;
  `path_changes()` = how often a picture's path differed from the one
  before it, a fall back's too (`PathTracker::changes`; the bench's
  `path_changes`); `hw_adapter()`, `hw_fallback()`. `hw_decode::PathTracker::observe` notes,
  while the reader runs on the D3D path: its FIRST picture, counted
  (`hw_counters().first_picture`) and logged (INFO `mf_reader: hardware
  decode active (decoder surfaces, D3D11_BIND_DECODER)`, or WARN
  `mf_reader: the D3D11 path is set up, but Media Foundation decodes this
  file in software`), and any later CHANGE of path with no error (MF's
  decoder changing its mind mid-file), counted (`path_changed`) and
  logged (WARN `mf_reader: the decode path changed mid-file with no
  error`, `from` / `to`).

## Never a dead song

- A `GpuResident` open that fails (a dead producer ring, MF refusing the
  manager) opens the file in software: WARN
  `mf_reader: hardware decode did not open; …`, `hw_fallback` `open: …`.
  Only a file that does not open in software either is an error.
- A decode error on the D3D path (a lost device, a surface the ring
  refuses, a ring full past its bound, anything but `FrameAlloc`: `hw_decode::on_decode_error`)
  reopens the file in software ONCE (`hw_decode::FallbackGate`: armed when
  the reader opens on the D3D path, used up by the reopen): WARN
  `mf_reader: a decode error on the
  D3D11 path; …`, `hw_fallback` `mid-stream: …`. `hw_decode::Resume` seeks
  to the last picture handed over (or the last seek's target when none was
  since), and the pictures through it are dropped (MF lands on the keyframe
  before the position): no picture lost or handed over twice. They are
  dropped by timestamp BEFORE any copy (`Resume::skips`), but each is
  still decoded, in software: up to one GOP, several seconds for a 4K AV1
  file, during which the paced output repeats its last picture AND plays
  silence: the producer pulls audio with the video (`next_synced`), so a
  blocked `next_frame` starves the audio too and the pacer's underrun
  path fills it. Expect a multi-second A/V gap after a lost device. A
  second
  error goes to the caller, as before S3b.
- `HwCounters` (`sp_decoder::hw_counters()`, process-wide, every
  `GpuResident` open, the bench's too;
  `resident_opens` counts the ones on the D3D path):
  `requested` (counted before the open,
  so a file that then opens nowhere counts only there), `gpu_decodes`,
  `mf_software`, `open_fallbacks`, `mid_stream_fallbacks`,
  `path_changes`, `last_fallback`. A fall back is counted once the file
  has opened in software (a file that opens nowhere is only the error).

## The cap's task and the telemetry (`sp-server/src/playback/video_decode.rs`)

- `start` (lib.rs, before the pipelines) applies `max_resolution` to the
  process value (`global()`, a `DecodeCap`), then a task re-reads it every
  5 s. The PACED producer (`pipeline_paced.rs::run_decode_producer`) opens
  each song in the mode `PipelineGpu::song_mode()` gives, at the cap: a
  change applies from the next song, a playing song keeps its reader.
- **Software decode is no lever while the PC plays to a room** (#251 comment
  6221372473, 16.10.2026, during an event; #317, 13.11.2026). Every song
  from 17:01 to 17:43Z decoded in software: the Dante Virtual Soundcard's
  ASIO callbacks came late or early, 12–40 a minute against 4–8, and the
  audio popped at FOH. It stopped with the first GPU-decoded song. The total
  CPU stayed at 1–2 %: MF's software decoder is BURSTY, not heavy on
  average, so a CPU reading never clears it. It did not cure the wall
  judder either, and it tripled SP-program's NDI submit time. So it is only
  the fall back of a single file, and there is no switch for it.
- `GET /api/v1/status` → `video_decode {hw_requested, gpu_decodes,
  mf_software, open_fallbacks, mid_stream_fallbacks, path_changes,
  last_fallback, max_height, scaled_opens, scale_refusals,
  gpu_resident_opens, vram_refusals, pipelines, stuck_video_readers,
  stuck_video_readers_now}` (the decode cap (#282) + the counters +
  "GPU-resident decode" below + #319's readers
  whose read never returned after their song, `genlock.md` #318; counts
  of FILES since
  the process started, not live state; `#[serde(default)]`, so a missing
  key reads as zero).
- `POST /api/v1/diag/decode-bench` takes `"resident": true` and reports
  `decode_path` / `adapter` / `hw_fallback` (`diag-bench.md`).

## GPU-resident decode (#279)

Design: #279 comments 6244390810 and 8142563232, plan
`docs/superpowers/plans/2026-10-16-gpu-video-path.md` §5.1-§5.3,
§5.8-§5.11. Every song decodes this way; the live preview gets a small
picture out of the ring (`preview.md`).

- **The mode** is read on the paced EMIT thread at the song's open
  (`PipelineGpu::song_mode()`), the decode cap on the decode thread.
- A PAUSED song never reaches the idle fill, so `release_idle` never runs
  for it: its reader, its producer and the slots of its queued frames (about
  14 × 12.4 MB at 4K) stay in VRAM for the whole pause. The card's memory is
  asked at every open instead (below).
- **The producer** (`sp_gpu::ProducerGpu`, `gpu-max.md`) is ONE
  `VideoDevice` and the pipeline's 30-slot `PictureRing` on it, one per
  PIPELINE (`gpu_resident::PipelineGpu`, a `Lease`, in the pipeline's
  `PipelineOutput`):
  - made at the first GPU-resident open (`ProducerGpu::new`) and kept
    across the songs;
  - let go 10 min after the pipeline went idle (`PRODUCER_IDLE_RELEASE`,
    counted from the idle fill's first heartbeat since the last open, so a
    long song never counts as idle), and when the pipeline ends;
  - a producer whose ring died (a lost device, an abandoned key) is
    dropped at the next open (`Lease::take` → `lost()`): the WARN `… was
    lost`, and the next one is made only `PRODUCER_REBUILD_BACKOFF` (30 s)
    later, a failed build likewise; meanwhile the songs decode in software;
  - a song the card has no memory for (`SONG_VRAM_MB`, less what the ring
    holds already) lets the producer go and decodes in software
    (`Leased::NoRoom`, `video_decode.vram_refusals`);
  - it is built on the pipeline's paced EMIT thread
    (`PipelineGpu::song_mode()`, at the song's open, before the decode
    feed attaches; the consumer fills those boundaries, so no hole, only
    a few `consumer_fill_pairs` and late frames), and an idle release
    drops its device and slot textures on that thread at an idle
    heartbeat. The cost falls only at a pipeline's first song, after a
    release or a backoff;
  - the video upgrade's check and the decode bench make one of their own.
- **The open** (`open_with(path, GpuResident(p), cap)`): `HwSession`
  (`video/hw_session.rs`) resets its DXGI device manager to the
  PRODUCER's device, so the decoder's pictures lie on the device of the ring
  they are copied into. A producer whose ring is dead is refused there.
  A failed open falls back to software at open
  (`hw_fallback` `open: …`). The open's INFO names `mode`;
  `HwCounters::resident_opens` (`status.video_decode.gpu_resident_opens`)
  counts the opens on the D3D path.
- **Each picture** (`video/mf_reader_resident.rs::surface_picture`, a
  child of `mf_reader.rs`, through `DxgiSurface::picture`):
  - a DXGI surface is copied into a ring slot (`DxgiSurface::copy_into`
    → `ProducerGpu::copy_from(texture, subresource, visible size)`: the
    slot's key, `CopySubresourceRegion` of the slice's even box, flush,
    release, timed into the ring's copy p99), at `visible_size` (never
    NVDEC's padded rows), its path read off the texture
    (`DecodePath::of_surface`); a scaled open's processor surface is
    copied the same way;
  - the frame is `DecodedVideoFrame.gpu = Some(GpuFrame)`, `data` empty,
    stride one chroma row;
  - a SYSTEM-MEMORY sample (Media Foundation decoding in software behind
    the manager) is read as before: a CPU picture.
- **Never a dead song.** A copy that fails is a decode error (`BufferLock
  "GPU ring: …"`), so `FallbackGate` reopens the file in software once
  (`mid-stream: …`, and the paced producer's WARN that the pictures
  changed kind): a ring full past `RING_WAIT` (100 ms), a dead ring, a
  refused picture, a lost producer device. A lost device kills the ring
  (`GpuError::removed`), so the pipeline's next song drops the producer
  and the 30 s backoff starts.
- **sp-server** (`gpu_resident.rs`, `paced_producer.rs`):
  - a ring frame becomes `Picture::Gpu` (`to_paced_frame`);
  - the producer reports each change of the frames' kind (`KindChange`:
    the song's first frame, a fall back) into the table
    (`note_song_path`): one INFO per song (path, codec, size, ring), a
    WARN for a change mid-song; a song's end clears its row;
  - `status.video_decode` has `gpu_resident_opens`, `vram_refusals`,
    `pipelines [{playlist_id, gpu_decoding, ring
    {slots, in_use, waits, full, dead, copy_us_p99, vram_mb}}]`;
  - the `/api/v1/ndi/health` row's `gpu_decoded` feeds the Player's
    preview slot (`preview.md`).
- **The ring's 30 slots** (`RING_CAPACITY`: 12 + 8 of P2's sizing + the
  program's queue of 10, made only when needed) hold, from ONE pipeline: the 12 queued frames, the producer's
  frame waiting to be pushed, #318: the video reader thread's one picture
  read ahead (waiting in its rendezvous hand-off, `sp_decoder::
  video_thread`), the decoder's `frame_before_end`, the held
  step, the pacer's shown / next frame, the handoff's 2, and the bus's
  pending reorder entries and submit queue (`PROGRAM_PENDING_BOUND` 16,
  `PROGRAM_QUEUE_BOUND` 10, normally 1-3), MAX's queue and the
  compositor's open slots. The steady state is ~17-19 (#318 added the
  reader's one). While `SP-program`'s sender stands still (#425) the
  program's queue fills up (+10); with 20 slots that ended GPU decoding for
  the rest of the song (24.12.2026 23:39 CET), which is why they are counted. Past the 30
  a copy waits `RING_WAIT` (100 ms, counted in `waits`) and, past it, is a
  decode error: the song goes on in software (`full` +1). A longer wait
  would stop the song's sound. The box gate reads `ring.full` (+0 required)
  and reports `waits`.
- **A ring killed while its producer's device is healthy** (review round
  3): the COMPOSITOR losing its own device mid-compose leaves the slot
  keys it held abandoned, and the producer's next write (or the rebuilt
  compositor's draw) kills the ring (`ring_state`'s abandoned rule). A dead
  ring is a decode error: the song reopens in software (up to a GOP of
  silence) and the next one waits the 30 s backoff. It shows as
  `gpu.abandoned` and `max.device_resets` with
  `video_decode.mid_stream_fallbacks`.
- **Tests:**
  - sp-decoder `tests/mf_gpu_resident.rs` (Windows, WARP): a
    decoder-like 2-slice 640×368 NV12 array on the producer's device, its
    slice 1 wrapped as a decoded sample (`copy_texture_as_decoded_sample`,
    doc-hidden) and copied by the reader's own `DxgiSurface::copy_into`,
    draws like an upload of the same picture (worst ≤ 1) and
    unlike slice 0; a picture larger than its surface is refused before any
    slot is taken;
  - `hw_decode_tests.rs` (on Windows GPU-resident modes compare by their
    producer);
  - sp-gpu `tests/ring.rs` (a producer copies a slice and counts it; its
    ring lives until it is killed; a faded slot reads like the picture
    darkened in RAM);
  - sp-server `gpu_resident_tests.rs`, `paced_producer_tests_gpu.rs`,
    `video_decode_tests.rs`.

  WARP refuses the video device, so the D3D decode path into the ring
  runs only on the box: the decode bench with `"resident": true`
  (`diag-bench.md`), and `ring.full`, `gpu.km_acquire_timeouts`,
  `gpu.abandoned`, `gpu.open_failures` and the two fall-back counters, all
  +0 over songs and fades.

## Tests and gates

- `src/video/` is `cfg(windows)` and OUT of the mutation gate
  (`.cargo/mutants.toml`). Every decision is `src/hw_decode.rs` at the
  crate root (in the gate), Linux-tested in `hw_decode_tests.rs`. Keep it
  that way: logic added inside `video/` is untested by the gate. Never put
  a pure helper under `video/` (excluded), nor among
  `audio/symphonia_reader.rs`'s wrapper methods (excluded by type name).
- **WARP refuses the video device on CI, so no WARP reader runs on the D3D
  path there.** On `windows-latest`, `D3D11CreateDevice` on WARP with
  BGRA and `D3D11_CREATE_DEVICE_VIDEO_SUPPORT` at feature level 11.1 / 11.0
  (the call `VideoDevice` makes) returns DXGI_ERROR_UNSUPPORTED (0x887A0004, run
  37293259981). Microsoft's `D3D11_CREATE_DEVICE_FLAG` page says a WARP
  device (and the Basic Render Device) with the flag succeeds; the same
  entry limits video on a pre-WDDM-1.2 driver to feature levels 9.x, which
  may be why an 11.x request is refused. Three S3b tests built on that page
  failed on correct code. A runner capability is proven in CI before a test
  rests on it.
- **What proves the hardware path.** DXVA decode is left to the box bench
  (`decode-bench` with `"resident": true` on the box's GPU: `decode_path:
  "hardware"`, `path_changes: 0`, `diag-bench.md`). A seek and a decode
  error (the mid-stream fall back, a lost
  device) ON the D3D path are proven nowhere: the bench neither seeks nor
  forces a fall back. Their code is shared with what CI runs: the seek
  parity and the injected fall back below, and `hw_decode_tests.rs`.
- `tests/mf_hw_decode.rs` (Windows): the way OFF the GPU path, on the H.264
  fixture. A `GpuResident` open on a WARP producer whose ring is dead
  (`ProducerGpu::kill_ring_for_test`, doc-hidden: what a lost device leaves)
  falls back at open with exactly that reason, `requested` and
  `open_fallbacks` +1, every picture `software` and byte-identical to the
  software reader's over the visible 160×120. The counters are process-wide
  and a binary's tests run in parallel, so every test that opens such a
  reader or injects a fall back holds the file's `COUNTERS` lock and pins
  its deltas exactly (`> before` would pass on another test's count). Seek
  parity: each reader decodes 60 pictures
  (past 1 900 ms), then seeks BACK to the middle; the fixture's one
  keyframe is at 0, so a real seek hands over a picture at or before the
  target (a seek that did nothing would hand over the 61st, ~2 000 ms).
- The mid-stream fall back from the D3D path cannot be reached on CI. Its
  code is covered by `fail_next_read_for_test` (doc-hidden: one injected
  decode error, the gate armed) on a software reader, the same on a
  reader that fell back at open (the hook arms the gate such a reader never
  arms itself), and `hw_decode_tests.rs` on Linux. The fixture has ONE
  keyframe (at 0),
  so the reopen decodes pictures 0..=9 again and must drop them; the
  sequence must equal the uninterrupted software one.
- `sp-gpu/tests/video_device.rs` (Windows): WARP makes a BGRA device but
  refuses the same call with the video flag, and `VideoDevice::new_warp`
  reports `GpuError::Api { D3D11CreateDevice, 0x887A0004 }`. Whether the
  listed Basic Render Driver makes the video device is NOT proven (the
  same Microsoft entry), so that test asks the driver with the same
  `D3D11CreateDevice` call and asserts `new_on_listed_adapter` agrees (a
  device with the video API and multithread protection on that adapter,
  or the driver's own HRESULT). A missing video flag fails either way; a
  wrong adapter fails only when the driver accepts (`create_on`'s adapter
  choice is the compositor's, proven by `tests/warp.rs`). It writes the
  driver's answer straight to stderr (past libtest's capture), so every CI
  log shows it. `new()` is the picked adapter or `NoAdapter` (never WARP
  on its own).
- Both CI test jobs run `cargo test --no-fail-fast` (#223 S3b: the failing
  `mf_hw_decode` binary had stopped the run before sp-gpu's and
  sp-server's tests ran). The release-mode sp-decoder step also runs after
  a failed debug test step, never on a cancelled run (`!cancelled()`).
- `windows` 0.58 traps met here: `IMFDXGIBuffer::
  GetResource(&ID3D11Texture2D::IID, &mut raw)` returns an AddRef'd raw
  pointer (`ID3D11Texture2D::from_raw` takes it); `ID3D11Texture2D::GetDesc`
  and `CreateTexture2D` need `Win32_Graphics_Dxgi_Common`;
  `SetMultithreadProtected` and `MFCreateDXGISurfaceBuffer` take a `BOOL`
  (`TRUE` / `FALSE`), not a `bool`; `CreateTexture2D(&desc, Some(&init),
  Some(&mut tex))` works because `Some(&x)` coerces into the
  `Option<*const T>` the binding asks for; an interface goes into a
  `Param<IUnknown>` as `&iface`.

## A box without the VP9 / AV1 Video Extensions opens no YouTube file (#229, 6.10.2026)

Media Foundation decodes VP9 and AV1 only through the Store's VP9 / AV1
Video Extensions. A Windows 11 IoT LTSC box (resolume-pp) has neither. On it,
every cached video fails to open in both modes: the GPU open falls back,
then software fails with "No video: SetCurrentMediaType failed: No suitable
transform". Before blaming the reader, check `Get-AppxPackage -AllUsers` for
`Microsoft.VP9VideoExtensions` / `Microsoft.AV1VideoExtension`. SNV runs VP9
1.2.20.0 and AV1 2.0.35.0. `win-resolume-ops` "PP site" has the winget
install.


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
