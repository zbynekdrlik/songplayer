---
paths:
  - "crates/**/*.rs"
  - "Cargo.toml"
---

# Rust workspace — the 1000-line cap and the cargo-fmt reorder trap

The full text of this rule is in `.claude/rules-reference/rust-workspace.md`, which is not loaded automatically: before you change this area, grep that file for the topic, or take the line number from the index, and read that section there.

## Index of the full text (line number: section)

- 5: Hard 1000-line-per-`.rs` CI cap
- 33: A function that starts returning a GUARD: move its callers in the same commit (#282 follow-up)
- 44: A wider `let` binding in a file AT the 1000-line cap can push it over via rustfmt (#198 item 8)
- 58: rustfmt breaks a `foo(long::path::bar(arg()))` nested call into 3 lines even under ~94 cols (#207)
- 74: A method chain wider than 60 cols is split into one line per call, even with `.await` (#209)
- 82: Line-neutral "handle sub-case, else fall through" in a file AT the cap: a match-guard arm (#207)
- 99: `cargo fmt --all` reorders `crates/sp-server/src/db/models.rs` — REVERT it
- 111: sp-ui / src-tauri are OUTSIDE the workspace
- 116: RED commit: real logic with ONE wrong constant
  - 129: Pick the WRONG constant so it is NOT an arithmetic identity: shipping a RED `produced_ms() = count * 1` (GREEN `* 500`) trips…
  - 136: Likewise avoid a RED constant at an unsigned type's minimum (`0`) or maximum (`u32::MAX`) when that makes one side of the comparison…
  - 143: always false: `x < 0` and `x > MAX`;
  - 144: always true: `x >= 0` and `x <= MAX`;
  - 145: really `==`: `x <= 0` and `x >= MAX`.
  - 147: `x > 0` or `x < MAX` does not trigger it.
  - 152: A wrong-constant RED for a whole NEW module proves only the tests that depend on that constant (#217 review round 3).
  - 160: A new pure step inside an existing pipeline fn: test it THROUGH that fn, and ship the module as a shell in RED
  - 172: Deriving exact expected values (#217).
  - 184: A counter kept across runs (a closed-run accumulator) needs a test with a non-zero count in EACH run
  - 193: Python 3.12+ `sum()` of floats is compensated (Neumaier), Rust's is a plain left fold (#233 lane 2):
  - 198: For a state machine, also FUZZ the model against invariants (#215 rounds 4–6).
  - 207: Drive a timer-driven state machine with a LATE consumer too (#221 review round 3).
- 217: A field type change on the TIER-0 box: rewrite EVERY value form (#144, 10.10.2026)
- 247: Moving a string or a call: grep the source-scan tests first (#144, 10.10.2026)
- 256: Linux clippy `-D warnings` traps that compile clean on Windows (#162)
  - 260: A `pub(crate)` fn called ONLY inside a `#[cfg(windows)]` block is dead_code on Linux
  - 266: Deleting a fn's ONLY non-test consumer orphans a TYPE import to test-only → `unused_imports` in the lib target (#201 r2).
  - 275: An RAII guard field held ONLY for its Drop is `dead_code` "never read" — a `_` prefix does NOT suppress it (that only silences…
  - 282: A guard held across `.await` in a SPAWNED (Send) worker future must itself be `Send`.
  - 290: `clippy::duplicated_attributes`
  - 294: `clippy::too_many_arguments` fires at 8+ args, not 7.
  - 297: `clippy::manual_slice_fill`
  - 300: `clippy::collapsible_if` in edition 2024 wants a let-chain
  - 304: `clippy::manual_div_ceil`
  - 312: `clippy::manual_clamp` on `x.min(CONST).max(CONST)`
  - 316: `clippy::manual_contains`
  - 324: `clippy::never_loop` is DENY-by-default
  - 331: `clippy::result_large_err` and a tungstenite handshake callback
  - 340: `clippy::nonminimal_bool` rewrites `!opt.is_some_and(|x| …)`
  - 347: `clippy::type_complexity` on a test's known-value table
  - 355: `clippy::explicit_auto_deref` on `&mut *guard`
  - 365: `clippy::field_reassign_with_default` on a test fixture
  - 372: `clippy::assertions_on_constants` on `assert!(SOME_CONST)`
  - 377: `#[must_use]` goes on the TYPE, not also on a fn that returns it
  - 383: Moving Windows-only code into a shared helper can orphan a `#[cfg(windows)] use`
  - 390: A helper called only from `#[cfg(windows)]` code: a `pub fn` re-exported by `pub use` from the `pub mod` needs no allow
  - 395: `clippy::ptr_arg` on an off-Windows stub that mirrors a Windows `&mut Vec` parameter
- 403: Toolchain drift: CI's stable Rust moves under an unchanged tree (Rust 1.99, 3.10.2026)
- 432: sqlx-sqlite: never mix a numbered `?NNN` with a bare `?` (#229 review round 9)
- 447: sqlx 0.9: a built SQL string goes in `sqlx::AssertSqlSafe` (#296)
- 481: Two compile errors review rounds missed (#218/#219 integration)
  - 486: `json!(5_000_000_000)` is an `i32` literal → `overflowing_literals` (deny-by-default).
  - 490: A guard passed to a generic `impl Fn(&T)` does NOT deref-coerce.
  - 502: `f(&mut x.lock().await)` does NOT deref-coerce a guard → E0308
  - 508: Splitting a fn: a `String` param that becomes `&str` leaves `f(&req_id)` behind → `clippy::needless_borrow`
  - 512: `&Box<dyn Trait>` passed where `&dyn Trait` is expected is E0277
  - 518: Moving a fn out of a file can orphan its `///` lines
  - 523: A test file that newly names a parent type must import it: E0422
  - 530: A new field on a struct that a TEST builds by literal is E0063 for the whole test target
  - 535: An enum variant that gains a field breaks every PATTERN of it: E0023
  - 543: A single-writer ring that a reader must never block: a seqlock of atomics per slot
  - 551: An opaque `impl Fn` bound to a local keeps its borrow to the end of the scope → E0505 on a later move
  - 566: A closure that returns an async method's future borrowing the closure's own argument is E0515
  - 572: A borrow returned from ONE branch lives for the whole function → E0502 on a later mutation of the same field
- 581: A sweep test too slow for the mutation gate: census it, then sample (#381)
- 597: A persistent worker pool with borrowed jobs (#223 follow-up; the pool left with the CPU picture path, #279 P5)
- 627: Spawn order is not execution order — never order work by spawning it (#221)
- 646: A unit test that hardcodes a PLATFORM-specific value fails on the Windows job (#189)
  - 658: A file's time or size read through `read_dir` can lag on NTFS
  - 666: A WARP (runner) premise is proven in CI before a test rests on it
  - 673: A `#[cfg(windows)]` OS-thread spawn reached from a unit-tested fn RUNS on the Windows job
  - 682: A fix in `#[cfg(windows)]` code still gets its RED
  - 689: Proving a wait PUMPS the thread's window messages, with no window
  - 699: An engine test must not count the test pipeline's replies (release 0.68.0 blockers).
  - 712: Never key a "stale event" check on a tokio task id.
  - 717: A "nothing was sent while X" test must use a NEW value.
- 722: Doc-comment lists: blank `//!`/`///` line before the paragraph that follows
- 748: A long-lived `JoinSet` must be JOINED, not only spawned and aborted (#219)
- 762: Format BEFORE every commit, RED commits included
- 772: Staying under the 1000-line cap when adding a big trait method (#203)
- 788: `use super::*` in a `#[path]` test submodule: import what the test uses explicitly
- 799: RED for a REFACTOR (not just a wrong constant) — #203
  - 813: A LOCK-SCOPE refactor uses the same pattern (#147 r11, `sp-ndi/handle_table.rs`).
  - 828: A RED for a new state machine or a restructure (#217 addendum 3, three rounds).
  - 856: A RED whose new tests call a CHANGED signature (#215 review rounds 3–5).
  - 872: A fix that moves a threshold which existing tests pin, or adds a field to a status struct that tests compare as a literal (#210 part 2).
  - 883: A fix that replaces a field the tests read (#223).
  - 893: When a production output's picture size becomes fixed, tests that named a boundary's owner by the wire size go blind (#223).
  - 899: When the fix makes a parameter DEAD (it removes, not adds, an input) — RED → GREEN → refactor (#224).
  - 908: Changing what a shared counter means (#224 review rounds 1–2).
  - 917: `cargo fmt` can take minutes on a loaded box.
  - 923: A RED for a wire-protocol feature runs against the OLD code (#221 L2).
  - 945: `cargo mutants --in-diff <range> --list` compiles nothing (#215).
    - 949: In a worktree lane, and after merging origin/dev into it
    - 961: Give a review dispatch the merged base SHA, not `origin/dev`
    - 966: The worktree Bash guard refuses `cd <wt> && python3 - <<EOF` edits
    - 982: A recursive grep over the repo's `.claude` dir trips the credential-store hook
    - 988: The worktree guard also refuses any command that NAMES `.git`
    - 996: A fast killer test helps only if it RUNS early
    - 1005: A test's own wait must end well under the mutant's timeout
    - 1009: Run the local diff gate in shards from a worktree lane
    - 1021: A large diff's local gate: filter the per-mutant tests
    - 1029: A new `PacingStats` field must read its `Default` until the pacer's first emit
    - 1034: An in-process lock serializes nothing under nextest
    - 1054: A NEW file is missing from `git diff <base>` until git tracks it
    - 1058: cargo-mutants 27 turns `|=` only into `&=`, not `^=`.
    - 1059: It turns a match guard into `true` / `false`, and `==` into `!=`.
    - 1060: `a && b && c` parses as `(a && b) && c`, so its two `&&`→`||` mutants are `(a || b) && c` and `(a && b) || c` — never `a || (b && c)`.
    - 1063: It generates NO mutant inside a macro's arguments (#144): `format!("key {} of {total}", key_index + 1)` lists no `+` mutant, and neither…
    - 1068: It generates NO mutant for a plain assignment (`self.flag = false;`) or for an `if` condition that is a bare variable (`if…
    - 1074: The same holds for a CALL STATEMENT whose result is discarded (`self.finish_push("hide_title_now", result);`): no mutant, so pin its effect…
    - 1086: **Resuming a stopped lane** (#279 P3a, 19.10.2026): its scratch dir (`lane-<n>/edits/`) may hold anchor-asserted edit scripts written but…
    - 1091: A comment added INSIDE a fn body puts that whole fn in the diff's list
    - 1098: It never SWAPS a method or a field for its sibling (`pop_front` ↔ `pop_back`, `front()` ↔ `back()`, `first` ↔ `last`) — #221 review round…
    - 1104: A ring of N slots is tested with N distinct values in turn
    - 1111: A branch whose ONLY effect is a log line survives the gate
    - 1121: A timing pin at ONE phase can be phase-lucky
    - 1129: A clamp or a cap's bound is visible only where it BINDS
    - 1136: A match GUARD that is always true where it sits (`ShowTitle { .. } if self.recovery_sent_this_step` when the step has always fired an event…
    - 1142: A mutation that cannot compile (`&&`→`||` inside a let-chain) is "unviable": it costs a build but cannot fail the gate.
    - 1144: A binary op inside a `const` initializer IS mutated
    - 1152: `(at - plane) % ds` where `plane` is a multiple of `ds` (a plane or row edge): the `-`→`+` mutant gives the SAME remainder, so it is…
    - 1157: The same trap inside a modular difference (#251, `compose_offset`): `(a % p + p - b % p) % p` lists `a % p` → `a + p`, and the outer `% p`…
    - 1164: Key the harness by `line:col`, not by hand-named switches (#233 lane 2).
    - 1173: A Python mutation harness for a pure kernel (#215 addendum 3).
    - 1183: Two levels that both chunk the same run make the inner index always 0
    - 1190: A new early return in front of pinned comparisons can silently orphan their killers
    - 1200: A tightened gate in FRONT of another one makes that one's test vacuous
    - 1215: A HANG fails the gate exactly like a survivor
  - 1253: `tokio::select!` drops the branch futures before a handler runs
- 1259: Untrusted input never goes through `serde_json::Value`'s own `Deserialize` (#221 L2b review)
- 1278: Binary test fixtures: byte-string literals, not long hex strings (#221 L2b)
- 1288: `-D warnings` rejects `temporary.as_ptr()` in tests — bind the value first (#203 r2b)
- 1299: Diff-scoped mutation gate runs PER PACKAGE — a `test_util` accessor needs a test in ITS OWN crate (#203)
- 1311: Diff-scoped mutation gate: a new `pub fn` reachable only from `#[cfg(windows)]` needs a direct Linux test (#203)
- 1380: Inserting a `mod` before a `#[cfg(test)]` test module STEALS the gate (#192 r5)
- 1395: An HTTP handler test goes through the real router, never a copy of its SQL (#144)
- 1403: A cross-crate test-only helper must be `#[doc(hidden)] pub`, NOT `#[cfg(test)]` (#203 2b)
- 1415: Testing a process-global static pool shared across a whole test binary (#203 2b)
- 1442: A test-only serial lock held across `.await` must be a `tokio::sync::Mutex` (#184 G2 + G0.1, twice in one night)
- 1454: Which windows-sys feature a Win32 call needs: read the crate source (#210 part 2)
- 1487: Scripted edits after `cargo fmt`: assert the anchor, never a silent `str.replace` (#212)
- 1517: "Never blocks / never waits" tests: gates and thread names, never wall-time thresholds (#212 follow-up)
  - 1524: **Prove WHERE a call ran.** Have the mock record `thread::current().name()` per call and assert…
  - 1528: Prove the caller does not WAIT.
  - 1532: An awaited `mpsc` send to a queue that drains only while a peer is connected (cg OBS's command queue) is a stall
  - 1540: A held call proves only what happened BEFORE it
  - 1548: Use "must NOT happen yet" windows only in the safe direction.
  - 1551: Pace virtual time for loop tests.
  - 1554: On a paused clock a helper's OWN timeout is a timer too
  - 1559: A production bound a wire test must never reach is a parameter
  - 1565: A spin / wait loop on a real clock: witness each step, never time it
  - 1579: **FFI lock scope** (`mutants::skip` code that needs a runtime).
  - 1585: A value published by another thread is read only after waiting for THIS event's value
  - 1588: A server-side deadline is tested with a WITNESS, not a sleep window
- 1603: A test that asks whether a process-wide wake-up was rung: count it per thread (#392 review)
- 1613: A log-capture test: never the only registered dispatcher (#229 review round 14)
- 1629: A paused-clock test that awaits SQLite: hold auto-advance off (#229)
- 1663: Mutants of one sp-server area in minutes: a small crate of its own (#364)

<!-- rules-split aad97afd 3d19003d 9ce6bc9e d48eb1f0 c5fc4aa7 447037a4 618a4a11 275cc0aa 773aa23c cc976d19 ace8df74 e115e6bb 7b97faa8 2d845f73 7c4ccec4 76a5c1f2 0ec8dc76 -->

## Newest sections, in full

## "Never blocks / never waits" tests: gates and thread names, never wall-time thresholds (#212 follow-up)

[… the earlier parts of this section are in the reference file]

- **FFI lock scope** (`mutants::skip` code that needs a runtime). Move the SDK
  calls into a struct built from the `unsafe extern "C" fn` pointer table
  (`receive.rs` `RecvHandles`). Test it with fake `unsafe extern "C" fn`s whose
  gate is a `static Mutex/Condvar`. Only one test may use those statics.
  Never let a fake panic: unwinding out of `extern "C"` aborts the whole test
  binary.
- **A value published by another thread is read only after waiting for THIS
  event's value** (e.g. `last_connect_ms >= 400`), never for "any value". An
  earlier event's late write can overwrite it.
- **A server-side deadline is tested with a WITNESS, not a sleep window**
  (#213, `remote/session_tests.rs`).
  - To prove "an identified client is NOT closed at the identify deadline",
    connect a LATER client that never identifies. Its close, or its dropped
    handshake, proves the earlier deadline passed; the first client must
    still be served.
  - On a short-deadline rig, RETRY a connect / identify that the deadline
    won under a stall (`connect_in_time`, `identified_in_time`, bounded by
    the test timeout). Retry only the errors the deadline really produces:
    `tungstenite::Error::Io` / `ProtocolError::HandshakeIncomplete`, a 4007,
    or (Windows) a reset that discarded the close frame. Anything else
    panics.
  - A 600 ms "must still work" sleep is exactly the window a ptrace stall
    fails on correct code.

## A test that asks whether a process-wide wake-up was rung: count it per thread (#392 review)

A `static` `tokio::sync::Notify` (`peer::playlist_fx_push::wake()`) is shared
by every test of `cargo test`'s one process: a stored permit from another
test's call makes "it was rung" pass vacuously, and a waiter can take another
test's wake-up. Count the calls in a `#[cfg(test)] thread_local!` `Cell` bumped
inside the function (`playlist_fx_push::changes()`), and pin `before + 1`
exactly: a `#[tokio::test]` (current-thread runtime) runs its router calls
(`oneshot`, no spawn) on the test's own thread.

## A log-capture test: never the only registered dispatcher (#229 review round 14)

tracing caches a callsite's interest the first time it is hit. While ONE
scoped subscriber (`with_default` / `set_default`) is the only registered
dispatcher and no global default is set, tracing-core asks only the CALLING
thread's default (`Dispatchers::has_just_one`, tracing-core 0.1.36
`callsite.rs`): a parallel test that hits the same `info!` first, on a
thread with no default, caches it as `never`, and the capturing test
misses its own line on correct code. With a second dispatcher registered every callsite is asked of all
of them (`sometimes`), and registering a scoped default rebuilds every
cached interest. So every capture goes through `crate::test_log::capturing`,
which installs a global `NoSubscriber` once (`std::sync::Once`,
`set_global_default`, its error ignored). Never build a capture subscriber
by hand; never call a global `fmt().init()` in a test (it would panic on
the global already set).

## A paused-clock test that awaits SQLite: hold auto-advance off (#229)

Under `#[tokio::test(start_paused = true)]` the runtime AUTO-ADVANCES the
clock to the next timer whenever it has nothing to run. SQLite answers on
its own thread and sqlx's acquire timeout (30 s) is a tokio timer, so a DB
await jumps the clock to that timeout and fails with `PoolTimedOut`
(`worker_tests_idle_gate.rs`, CI run 34926435178); the pool's 10-minute
reaper sleep is another target. A test that needs exact virtual instants
around engine DB work (`failure_retry_tests.rs`, the Plays at 0/5/35/… s):

- Hold auto-advance off for the whole test: a running `spawn_blocking` task
  inhibits it (tokio `time::pause` docs; `BlockingSchedule` counts it).
  `let (_hold, held) = std::sync::mpsc::channel::<()>();
  tokio::task::spawn_blocking(move || { let _ = held.recv(); });` FIRST,
  before the rig's migrations. `_hold` (named, not `_`) drops at the end,
  which ends the task.
- Move the clock yourself, only to the deadline you wait for:
  `tokio::time::advance(due.saturating_duration_since(Instant::now())).await`,
  reading `due` from the engine (a deadline field production also reads,
  never a test-only one: `dead_code`). Then await the event; the runtime
  fires the due timer when it parks.
- No tokio timeout can bound a wait then (it never fires, or fires early):
  bound it in REAL time with a `std::thread` that sleeps and sends on a
  `oneshot`, selected against the event (`real_time_watchdog`, 30 s). A
  mutant that drops the retry then fails the test instead of hanging it.
- Bound the loop structurally (`for _ in 0..64`): the old code's Plays at
  0 s never move the clock, so a time-only exit would spin forever.

**`include_str!` of a repo script in a test: never match across a line break
as written (#322, CI 44472799589).** The Windows runner checks text files
out with CRLF, so `script.contains("…{\n    return …")` passes on Linux and
fails in Build (Windows). Normalise first
(`include_str!(…).replace("\r\n", "\n")`) or match one line at a time.
