---
paths:
  - "crates/sp-ndi/src/receive*.rs"
  - "crates/sp-ndi/src/receiver*.rs"
  - "crates/sp-server/src/playback/ndi_runtime*.rs"
---

# Receiving NDI: the SDK's receive half (`sp-ndi/src/receive.rs`, `receiver.rs`)

Its one user is the NDI item of a presentation (`playback/ndi_item.rs`,
`presentations.md` "A computer over NDI is an item too").

- The layouts and signatures were copied from the official headers
  (`Processing.NDI.{Recv,FrameSync,Find,structs}.h`). The DistroAV repo vendors
  them under `lib/ndi/`. Things that are easy to get wrong:
  - `NDIlib_framesync_capture_audio` / `free_audio` take
    **`NDIlib_audio_frame_v2_t`**: planar float with `channel_stride_in_bytes`
    and NO FourCC field. It is not v3; the `_v2` suffixed functions are the v3
    ones.
  - A received video frame's FourCC is read as a plain `u32`
    (`NDIlib_video_frame_v2_recv_t`). The send-side Rust enum would be UB on an
    unknown value.
  - `NDIlib_recv_create_v3_t` field order: `source_to_connect_to`,
    `color_format`, `bandwidth`, `allow_video_fields`, `p_ndi_recv_name`.
  - The `offset_of` tests pin every 64-bit offset. Never edit a struct without
    them.
- The receive symbols are resolved OPTIONALLY (`NdiLib::recv: Option<RecvFns>`):
  a runtime without them keeps `SP-program` working, there is just no
  receiving.
- **Which library** (#423): the setting `ndi_library` = `ndi` (default) or
  `nstack` (`C:\ProgramData\nstack\current\nstack.dll`, never a path from the
  settings: they are written over the LAN). Read at SongPlayer's start. An
  nstack that does not open leaves the closed library in use;
  `ndi.runtime.library` of `GET /api/v1/program` names the one in use, its
  version and nstack's error. Its own notes come into the log as `nstack: …`.
  Only a version that keeps `adapters.allowed` (0.4.0 or newer) may lie there:
  NDI must never appear on the Dante network. That line names the PC's address:
  a PC that gets another one for good needs it changed there by hand, a restart
  alone leaves nstack on no network (its log: `this machine is on none of them
  now`).
- `RealNdiReceiveBackend::new(runtime)` shares the sender's ONE
  `NdiRuntime` span (#357, `sp-ndi/src/runtime.rs`): its last holder's drop is
  its `NDIlib_destroy`.
- **`RealNdiReceiveBackend` locks PER receiver and PER FrameSync**
  (`handle_table::HandleTable`), NEVER one lock across every SDK call: a
  receiver's destroy takes ~0.5 s, and calls on other handles must not wait
  for it. A destroy still waits for a capture in flight on the SAME instance.
  Pinned over FAKE SDK functions (`receive.rs`
  `calls_on_one_instance_never_wait_for_a_slow_call_on_another`): the mock has
  no lock and cannot show it. The per-call pass-throughs stay
  `mutants::skip`: the real functions need the runtime.
- The colour format is `NDIlib_recv_color_format_fastest` with
  `allow_video_fields = false` and the highest bandwidth. A source without
  alpha comes as UYVY, one with alpha as UYVA, whose FIRST plane is UYVY, so
  one converter covers both. `frame_format_type` 1 (progressive) and 0
  (interleaved) are WHOLE frames; a single field (2 / 3) may still come with
  `fastest`, so the caller checks.
- `NdiFrameSync` (RAII) destroys the FrameSync BEFORE its receiver, the SDK's
  order. `capture_video` / `capture_audio` return guards that free the frame
  on drop and borrow the pair, so a frame can never outlive it. The all-zero
  frame (no video yet) is freed too.
- A FrameSync repeat has the same timecode AND the same data pointer; another
  buffer with the same timecode is a new frame.
- `MockNdiReceiveBackend` (`sp_ndi::test_util`) is scripted with frames plus a
  per-capture SCHEDULE: the same index twice is a FrameSync repeat, a skipped
  index a drop, `None` the all-zero frame. Every recorder it exposes is
  asserted in `receiver_tests.rs` (per-package mutation gate).

## The NDI runtime span (#357)

A holder of a receive backend follows the span (`ndi_runtime::holders`,
`InputFollow`): when the `ndi-runtime` supervisor re-inits NDI (a new span
binds the PC's current addresses), it drops its receiver and its backend, or
the change waits for it and `SP-program` with it.

The address watch (`ndi_runtime::addresses`, 1 s poll) judges each address
with the Dante guard's set (`dante_guard::global().subnets()`), which keeps
a Dante address's subnet while the address is away (`lan-mdns.md`). Live
test of an address change on a box: NEVER add a static IP to a
DHCP-enabled adapter (`New-NetIPAddress` on resolume-snv's `Ethernet 4`,
19.12.2026 05:11 CET: the DHCP address and the default route went, the
box was off the LAN for 2.5 min, Dante70 lost its address for 9 s). The
re-init itself is proven on a hosted runner (the rebind probe) and by
`POST /api/v1/program/ndi-reinit`; an address change on a box needs the
owner's window and a path that leaves the LAN address alone.
