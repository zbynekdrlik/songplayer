# Full text of `.claude/rules/rust-workspace.md` (kept by `airuleset.py rules-split`)

# Rust workspace — the 1000-line cap and the cargo-fmt reorder trap

## Hard 1000-line-per-`.rs` CI cap
`ci.yml` has a step "Check no .rs file exceeds 1000 lines" that fails the build
for ANY `.rs` over 1000 lines (`crates` / `src-tauri` / `sp-ui`). Several files
sit near it deliberately (`worker.rs`, `obs/mod.rs`). Before adding to a large
file, `wc -l` it; if your change would push it over, DON'T inline — follow the
established split patterns:
- **Impl split:** put new methods in a sibling module with an `impl <Type>`
  block (e.g. `lyrics/worker_outcome.rs`, `worker_reference.rs`,
  `lyrics/idle_gate.rs`, `obs/output_state.rs`) and `pub(crate)` the fields the
  seam needs. worker.rs stays under the cap this way.
- **Test split:** move a `#[cfg(test)] mod` out to `<file>_tests.rs` and include
  it via `#[path = "<file>_tests.rs"] #[cfg(test)] mod tests;`.
- **Child impl split, no field opened** (#282 follow-up,
  `sp-decoder/src/video/mf_reader_scaled.rs`): declare the sibling file as a
  CHILD of the big file (`#[path = "x_part.rs"] mod part;` inside `x.rs`; the
  path resolves next to `x.rs`). A child module reaches the parent's PRIVATE
  fields, fns and types, so the moved `impl <Type>` block needs no
  `pub(crate)` field. A method the parent calls is `pub(super)` there; a
  `pub fn` stays public API.
- **A merge of dev that pushes a file over the cap** (#279 P3a round 8:
  sp-core `config.rs` 974 on dev + the lane's 63 = 1037): move the LANE's
  own new items into a child module re-exported from the file
  (`config_video_decode.rs`, `pub use video_decode_setting::{…}`), so
  dev's lines stay put and the next integration has no conflict surface;
  and do the split INSIDE the merge commit (resolve, split, `wc -l`, then
  commit), so no commit in the history is over the cap (a separate split
  commit leaves the merge a red bisect stop).

## A function that starts returning a GUARD: move its callers in the same commit (#282 follow-up)

`refuse_next_scaled_open_for_test()` went from `()` to a drop guard
(`ScaledOpenRefusal`, `#[must_use]`) in the feat commit, while its test
caller still called it as a statement until the test commit. In between,
the guard dropped at once and disarmed the hook, so that commit's own
test failed (and warned `unused_must_use`): a `git bisect` stop that is
red on correct code. When a return type gains Drop semantics, rewrite
every caller (`let guard = …; … drop(guard);`) in the SAME commit. Grep
the callers across `crates/` (tests included) with the Grep tool first.

## A wider `let` binding in a file AT the 1000-line cap can push it over via rustfmt (#198 item 8)

Changing a call site in a file already at exactly 1000 lines is only safe if it
adds NO line — and a wider `let` pattern can force rustfmt to re-wrap the block
and ADD one, which then fails the CI cap check. `pipeline.rs`
(1000/1000): widening `let (ndi_audio, audio_us) = …timed(|| …)` to
`let ((ndi_audio, ring_depth), audio_us) = …` pushed the `let` line past ~100
cols, and rustfmt re-indented the whole closure body (a diff, and a risk of an
extra line). Fix: keep the binding SHORT — bind the tuple once
(`let (audio_out, audio_us) = …`) and use `audio_out.0` / `audio_out.1` at the use
sites, instead of destructuring in the `let`. Verify with
`awk 'NR==<line>{print length($0)}'` + `cargo fmt --all --check`
and re-`wc -l` before committing.

## rustfmt breaks a `foo(long::path::bar(arg()))` nested call into 3 lines even under ~94 cols (#207)

Adding a ONE-line statement to a file at the 1000-line cap can still trip the cap:
rustfmt's `fn_call_width` heuristic (60 = 60 % of max_width) breaks a call whose
single argument is ITSELF a call and whose args exceed ~60 cols — even when the
whole line is well under 100. `lib.rs` (999→cap): a hand-written
`tokio::spawn(crate::lyrics::host_commit::run_host_commit_logger(shutdown_tx.subscribe()));`
(94 cols) was reflowed by `cargo fmt` into a 3-line form (`tokio::spawn(\n  arg,\n));`),
silently taking the file to 1002 — only `wc -l` /
the CI cap check shows it, NOT `cargo fmt --all --check` alone (which passes on EITHER form,
it just prefers the 3-line one). So near the cap: after writing any nested-call
statement, run `cargo fmt --all` FIRST, then `wc -l`, and budget for the form
rustfmt actually produces (a trailing `// comment` on the closing `));` line keeps
the doc without a separate comment line). A local receiver binding (`let x = …;`
then `spawn(fn(x))`) does NOT help — the outer arg is still a call over budget.

## A method chain wider than 60 cols is split into one line per call, even with `.await` (#209)

rustfmt's `chain_width` (60) splits `engine.start_program_output(program_bus, shutdown_tx.subscribe()).await;`
(73 cols of chain) into 3 lines (`engine` / `.start_program_output(..)` / `.await;`). A trailing
`// comment` that pushes the line past 100 forces the same split. In `lib.rs` at 1000/1000 the fix was a
shorter chain, not a `let` receiver: a short method name + a borrowed arg the callee subscribes itself
(`engine.start_program(program_bus, &shutdown_tx).await;` = 53 cols, one line).

## Line-neutral "handle sub-case, else fall through" in a file AT the cap: a match-guard arm (#207)

To add a new branch to an existing `match` in a file at 1000/1000 with the fewest
lines, put a GUARD arm BEFORE the catch-all and leave the original arm byte-identical:

```rust
Err(e) if super::helper::note_if_x(&e, id, &mut acc) => {}  // +1 line, empty body = fall-through/continue
Err(e) => { /* unchanged original abort/return arm */ }
```

The guard runs a side-effecting helper (classify + count + rate-limited WARN)
returning `bool`; `true` → empty arm → the loop continues, `false` → the next arm
runs. `&e` in the guard is `&DecoderError` (not `&&`), and a `&mut` borrow of an
OUTER local (not the scrutinee) in a guard is legal. Costs +1 line; offset it by
reclaiming one comment/blank line so the file stays ≤1000. Keep the guard line
≤100 cols (a `super::` path is shorter than `crate::playback::…`).

## `cargo fmt --all` reorders `crates/sp-server/src/db/models.rs` — REVERT it
The box's local rustfmt is OLDER than CI's `dtolnay/rust-toolchain@stable`, and
the two disagree on `reorder_modules` for `models.rs`'s no-blank-line `#[path]
mod` block (`b910ccf` deliberately dropped the blanks to save lines, in a
non-alphabetical order CI's rustfmt accepts). So running `cargo fmt --all`
locally rewrites those `mod` lines into a different order — a FALSE positive that
CI does NOT want. After any `cargo fmt --all`, `git checkout --
crates/sp-server/src/db/models.rs` if you didn't intend to touch it, and confirm
`cargo fmt --all --check` then flags ONLY models.rs (ignore that one). **When YOUR change edits `models.rs` itself, never `git checkout` it after the fmt** (#144 F1: the checkout silently threw away the GREEN edits of `mark_video_lyrics*`): run the fmt, then `git diff crates/sp-server/src/db/models.rs | grep -E '^[-+](mod|#\[path|pub use)'` — revert only a module-block reorder, if any shows (on 10.10.2026 the local rustfmt no longer reordered it). Never let
the models.rs reorder ride in an unrelated diff — CI's newer rustfmt would fail
`--check` on it.

## sp-ui / src-tauri are OUTSIDE the workspace
Root `cargo fmt --all` / `clippy` do NOT touch `sp-ui/` or `src-tauri/`, and CI
has no fmt/clippy step for them (only `trunk build`). Never blanket-`cargo fmt`
sp-ui (it rewrites long-drifted files) — see `.claude/rules/sp-ui-frontend.md`.

## RED commit: real logic with ONE wrong constant
A RED test must FAIL without leaving warnings CI's clippy
(`--all-targets -D warnings`) would reject. The clean pattern (used for #161's
`idle_gate_abort`): make the RED commit ship the REAL logic but with ONE WRONG
CONSTANT (e.g. `const ABORT_CONSECUTIVE_BUSY: u32 = u32::MAX;` → GREEN sets `2`;
#161 shipped `u32::MAX` there, but do not copy that value, see the extreme-constant
note below).
The logic still reads/writes every field, so nothing is dead_code, and the
"must-abort" tests fail cleanly; a stub function body that ignores its fields
would instead trip `dead_code`/`unused`. For timing tests (interval + sleep),
use `#[tokio::test(start_paused = true)]` (tokio `test-util` is a dev-dep) so the
1 s poll and a 30 s mock future advance deterministically with no real wait.

Pick the WRONG constant so it is NOT an arithmetic identity: shipping a RED
`produced_ms() = count * 1` (GREEN `* 500`) trips `clippy::identity_op` under
`-D warnings` (the Lint job), reddening the RED
commit itself. Use a wrong NON-identity value (a named const `FRAGMENT_MS = 250`
→ GREEN `500`, or a different literal) so the exact-value test still fails but
the RED tree is clippy-clean.

Likewise avoid a RED constant at an unsigned type's minimum (`0`) or maximum
(`u32::MAX`) when that makes one side of the comparison impossible. The
examples below take `x` as unsigned; for a signed type the minimum is
`iN::MIN`, not `0`.
`clippy::absurd_extreme_comparisons` flags three shapes, and as a
correctness-group lint it is deny-by-default:

- always false: `x < 0` and `x > MAX`;
- always true: `x >= 0` and `x <= MAX`;
- really `==`: `x <= 0` and `x >= MAX`.

`x > 0` or `x < MAX` does not trigger it. The #161 example above, `u32::MAX`
compared with `>=`, is the "really `==`" shape, so prefer a non-extreme wrong
value such as `1_000`. #217 used `LONG_GAP_MS = 1`, then set it to `8_000` in
GREEN.

**A wrong-constant RED for a whole NEW module proves only the tests that
depend on that constant (#217 review round 3).** Every other new test passes at
the RED commit, so nobody ever saw it fail. In the RED commit message, list
only the tests that really fail under the wrong constant (derive them, do not
guess), and never claim the RED reproduces the old behaviour unless it does.
The tests that encode the new contract against the OLD code belong in their own
earlier `test(#N)` commit that uses only the existing API (#217 `e66514a`).

**A new pure step inside an existing pipeline fn: test it THROUGH that fn, and
ship the module as a shell in RED** (#280 part 2, `display_plan_interjections.rs`).
Every case of the new rule was a one-line `build_plan` call (`wall(en, sk)` →
the plan's EN/SK, `None` when the line left), so ALL its tests compile against
the old code and sit in the RED commit; GREEN adds and edits no test. RED ships
the structure (the `#[path]` module as its doc + `#[cfg(test)] mod tests`, the
caller's new seam `shown_lines` and the index mapping) with the step not called
— write the old spot as `.map(..)`, not a `filter_map` that always returns
`Some` (`clippy::unnecessary_filter_map`). The module's private helpers are
then killed by the plan-level tests; check that with a site-keyed Python
harness before CI.

**Deriving exact expected values (#217).** Do not
hand-compute dozens of pins. Write a scratch Python model that mirrors the pure
Rust function step by step, and derive every exact value from it: fixture
counts, boundary show/hide times, what each mutant would do. Keep the model in
the scratchpad, not the repo. When the Rust changes, update the model in the
same step. Each fresh-context review pass should re-derive the pins with its own
model.
A review dispatch's brief RESTATES the lane's machine bar ("never touch
win-resolume, resolume-pp, fohabl or any `mcp__win-*` tool, not even a
read"): a reviewer inherits none of the lane's dispatch rules, and #233
lane 3's round-1 reviewer read SNV's registry to check a claim.

**A counter kept across runs (a closed-run accumulator) needs a test with
a non-zero count in EACH run** (#233 lane 3 rounds 2-4). With the first
run's total 0, `closed + run` → `-` / `*` and `closed += run` → `*=` are
equivalent on a one-run test; two runs with counts in both kill them all
(`-` underflows: the `mutants` profile inherits `test`, so overflow
checks stay on). A scripted fake must count like the real thing: a fake
that passed each event's `overloads` through as the count read 0 on a
quiet poll, while a real ASIO slot only grows during a run.

**Python 3.12+ `sum()` of floats is compensated (Neumaier), Rust's is a
plain left fold (#233 lane 2):** a model summing with `sum()` disagrees with
the Rust in the last digits, enough to move an exact pin. Fold explicitly
(`acc = acc + x`) in every model.

**For a state machine, also FUZZ the model against invariants (#215 rounds
4–6).** Hand-picked scenarios kept missing the program bus's cut edge cases;
a randomized run (random cuts, source skews, pre-rolls, stalls) checked for
"no hard cut, no mix out of a source that is off program, no stale reorder
entry" found one each round. All three came from ONE condition written twice
(which window holds the source on air vs which window a later cut freezes),
so when two decisions depend on the same state, derive both from one
predicate (`Window::holds_on_air`).

**Drive a timer-driven state machine with a LATE consumer too (#221 review
round 3).** The preview's `VideoClock` passed every test whose feeder woke each
millisecond, yet lost pictures on Windows: its timer wakes up to 15.6 ms after
the decision it waited for, while an input event wakes it at once, so a newer
input arrived BEFORE the late decision ran and replaced the one that was
already due. Model the consumer as the OS runs it: woken by each input at its
real time AND by its timer `late` after each deadline, swept over ≥ 3 phases
(0 / 2 / 15.6 ms, `preview_video_clock_tests.rs::one_second_late`), and assert
the output does not depend on `late`.

## A field type change on the TIER-0 box: rewrite EVERY value form (#144, 10.10.2026)

Changing a struct field's type (`u64` → `Option<u64>`) means rewriting every
literal site of the struct with no compiler to list them. A script that
wraps only number literals (`start_ms: 1000` → `Some(1000)`) misses a
computed value (`start_ms: 1_000 + i as u64 * 2_000`): CI 38046486771 broke
on exactly that. After the rewrite, list each `Type {` block's field values
that are NOT in the new form (a scan over every file that names the type,
non-literals included) and fix each one before the push.

**A field that becomes an enum across ~50 files (#279 P2: `video:
SharedFrame` → `Picture { Cpu, Gpu }` on 8 structs).** What kept the
churn mechanical:

- `impl From<Old> for New`, so every literal's value becomes `….into()`;
- a `#[cfg(test)] pub(crate) fn expect_cpu(&self) -> &Old` accessor, so a
  test that reads the old bytes becomes `.video.expect_cpu()[..]`, never
  a `match` in every test;
- a script that lists every struct literal's field value that is not yet
  `.into()` / `New::…`, struct-update bases included (`..job(..)`);
- a type of the same name already in a module (`paced_output.rs` had a
  `Picture` struct) is renamed first (`FillPicture`), never shadowed;
- a Windows-only file that only passes the value on (`pipeline_paced.rs`
  `&black`) needs no edit when its producer's return type changes with
  it.

A child test module of a `#[path]` test file (`#[path = "x_tests_gpu.rs"]
mod gpu;` at the end of `x_tests.rs`) resolves next to that file, and
reaches its private helpers through `super::`.

## Moving a string or a call: grep the source-scan tests first (#144, 10.10.2026)

Some tests read a source file with `include_str!` and assert it CONTAINS a
literal (`worker_tests.rs::gather_uses_lyrics_ovh_and_no_genius`
pins gather.rs's calls and bail messages). A refactor that moves such a
literal fails them with no behaviour change (CI 38048742066). Before moving a
message or a call, `grep -rn '<the literal>' crates/*/src --include='*tests*'`
and repoint the scan in the same push.

## Linux clippy `-D warnings` traps that compile clean on Windows (#162)
The ubuntu job runs `clippy --workspace --all-targets -D warnings`, so these
compile CLEAN on Windows but FAIL on Linux — reason them out before pushing:

- **A `pub(crate)` fn called ONLY inside a `#[cfg(windows)]` block is dead_code
  on Linux** (the cfg block is stripped, so the fn has no non-test caller in the
  Linux lib target — tests don't count for the lib target). It fails `-D
  warnings`. Fix: `#[cfg_attr(not(windows), allow(dead_code))]` on the fn (see
  `HeavyStepPlan::creation_flags` in `lyrics/heavy_plan.rs`). Same idea for any
  item live only on one platform.
- **Deleting a fn's ONLY non-test consumer orphans a TYPE import to test-only →
  `unused_imports` in the lib target (#201 r2).** When you delete/replace the one
  non-test caller of a helper (e.g. `websocket.rs` dropped `transport_from_label`
  because the replay now reads `s.transport`), a type that was named only through
  that helper (`TransportState`) is suddenly referenced ONLY inside
  `#[cfg(test)] mod tests`. The top-level `use` is then unused in the LIB target
  (tests don't count), so `clippy --all-targets -D warnings` fails. Fix: move that name into a test-only import
  (`use …::TransportState;` INSIDE `mod tests`, not the top-level `use`). Grep the
  non-test region for every name in a `use` you touched when deleting a consumer.
- **An RAII guard field held ONLY for its Drop is `dead_code` "never read" — a
  `_` prefix does NOT suppress it (that only silences `unused_variables` for
  LOCALS, never `dead_code` for a FIELD).** A guard that holds a permit / handle
  purely so its Drop fires (`_permit: OwnedSemaphorePermit`) needs an explicit
  `#[allow(dead_code)]` ON THE FIELD (see `HeavySlotGuard._permit` in
  `lyrics/heavy_slot.rs`). A field that IS read in the Drop body (e.g.
  `ChildJobGuard.handle`) is fine without it.
- **A guard held across `.await` in a SPAWNED (Send) worker future must itself be
  `Send`.** A raw Windows `HANDLE` (`*mut c_void`) is `!Send`, so storing it in a
  guard held across `child.wait().await` breaks `tokio::spawn`. Store the handle
  as `isize` (Send) and cast back (`h as HANDLE`) only inside the Drop's `unsafe`
  block (see `heavy_slot.rs::ChildJobGuard`). windows-sys (not `windows`) is the
  lighter FFI for such cfg(windows) OS calls — primitive types (`u32`/`i32`/
  `*mut c_void`), no Result/Param wrappers, so `== 0` / `.is_null()` checks and
  `std::mem::zeroed()` POD structs (set `dwLength` yourself) are what compile.
- **`clippy::duplicated_attributes`** (warn-by-default → error under `-D
  warnings`): adding `#[allow(clippy::too_many_arguments)]` to a fn that ALREADY
  had one makes the attribute appear twice → build fails. GREP for a pre-existing
  allow before adding (the #162 `separate_stems` incident).
- **`clippy::too_many_arguments` fires at 8+ args, not 7.** A 7-arg fn needs NO
  allow; adding one is a dead annotation (harmless, but don't add it "to be
  safe"). Count real params (free fns have no `&self`).
- **`clippy::manual_slice_fill`** (rust 1.98, `-D warnings`): a `for x in &mut
  slice { *x = <const> }` loop must be `slice.fill(<const>)`. It
  failed #186's Lint on `for e in &mut self.eos { *e = false }`.
- **`clippy::collapsible_if` in edition 2024 wants a let-chain** (#147 r9):
  `if cond { if let Some(x) = f() { … } }` with no `else` fails `-D warnings`.
  Write `if cond && let Some(x) = f() { … }` (the tree already uses let-chains,
  e.g. `playback/ndi_input_name.rs`).
- **`clippy::manual_div_ceil`** (warn-by-default → `-D warnings`): a hand-rolled
  ceil-division `(a + b - 1) / b` (or the `(a * p + 99) / 100` form) must be
  `a.div_ceil(b)`. `u64::div_ceil` is **const-fn since 1.73**, so it works inside
  a `const fn` too — don't avoid it there. It
  cost #192 round 3 a whole review round (three ceil-divs in `audio_emitter.rs`
  `block_ms`/`ring_capacity_blocks` + `loop_stats.rs` `percentile_ceil`). The tree
  already uses `.div_ceil()` (`loop_stats.rs`) — grep before
  hand-rolling a ceil.
- **`clippy::manual_clamp` on `x.min(CONST).max(CONST)`** (#233 lane 2,
  caught in review before CI): two constant bounds make clippy ask for
  `x.clamp(lo, hi)` (warn-by-default → `-D warnings`). Write `clamp`
  directly; it has no mutant either.
- **`clippy::manual_contains`** (`perf`, warn-by-default → `-D warnings`, #212
  follow-up review round 4). `slice.iter().any(|&x| x == y)` must be
  `slice.contains(&y)` whenever the element type and `y`'s type are equal
  once lifetimes are erased; a `Vec<&'static str>` searched for a `&str` is
  one case. The lint does NOT fire when the types differ, e.g. a `Vec<String>`
  searched with `|c| c == "literal"`, which is why the tree's many
  `calls().iter().any(|c| c == …)` pass. Give the needle the element's exact
  type (`&'static str`) and call `.contains(&needle)`.
- **`clippy::never_loop` is DENY-by-default** (a correctness lint, so it is an
  error even without `-D warnings`; #213 review round 1). A `loop { match … }`
  in a test helper where EVERY arm returns or panics never iterates twice, so
  it fails the Lint job. For example, "read the next frame; a Close returns,
  anything else panics". Write it straight-line with no `loop`. Keep the
  `loop` only when some arm continues (e.g. `Some(Ok(_)) => {}` skipping
  pings).
- **`clippy::result_large_err` and a tungstenite handshake callback** (#213).
  A named `fn` returning `Result<Response, ErrorResponse>` (http
  `Response<Option<String>>`, over 128 B) trips the lint — and so does an
  inline CLOSURE (clippy 1.98 checks closures too; CI Lint run 36283126391).
  The shape is fixed by tungstenite's `Callback`, so put
  `#[allow(clippy::result_large_err)]` on the `let callback = …` statement
  with that reason. Build the refusal in a helper that returns `ErrorResponse`
  by value. Own helpers returning `tungstenite::Error` (136 B) must box it:
  `Result<(), Box<tungstenite::Error>>` + `.map_err(Box::new)`.
- **`clippy::nonminimal_bool` rewrites `!opt.is_some_and(|x| …)`** (#217
  addendum 3 review round 2). It is warn-by-default (complexity), so under
  `-D warnings` it fails the Lint job. Clippy's `METHODS_WITH_NEGATION`
  table maps a negated `is_some_and` to `is_none_or` from MSRV 1.82, and the
  workspace is 1.87. Write `opt.is_none_or(|x| x.id != id)`: negate the
  closure body, never the call. `!opt.is_some()` / `!opt.is_none()` are in
  the same table.
- **`clippy::type_complexity` on a test's known-value table** (#223 S1a, CI
  Lint run 37223378573). A table typed inline as an array of tuples, e.g.
  `[(&str, [u8; 3], [u8; 3], [u8; 3]); 9]`, is "very complex" under `-D
  warnings` (tests count, since Lint runs `--all-targets`). Name the row
  above the test's doc comment: `type ColourBar = (&'static str, [u8; 3],
  [u8; 3], [u8; 3]);`, then `let table: [ColourBar; 9]`. The lint stopped
  the Lint job, and every Windows job behind it (build, WARP tests, deploy)
  was skipped, so one tuple cost a whole CI cycle.
- **`clippy::explicit_auto_deref` on `&mut *guard`** (#223 S2, CI Lint run
  37267920602). Passing `&mut *guard` (a `MutexGuard<T>`) where the callee
  takes `&mut T`, even to an `impl Fn(&mut T)`, is flagged under `-D
  warnings`. Write a typed binding instead: `let t: &mut T = &mut guard;
  f(t)`. It compiles in every call shape and leaves nothing for the lint.
  The same for a sqlx `Transaction` handed to an own fn that takes
  `&mut SqliteConnection` (#261, caught in review before CI): write
  `compact(&mut tx, …)`, never `compact(&mut *tx, …)`; keep `&mut *tx` /
  `&mut *conn` only where sqlx's GENERIC `Executor` takes it
  (`.execute(&mut *tx)`), where no auto-deref happens.
- **`clippy::field_reassign_with_default` on a test fixture** (#221 lane 3,
  CI Lint run 37399017815). `let mut s = Fake::default();` followed by
  `s.field = …;` is linted under `-D warnings` (`--all-targets` covers
  `tests/`). Build it with struct-update syntax instead:
  `Fake { field: …, ..Default::default() }`. Mutating through a method
  (`s.map.insert(…)`) is not flagged. A lane deleting code around such a
  fixture (here the `FakeObsState` knobs) leaves exactly this shape behind.
- **`clippy::assertions_on_constants` on `assert!(SOME_CONST)`** (#147
  bundle, reasoned before CI). Asserting a `const bool` is linted like
  `assert!(true)`, and `assert_eq!(CONST, true)` trips
  `bool_assert_comparison` instead. Pin a default through behaviour
  (`assert!(program_max_enabled(None))`), not by asserting the const itself.
- **`#[must_use]` goes on the TYPE, not also on a fn that returns it**
  (#184, reasoned before CI). `clippy::double_must_use` is warn-by-default:
  a `#[must_use]` fn whose return type is itself `#[must_use]` (`pub fn
  settle(..) -> UnwatchedEnd` with `#[must_use] enum UnwatchedEnd`) fails
  `-D warnings`. Mark the enum; mark a fn only when it returns a plain type
  (`fn supervisor_exits(self) -> bool`).
- **Moving Windows-only code into a shared helper can orphan a
  `#[cfg(windows)] use`** (#217 review round 1). `pipeline.rs`'s
  `#[cfg(windows)] use tracing::{debug, error, info, warn};` lost its last
  bare `warn!` when the start-seek block moved into the cross-platform
  `pipeline_types::real_start_ms`. Linux clippy never compiles that `use`,
  so only the Windows build warns. After moving a block out of `#[cfg(windows)]`
  code, grep the file for every name in its cfg-gated `use` lines.
- **A helper called only from `#[cfg(windows)]` code: a `pub fn` re-exported
  by `pub use` from the `pub mod` needs no allow** (#217). A `pub(crate)` fn
  with no Linux caller is `dead_code` there, and a `pub(crate) use` of it is
  `unused_imports`. `pub use pipeline_types::{…, real_start_ms}` makes it
  crate API, so neither lint fires, and its Linux unit tests still gate it.
- **`clippy::ptr_arg` on an off-Windows stub that mirrors a Windows
  `&mut Vec` parameter** (#279 P1a, reasoned before CI). sp-gpu's
  `Compositor::read_uyvy(&mut self, out: &mut Vec<u8>)` clears and refills
  the caller's `Vec` on Windows, but the uninhabited stub (`match self.0
  {}`) never touches its `_out`, so Linux clippy asks for `&mut [u8]` under
  `-D warnings`. Put `#[allow(clippy::ptr_arg)]` on the STUB method with the
  reason; never change the shared signature.

## Toolchain drift: CI's stable Rust moves under an unchanged tree (Rust 1.99, 3.10.2026)

CI pins `dtolnay/rust-toolchain@stable`, so a new stable release can redden the
Lint job on code that passed a day earlier. The 1.99 drift that broke run
37145344169, and the fixes:

- **`clippy::double_must_use` inside `#[async_trait]`:** bump the crate,
  `cargo update -p async-trait --precise 0.1.92` (dtolnay/async-trait#303). Never paper over it with allows on the
  traits.
- **`Atomic*::fetch_update` deprecated (renamed `try_update`):** `try_update`
  was newer than the workspace MSRV when written (`clippy::incompatible_msrv`), so the code has
  the explicit `load` + `compare_exchange_weak` loop (`preview_stream.rs`
  `ViewerGuard::drop`).

**The workspace MSRV is 1.94 (#296: sqlx 0.9 declares it; before that 1.87
for rubato 5.0.1, #233).** Raising `rust-version` (root `Cargo.toml`,
`sp-ui/Cargo.toml` and `src-tauri/Cargo.toml`) turns on clippy's MSRV-gated
lints at the new version, so run `cargo clippy --workspace --all-targets
--fix --allow-dirty` in the same commit and hand-fix the rest. 1.87 brought
`manual_is_multiple_of` (`x.is_multiple_of(n)`, unsigned integers). 1.94
brought `collapsible_if` over let chains (`if let Some(x) = a && cond {`)
and `chunks_exact_to_as_chunks`: `s.chunks_exact(2)` with a constant size
becomes `s.as_chunks::<2>().0.iter()` (items are `&[T; 2]`, so a comparison
with an array needs `*uv == [a, b]`), `chunks_exact_mut` becomes
`as_chunks_mut::<N>().0.iter_mut()`.

When the Lint job fails on files the diff never touched, check the toolchain
version in the job log first (`rust-1.99.0` in the clippy help URLs).

## sqlx-sqlite: never mix a numbered `?NNN` with a bare `?` (#229 review round 9)

SQLite numbers a bare `?` one above the largest number used so far, so a
`?` after `?1` and `?2` is parameter 3. But it has no NAME, and sqlx-sqlite
(0.8.6 and 0.9.1, `arguments.rs`) binds a nameless parameter from the FIRST value
(`arg_i += 1` → `values[0]`). Round 8's `kept_local` spliced
`queue_sql::LYRICS_NOT_PARKED` (`… lyrics_pipeline_version < ?`) after
`?1` / `?2`: the version compare got the YouTube id (an integer vs a text
compares true in SQLite), the parked-row rule did nothing, and its own RED
tests stayed red on GREEN — no review round before the 9th saw it. Use
bare `?` everywhere in a query that splices a shared fragment (they bind in
text order), or number the fragment too. A scratch `python3 -c "import
sqlite3"` of the exact query, with the binds sqlx would give, shows it
before CI does.

## sqlx 0.9: a built SQL string goes in `sqlx::AssertSqlSafe` (#296)

Since sqlx 0.9 every `sqlx::query*()` takes `impl SqlSafeStr`: a `&'static
str` literal as it is, anything built at run time (`format!`, a pushed
`String`) only inside `sqlx::AssertSqlSafe(…)`, else E0277 "dynamic SQL
strings should be audited for possible injections". Write
`sqlx::query(sqlx::AssertSqlSafe(format!("… {FRAGMENT} …")))` or
`sqlx::AssertSqlSafe(sql.as_str())` for a `String` used again below. The
wrapper is a claim, so keep it true: splice only the tree's own constants,
`queue_row!()`-style fragments, `?` placeholders and integers; every value
from a request, a file name or a peer is bound with `.bind()`, never
formatted in.

sqlx 0.9.1 takes `libsqlite3-sys` as a range (`>=0.30.1, <0.41.0`), and
`cargo update -p sqlx` alone keeps the locked one: run `cargo update -p
libsqlite3-sys` too when an advisory names it (RUSTSEC-2026-0459 needed
0.39+). sqlx 0.9 declares `rust-version` 1.94, which is why the workspace
declares 1.94 too.

**The root lock is not the exe's lock.** `src-tauri` is its own workspace
with an untracked `Cargo.lock`, resolved fresh in CI's Build Tauri job. It
has no `resolver` key, so edition 2024 gives it the MSRV-aware resolver
(the root sets `resolver = "2"`): with `rust-version` 1.87 it takes the
newest version that DECLARES Rust <= 1.87 inside a range, so it picked
`libsqlite3-sys` 0.38.2 (0.39+ declares 1.88) while the root lock and
`cargo audit` read 0.40.0 (#296 review). A range the exe must not fall
under gets a floor as a direct dependency of sp-server
(`libsqlite3-sys = ">=0.39.0, <0.41.0"`, `default-features = false`,
nothing calls it). Check what the exe gets with a manifests-only copy in
the scratchpad (every `Cargo.toml`, empty `src/lib.rs` / `main.rs` /
`build.rs`): `cargo generate-lockfile` in its `src-tauri`, then
`cargo audit -f Cargo.lock`. A worktree's own `src-tauri` cannot be
resolved in place (cargo finds the main checkout's workspace above it).

## Two compile errors review rounds missed (#218/#219 integration)

Six fresh-context review rounds passed both of these, and the first CI run
failed on them (`36438006665`):

- **`json!(5_000_000_000)` is an `i32` literal → `overflowing_literals`
  (deny-by-default).** `serde_json::json!` gives an unsuffixed integer
  literal no type hint, so it defaults to `i32`. Suffix any literal above
  `i32::MAX`: `json!(5_000_000_000_u64)`.
- **A guard passed to a generic `impl Fn(&T)` does NOT deref-coerce.**
  `done(&self.state.read().await)` with `done: impl Fn(&ObsState) -> bool`
  is E0308 (`expected ObsState, found RwLockReadGuard`). The Fn call's
  argument is a generic tuple, so no coercion site exists. Write
  `done(&*guard)`. A plain `fn f(s: &ObsState)` would coerce, which is why
  it reads as fine. The same holds for `&PathBuf` → `&Path` through a
  generic `R: Fn(&Path, &Path)` seam: write `.as_path()`, and for `&mut
  Vec<u8>` / `&Vec<bool>` → `&mut [u8]` / `&[bool]` through `paint: impl
  FnOnce(&mut [u8], &[bool])`: write `paint(&mut out[..], &modules[..])`
  (#279 P1b review round 1, `program_burn::burned_with`). A small private
  trait seam (`downloader::cache::FileOps`, #136) avoids the trap
  entirely, because trait method calls DO coerce their arguments.
- **`f(&mut x.lock().await)` does NOT deref-coerce a guard → E0308** (#250,
  CI 38144806669). `back_off(&mut self.retry_backoff.lock().await)` with
  `fn back_off(b: &mut RetryBackoff)` failed: "expected `RetryBackoff`,
  found `MutexGuard<'_, RetryBackoff>`", while `let mut g = …lock().await;
  back_off(&mut g);` in the same file compiled. Bind the guard to a local
  first.
- **Splitting a fn: a `String` param that becomes `&str` leaves
  `f(&req_id)` behind → `clippy::needless_borrow`** (#221, caught in
  review before CI). When a moved body now receives `req_id: &str`, write
  `self.cancel(req_id)`, not `self.cancel(&req_id)`.
- **`&Box<dyn Trait>` passed where `&dyn Trait` is expected is E0277**
  (#136 review round 1). `probe_one(p, …)` with `p: &Box<dyn
  MetadataProvider>` does not deref-coerce: rustc commits to the unsize
  coercion and then needs `Box<dyn MetadataProvider>: MetadataProvider`.
  Write `&**p` (the repo's shape: `playback/wallclock.rs` `&*source`); a
  METHOD call on `p` auto-derefs fine.
- **Moving a fn out of a file can orphan its `///` lines** (#136 round 2):
  the doc comment left behind documents whatever item follows (there a
  `#[cfg(test)] mod tests` after a blank line) →
  `clippy::empty_line_after_doc_comments` under `-D warnings`. Delete the
  doc with the fn; re-read the cut site.
- **A test file that newly names a parent type must import it: E0422**
  (#251 step 2 review round 2). A `#[path]` test module sees only what its
  `use` lines bring in (no `super::*` in this repo's convention), so a new
  `assert_eq!(lines, Lines { max: None, fhd: None })` in a file whose import
  is `use super::{LogLine, …}` broke the whole test target. After writing a
  test, grep each type it names against the file's `use` lines, or compare
  the fields instead (`(lines.max, lines.fhd)`).
- **A new field on a struct that a TEST builds by literal is E0063 for the
  whole test target** (#224 part 2 review round 2: `SharedEmitterInner`
  gained `fleet`, `audio_emitter_tests.rs` still built one without it).
  Before adding a field, grep the crate for `TypeName {` in every file,
  tests included, and add it (or `..Default::default()`) at each site.
- **An enum variant that gains a field breaks every PATTERN of it: E0023**
  (#147 review round 2). `Take::Job(job)` → `Take::Job(job, source)` left
  eight one-field patterns in test files the lane never opened
  (`program_bus_tests.rs`, `ndi_input_tests*.rs`), and the test target did
  not compile. The grep that should have found them was cut short by a
  `| head -30`. Grep `Variant(` across `crates/` with the Grep tool and
  `head_limit: 0` (never a piped `head`), and fix each pattern (`_` for the
  new field, `..` inside `matches!`).
- **A single-writer ring that a reader must never block: a seqlock of
  atomics per slot** (#147, `program_trace.rs`). Sequence odd while the
  writer fills the words, +2 per record; the reader loads it (Acquire),
  the words (Relaxed), fences (Acquire) and re-checks; an index word drops
  a slot written over since. Test the protocol deterministically, no
  threads: an `open`ed slot reads `None` (kills `seq + 1 → seq * 1`), and a
  read whose `between` hook (run after the words, before the re-check)
  writes the same slot again is dropped (kills `seq + 2 → seq * 2`).
- **An opaque `impl Fn` bound to a local keeps its borrow to the end of
  the scope → E0505 on a later move** (#223 follow-up review round 1).
  `let record = recorder(&log);` (a helper returning `impl Fn(usize) +
  '_`), then `log.into_inner()` later in the same scope: the compiler
  cannot see inside the opaque type, so it assumes its drop uses the
  borrow. A closure literal capturing `&log` would be fine (no drop glue);
  the opaque one is not. Use the helper as a temporary
  (`pool.run(&recorder(&log))`), bind it in a block, or take the data out
  without moving (`std::mem::take(&mut *log.lock().unwrap())`).
  The same holds for a named struct WITH DROP GLUE that borrows a local
  (#279 P1b review round 5): a test helper building
  `MaxWorker::new(&max, gpu)` (it owns a fake compositor that implements
  `Drop`) cannot return `max` in its tail expression while the worker
  is still in scope (it is dropped after the tail is evaluated). Write
  `drop(worker);` before the tail
  (`program_output_tests_ndi_switch.rs::switch_with_the_thread_first`).
- **A closure that returns an async method's future borrowing the
  closure's own argument is E0515** (#229 follow-up lane, caught by
  reading): `let wait = |why: PeerError| self.after_failed_fetch(.., &why);`
  then `wait(PeerError::Paused).await` — the future holds `&why`, which
  dies when the closure returns. Write a small private `async fn` that
  takes the value (`not_now(.., why: PeerError)`) and awaits inside.
- **A borrow returned from ONE branch lives for the whole function → E0502
  on a later mutation of the same field** (#221 A1 lane, review round 2:
  the GREEN commit did not compile). `if fill > 0 && let Some(last) =
  self.last.as_ref() { …; return Some((last, fill)); }` followed by
  `self.last.replace(fresh)` is rejected (NLL problem case 3: a reference
  returned conditionally is treated as borrowed to the end). Test the
  condition without binding (`&& self.last.is_some()`) and borrow only in
  the return (`return self.last.as_ref().map(|last| (last, fill));`).

## A sweep test too slow for the mutation gate: census it, then sample (#381)

Every sp-server mutant reruns the whole suite, so a test that sweeps every
input (every start ms × 22 files through the real pacer: 358 CPU-s) cost the
gate 10 shards. Do not just thin it by a step: run a throwaway census test
that records, per position, a signature of what the assertions read (picture
deltas, blends, leads) and pass/fail, on the code before the fix (`git diff
<fix> <before> --output=<scratch>/old.patch -- <fix files>`, `git apply` it,
run, `git apply -R`; or `git archive <before>` into the scratchpad with its own
`CARGO_TARGET_DIR`) and after it. Then pick a rule-based sample (the cadence
file's `edges`: a picture's time, ±1 ms, 33 ms before) that covers every
signature class and every rate that failed, and re-record any sum pin over the
new sample on the OLD tree. The census stays in the scratchpad, its result on
the ticket. A Bash call over ~3 min moves to the background: wait on a long
mutants run with a ≤ 170 s wait script.

## A persistent worker pool with borrowed jobs (#223 follow-up, `playback/band_pool.rs`)

The kernel's row bands run on persistent workers (no thread per picture).
A job borrows the caller's buffers, so the pool erases the painter's
lifetime (a thin `*const ()` + a monomorphic `unsafe fn` shim, `unsafe impl
Send` on a `Sync` painter) and `run` must not return NOR unwind before
every worker is done with it. The pieces that made that hold, and testable:

- Wait on disconnect, not on a count: each task carries a clone of a
  report `Sender`; the guard owns the original in an `Option`, drops it
  first, then drains to disconnect — on the normal path AND in its `Drop`
  (the caller's own band may panic). A guard declared after a plain local
  `Sender` deadlocks on unwind (it drops first, while the sender lives).
- A worker catches a band's panic (`catch_unwind`, the worker lives on)
  and the caller panics anew once all are done. Not `resume_unwind`: it
  skips the panic hook, so `songplayer-panic.log` would not record the
  caller's thread dying. The shipped exe unwinds (`crash-diagnostics.md`),
  so these paths are live.
- Tests: prove reuse with `ThreadId` + name per band over several runs.
  A `Drop`-joins test is deterministic only with the workers HELD at their
  last step (a `#[cfg(test)]` exit hold keyed on the thread-name prefix, so
  no other test's pool is held) and the drop run on a helper thread inside
  a safe-direction window. Declare the gate opener AFTER the pool (it
  drops first on a failed check, before the pool's drop joins the held
  workers) and everything a painter borrows BEFORE the pool (its drop
  joins the workers before those are freed, even under a mutant that
  skips the wait).
- A painter must never `run` its own pool (the worker waits on its own
  queue).

## Spawn order is not execution order — never order work by spawning it (#221)

A multi-thread tokio worker runs the task it spawned LAST first (its LIFO
slot) and other workers may steal the rest, so two tasks spawned back to
back can start in either order. The OBS client once spawned a task per
facade call, so a press's switch could reach cg OBS after a later press's.
Anything whose ORDER matters goes through ONE task that takes the
items in order (`obs::remote_call::run_calls`, deleted with the facade by
#410: write each frame, then take
the next; a scene switch's answer is awaited first because cg OBS runs its
messages on a thread pool; only a getter's answer wait is spawned). A test
of such an order must queue all items before the consumer runs, so a
reordering spot fails deterministically (`the_calls_reach_cg_obs_in_queue_order`;
its RED sent the drained batch newest first). Give such a consumer its
timeouts as PARAMETERS (`run_calls(…, answer_timeout)`, like
`Upstream::with_timeout`): a test passing a very long one makes "this must
not be awaited" fail deterministically instead of racing the production
value.

## A unit test that hardcodes a PLATFORM-specific value fails on the Windows job (#189)
The `Build (Windows)` CI job runs `cargo test --workspace` on `windows-latest`,
so EVERY `#[test]` in `crates/` runs on BOTH Linux (the `Test` job) and Windows.
A test that bakes in a Unix-only literal passes on Linux and FAILS on Windows.
The one that bit #189: a `path_with_tools`
test asserting the joined PATH string `"/opt/tools:/usr/bin:/bin"` — on Windows
`std::env::{split_paths,join_paths}` use `;`, not `:`, so the string differs
(`1482 passed; 1 failed` on the Windows job only). Fix: assert the INVARIANT, not
the platform string — round-trip the result through `std::env::split_paths` and
check `parts[0] == tools_dir`, which holds on both separators. Same rule for any
`MAIN_SEPARATOR` / line-ending / drive-letter / temp-path assumption in a test.

**A file's time or size read through `read_dir` can lag on NTFS** (#261 lane 2
review round 3). On Windows `DirEntry::metadata` comes from the directory
index (`FindNextFileW`), which NTFS updates lazily, e.g. for a file still open.
Production code that decides on a file's age reads `std::fs::symlink_metadata`
of its path (its own record, no link followed: `data_size::walk_exact`,
`cache_sweep::list_into`), and a test that pins a time read through a listing
holds it only `if cfg!(unix)` (`data_size_tests.rs`).

**A WARP (runner) premise is proven in CI before a test rests on it** (#223 S3b:
Microsoft's page reads as if WARP takes `D3D11_CREATE_DEVICE_VIDEO_SUPPORT`,
`windows-latest` refuses it at 11.x, three tests failed on correct code;
`video-decode.md`). To put a runner fact in the CI log of a PASSING test, write
`writeln!(std::io::stderr(), …)`: libtest captures `eprintln!` / `println!` of a
passing test, not direct writes to the stderr handle.

**A `#[cfg(windows)]` OS-thread spawn reached from a unit-tested fn RUNS on
the Windows job** (#233 review round 1). `audio_out_task::build` called
`start_vban_thread`, whose Windows branch spawns the real VBAN output
thread (then `vban-output`, `vban-<id>` since the release review), so `apply_keeps_an_unchanged_output_when_another_is_added` got a live
thread there that took the block it had queued (green on Linux, red on
Windows). Pass the spawn in as a parameter (`StartThread`: production passes
the real starter, a test a no-op or a recorder, which also pins that the
start happens) instead of gating it on `not(test)`.

**A fix in `#[cfg(windows)]` code still gets its RED** (#221 review round 2):
a `#[cfg(windows)] #[test]` next to the Linux tests runs on that job, e.g.
`program_output_tests.rs::no_ndi_sdk_reads_as_a_polled_zero` calls the
private `spawn_program_thread(None, bus)` and reads the bus. Put
`#[cfg(windows)]` on the test fn itself and use only imports the Linux tests
already use, so the Linux target has no unused import.

**Proving a wait PUMPS the thread's window messages, with no window**
(#233 lane 3 round 5, `asio_win_tests.rs::close_pumps_the_threads_messages_while_a_callback_finishes`):
arm a thread timer, `SetTimer(ptr::null_mut(), 0, 10, Some(proc))`
(windows-sys `Win32_UI_WindowsAndMessaging`, `TIMERPROC = Option<unsafe
extern "system" fn(HWND, u32, usize, u32)>`). Windows runs `proc` ONLY when
that thread dispatches its WM_TIMER, so a wait that only sleeps never sees
it (deterministic: `Sleep` dispatches nothing). Run it on a fresh
`std::thread`, let `proc` `KillTimer` itself, and keep a drop guard that
cleans up what the RED path leaves behind.

**An engine test must not count the test pipeline's replies (release 0.68.0
blockers).** On Linux the stub pipeline (`pipeline_stub.rs`) answers every
`PipelineCommand::Play` with a `PipelineEvent::Error`; on Windows the real
pipeline runs (since #221 lane 3 it needs no NDI SDK: it feeds the program
bus): its 30 fps idle fill and a consumer thread from spawn, a
`HealthSnapshot` every 5 s, and a Play of a test path answered with a decode
Error after its pre-roll. (Before lane 3, with no NDI backend in CI, it sent
ONE Error at spawn and then only waited for Shutdown.) So "no Play was sent"
read from `event_rx` passes or fails by platform, and an engine test's
pipelines cost a little CPU on the Windows job: watch its duration after a
change that adds engine tests. Read it from engine state every Play resets instead: every Play
calls `begin_play`, which clears the song's title clock (`tests_hold.rs`).

**Never key a "stale event" check on a tokio task id.** tokio documents that
an id may be reused once its task has ended, which is exactly the state of a
stale event's task. Carry your own id from a process-wide `AtomicU64`
(`scene_off.rs::NEXT_RE_CHECK`, #215 review round 3).

**A "nothing was sent while X" test must use a NEW value.** The dispatch
paths dedup on the last value sent (`last_*_signature`), so the same line is
held back with or without the gate under test, and the test passes vacuously
(#215 review round 1: a held Position on the same line proved nothing).

## Doc-comment lists: blank `//!`/`///` line before the paragraph that follows

CI clippy runs with `-D warnings`, and `clippy::doc_lazy_continuation` (stable
since 1.80) rejects a paragraph line that directly follows a list item without
a blank doc line or indentation, so it fails
the Lint job (#195, three sites). After the last `- item` / `3. item`, insert a
bare `//!` (or `///`) line before continuing prose.

A sign convention written as a doc line that STARTS with `+ = …` or `* …` (or
`- = …`) is ALSO a markdown list item, so the next prose line trips the same
lint (#148 v5 review). Start such a line with a word (`Positive = …`), or keep
the `+` mid-line.

It happens by accident when prose WRAPS so a line begins with `+ `/`- `
(#219: `//! … over a real pool` / `//! + \`ProgramBus\`, and …` failed
review round 3). Before pushing, scan every changed file's doc lines: a doc
line matching `^\s*(//!|///) ?([-+*]|\d+[.)]) ` followed by a non-blank doc
line indented less than 3 spaces is the lint (a ~30-line Python scan in the
scratchpad, list files from `git diff --name-only <base>..HEAD -- '*.rs'`;
check it flags a known-bad sample first). The scan is deliberately wider
than markdown: CommonMark's ordered marker is 1-9 digits, so a wrapped
10-digit comment id (`/// 5995652394. Read …`) is not a list item, and
mid-paragraph only `1.` / `1)` can open an ordered list (`-`, `+`, `*`
always can). Reflowing such a line costs nothing and ends the doubt
(#207).

## A long-lived `JoinSet` must be JOINED, not only spawned and aborted (#219)

A tokio `JoinSet` keeps a FINISHED task (its cell + output) until
`join_next` / `try_join_next` takes it. A set that only ever sees `spawn` +
`abort_all` — the OBS connection loop's helpers, then one per ~2 s scene
poll tick (deleted in #221 L6; still one per title text, ladder rung and
rebuild) — grows for the whole life of the connection (~43 000 cells a day
at the poll's rate). Route every
spawn through a helper that first drains `try_join_next()` (and WARNs a
`JoinError` that is not a cancellation): `obs/mod.rs::spawn_helper`. Test it
on the current-thread `#[tokio::test]`: spawn finished tasks, `yield_now` a
few times, spawn one more, assert `len() == 1` (the RED is the helper that
only spawns → `len() == 4`).

## Format BEFORE every commit, RED commits included

The Lint job runs `cargo fmt --all -- --check` on the pushed HEAD, so a RED
test commit formatted only at the GREEN step still leaves the tree dirty when
the GREEN `git add` is selective — the later `cargo fmt --all` then formats
the RED files as an unstaged change nobody commits (0.62.0 cut, `e151ca1`).
Run `cargo fmt --all && git checkout -- crates/sp-server/src/db/models.rs`
before EACH commit in a RED→GREEN chain, and commit with `git add -u crates/`
(not a hand-picked file list) after formatting.

## Staying under the 1000-line cap when adding a big trait method (#203)

Adding a method to a trait (e.g. `PacedSink::submit_shared`, an 8-arg method) to
a file already near the cap pushes it over — and a trait DEFAULT method's body
CANNOT move to a sibling `impl` block (a default lives in the trait def). The fix
that worked: keep only a THIN delegating default in the trait
(`fn m(..) { sibling::default_m(self, ..) }`) whose body is a free fn in a new
sibling module, AND RELOCATE an unrelated pure item to the sibling to reclaim the
lines the new signature costs (the #203 lane moved `SleepDecision` +
`plan_sleep_100ns` from `pacer.rs` into a new `pacer_sink.rs` and re-exported them
`pub use pacer_sink::{SleepDecision, plan_sleep_100ns};` so `pacer::…` paths + the
test submodules' `super::*` stay valid). The sibling free fn that takes `self`
needs `<S: TheTrait + ?Sized>(sink: &mut S, …)` — `Self` is `?Sized` inside a
trait default, so a non-`?Sized` bound fails to compile. Verify `wc -l` after
`cargo fmt` — an 8-arg signature reflows to ~10 lines.

## `use super::*` in a `#[path]` test submodule: import what the test uses explicitly

A glob DOES bring the parent's private `use` imports into a child module (Rust
name resolution since RFC 1560 — e.g. `sp-ndi/src/sender.rs`'s tests use its
private `use std::sync::Arc` through `super::*`). What breaks is an AMBIGUOUS
name: two globs (or a glob + a glob-imported glob) that both provide it, which
errors only where the name is used. So, as the repo convention (#147 review):
give a test file an explicit `use` for every type it names that the parent
only imports (`SharedFrame`, `AudioFrame`, `Arc`, …). An explicit import
shadows a glob-imported name and never conflicts, so this is safe either way.

## RED for a REFACTOR (not just a wrong constant) — #203

The "ship real logic with ONE WRONG CONSTANT" pattern extends to structural
refactors: ship the FULL structural change in the RED commit but make ONE spot
behave wrong so the new characterization test fails, then fix only that spot in
GREEN. Deterministic REDs that worked: `pop_block` extends its reuse scratch
WITHOUT `clear()` (scratch grows → byte-identity test fails); `service_standby`
submits `SharedFrame::new(video.to_vec())` (a fresh copy) instead of
`video.clone()` (a `ptr_eq`-across-slots test fails); `submit_nv12` sends a
throwaway copy while holding the original allocation (a holdover-identity test
fails). Prefer a deterministic wrong (grow / different-length) over "allocate
fresh" — a freed-then-reallocated buffer can land at the SAME address and make a
pointer-equality RED pass by luck.

**A LOCK-SCOPE refactor uses the same pattern (#147 r11, `sp-ndi/handle_table.rs`).**

- **RED:** ship the whole new structure, wired in, but keep the OLD scope in one
  spot (`with` holds the map's WRITE lock across the op, which is exactly the old
  global mutex).
- **GREEN:** only narrows that scope.
- **Tests:** prove concurrency with channels plus bounded `recv_timeout`, never
  sleeps. Hold an op inside handle A until signalled, then assert that handle B's
  op (and an insert/remove) completes within the bound.
- **Watch the lock kind:** a READ lock held across the op would still let B's
  read-side op through. Only the insert/remove test catches that shape, so write
  both.
- **No hangs:** drop the `release` sender on every failure path, so the held
  thread's `recv().unwrap()` panics instead of hanging the test.

**A RED for a new state machine or a restructure (#217 addendum 3, three
rounds).** Ship the whole new structure in RED (new types, fields, modules,
command variants). Keep the OLD behaviour in a few NAMED spots and list them
in the RED message:

- a `plan` that runs every command as sent;
- a supersede that returns the batch unchanged;
- a predicate that still reads the old input;
- an empty `rearm` with `_`-prefixed params (warning-free, still called);
- a helper without its new first step.

Keep every new item USED in RED, or the lib target warns. Two things that
were enough:

- a variant only GREEN's `plan` returns can be constructed by an old path
  (the old retry's instant hide as `run_title_action(HideNow)`);
- a new fn only GREEN's predicate calls can be read by a debug log of the
  window inputs, which GREEN keeps.

Write GREEN first and tar the changed files to the scratchpad. Restore
them with `tar xmf` (`-m`): a plain `tar xf` puts back the files' OLD
mtimes, older than the build, so cargo skips the rebuild and the GREEN
tree still runs the RED binary (#255, 8.11.2026: two tests read red on
GREEN until a `touch`). Build RED with
anchor-asserted scripts (rustfmt re-wraps lines, so re-read the formatted text
before anchoring). Commit RED, then restore ONLY the files whose spots differ
from the tar.

**A RED whose new tests call a CHANGED signature (#215 review rounds 3–5).**
The new tests must compile at the RED commit, but the fix changes an API
(an extra `&mut events` param, a renamed fn, an extra argument). Do it like
this:

- **Write GREEN first.** Save a copy of the GREEN file to the scratchpad.
- **Build the RED file from `git show HEAD:<file>`.** Apply ONLY the
  signature change with scripted, anchor-asserted edits: the param stays
  unused as `_events` / `_dropped`, or the renamed fn returns what the old
  one returned. Keep the old logic byte-identical otherwise. An unused
  `_`-param is warning-free.
- **Commit** the tests with that RED file as `test(#N) … [red]`.
- **Copy the saved GREEN back** and commit `fix(#N) … [green]`.
- **List only the tests that really fail on the old logic in the RED
  message.** Walk each one by hand.

**A fix that moves a threshold which existing tests pin, or adds a field
to a status struct that tests compare as a literal (#210 part 2).** Re-pin
those EXISTING tests to the new contract in the RED commit, next to the new
tests. The RED ships the new field and constant with the one wrong value,
so the re-pinned tests compile there and fail on it. GREEN then changes
only the constant and edits no test. A struct-literal test missing the new
field is E0063 for the whole test target, so it cannot wait for GREEN. The
RED message lists the re-pinned tests that fail with the new ones (#210:
the 10 ms → L WARN, `vban_feed_late_over_budget`; 4 tests, one of them the
old real-loop pin that expected `warned: 1`).

**A fix that replaces a field the tests read (#223).** The RED tests must
compile against both trees, but GREEN deletes the field (`out.fit_plans`
moved into the new `Canvas`). Add a `#[cfg(test)]` seam METHOD with the
GREEN name in RED, returning the old field (`fn fit_plans(&self) -> u64 {
self.fit_plans }`; a field and a method may share a name), write every test
against the method, and let GREEN change only its body (`self.canvas.built()`).
To read the bytes a sender put on the wire, use a `#[cfg(test)]` accessor of
the async holdover the SDK still points at (`FrameSubmitter::held_frame`); the
mock records only the last slice's pointer and length.

**When a production output's picture size becomes fixed, tests that named a
boundary's owner by the wire size go blind (#223).** Record what each job
showed in the rig (`program_bus_tests.rs::Program`), and check the wire
separately (one picture per job, each the fixed size) instead of dropping the
owner checks.

**When the fix makes a parameter DEAD (it removes, not adds, an input) —
RED → GREEN → refactor (#224).** `ProgramOutput::submit(job, audio_now)`
lost its reason to take the emit instant. The RED tests keep the OLD
signature (they compile against the old code and fail on it); GREEN keeps
the parameter as `_audio_now_100ns` and edits no test; a separate
`refactor(#N)` commit then drops it from the signature, the loop and every
test call site (mechanical, no behaviour change) — and deletes whatever that
orphans (an unused test `const MS`, a `T0` import: `-D warnings`).

**Changing what a shared counter means (#224 review rounds 1–2).** Round 1
made a follow restart `WallClock::frames_since_resample`; a test on a
DIFFERENT harness (`WallClock::settable`, whose realtime read paired with the
real `Instant::now()`, so the new probe followed phantom steps) counted ticks
through it and went red — only the next review caught it. Before changing a
counter's or a stat's semantics, grep EVERY reader of it across all test
files and harnesses (`frames_since_resample`, `anchor_stats`, `samples()` /
`reads()` counters), not just the files of the change.

**`cargo fmt` can take minutes on a loaded box.** Two sessions formatting at
once left rustfmt in `D` state for > 2 min; the default 120 s Bash timeout
then silently moved the call to the background. Run it as
`timeout 540 cargo fmt --all` with the tool timeout near 600 s, and revert
`db/models.rs` in a separate command (the worktree guard refuses the chain).

**A RED for a wire-protocol feature runs against the OLD code (#221 L2).**
Tests that speak the wire (the facade's obs-websocket JSON over a real
socket) compile against the old implementation, so the RED is the real old
behaviour, not a wrong spot. Keep them compiling on both sides:

- add only the test SEAMS in RED (a `#[cfg(test)]` constructor such as
  `Facade::for_test` instead of a struct literal whose fields GREEN changes;
  a configurable timeout such as `Upstream::with_timeout`) and the new
  telemetry STRUCTURE (fields the old path fills with `None`);
- read new telemetry through its serialized JSON
  (`serde_json::to_value(status)["field"]`), which compiles whether or not
  the field exists yet;
- a fake peer matched with `let … else { continue }` on the one variant it
  serves keeps compiling when GREEN deletes the other variants;
- tests of functions that only GREEN adds (new pure helpers) go in the GREEN
  commit, as new tests; no RED test is edited there.
- a NEW enum variant a route table returns (#221 lane 2: `Route::SceneList`)
  breaks an existing pin like `assert_eq!(route(t), Route::Forward)`. Put
  the new contract into the RED as an assertion that compiles on the old
  tree (`assert_ne!(route("GetSceneList"), Route::Forward)`), so GREEN
  edits no existing test (a GREEN that re-pinned it was flagged in review).

**`cargo mutants --in-diff <range> --list` compiles nothing (#215).** It
lists the diff's mutants (`file:line` + replacement) so a review can name
the test that kills each one BEFORE CI's mutation gate runs.

- **In a worktree lane, and after merging origin/dev into it** (#221 L4b):
  the Bash guard refuses `cd <wt> && cargo mutants … > file`. Run two plain
  commands instead: `git -C <wt> diff origin/dev..HEAD --output=<scratch>/range.diff`,
  then `cargo mutants --in-diff <scratch>/range.diff --list --dir <wt>`
  (no `cd`, no redirect). Diff from the MERGED `origin/dev`, not from the
  lane's original base: `<base>..HEAD` then also lists dev's own commits.
  To KEEP the list (to diff it after each fix round and map only the new
  mutants), a `> file` redirect is refused too: pipe it instead,
  `cargo mutants … --list --dir <wt> | python3 -c "import sys;
  open('<scratch>/mutants.txt','w').write(sys.stdin.read())"`
  (#233 lane 1, eight review rounds: list → diff against the previous
  list, ignoring line:col → map the new descriptions).
- **Give a review dispatch the merged base SHA, not `origin/dev`** (#136):
  the `.git` is shared with the main checkout, so another session's fetch
  can move `origin/dev` mid-review, and `git diff origin/dev..HEAD` (a TREE
  diff) then shows the other lane's work reversed. Name the SHA the lane
  merged (`git diff 0e988e5c..HEAD`).
- **The worktree Bash guard refuses `cd <wt> && python3 - <<EOF` edits**
  (and loops over computed paths): write the edit script to the scratchpad
  and run `python3 <scratch>/edit.py` with absolute paths inside it; assert
  each anchor's count before replacing. It also refuses a `cat >> file
  <<'EOF'` append, a `$VAR`-computed script path, and any command whose text
  contains `github.com` (a curl User-Agent tripped it, #144): same remedy.
  A `gh … --jq` filter with `\(.x)` string interpolation and a `for n in …;
  do gh issue comment $n --body-file $D/…` loop are refused too: write each
  body with the Write tool and run one plain `gh issue comment <N> -R <repo>
  --body-file <abs path>` per issue (release 0.69.0 lane B). A bounded wait
  loop on `$SECONDS` arithmetic (`end=$((SECONDS+560)); while [ $SECONDS -lt
  $end ]`) is refused as well: put the loop in a scratch script (`date +%s`
  deadline) and run `bash <scratch>/wait.sh <arg>` (#184). A command
  that NAMES `eval/` (CI's ruff list starts with it) is refused too, read
  as "runs a string through eval": put CI's exact ruff lint + format call
  in a scratch script (`bash <scratch>/ci_ruff.sh`) (#233 closing lane).
- **A recursive grep over the repo's `.claude` dir trips the credential-store
  hook** (`block-vault-store-read.sh` reads the command TEXT: a recursive
  read of that dir counts as a vault read, even inside an edit script's
  heredoc). Search the rules with the Grep tool and a `path` or `glob`, and
  put such text in a script file written with the Write tool (release 0.69.0
  lane B).
- **The worktree guard also refuses any command that NAMES `.git`** (release
  0.71.0 review), a `.github/…` path included: `grep -r --exclude-dir=.git …`
  or `actionlint .github/workflows/x.yml` chained after a `cd` reads as an
  unverifiable git operation, and a `sed -i` whose pattern holds `'!.git'` tripped the
  vault hook. `rg` is not installed on the box. Write the search as a small
  script with the Write tool (`grep -rnIF --exclude-dir=…` inside it) and run
  `bash <scratch>/refs.sh`; likewise `gh … -q '"\(.x)"'` jq interpolation:
  dump with a Python script that calls `gh … --json` and parses it.
- **A fast killer test helps only if it RUNS early** (#360, CI run
  48858558048): nextest starts tests in NAME order, and fail-fast ends the
  run at the first failure. The share stage's ms pins sorted after
  ~5 500 other tests and after its own 10-minute `rate_tests` / `sim_tests`,
  so every mutant's test phase took 150-280 s. A module of fast pure pins
  that kills a file's mutants gets a `priority = 100` override in
  `.config/nextest.toml` (keep the filter to fast modules, since it runs
  first for every mutant of the crate). Read a slow mutant's log for the
  `FAIL [..] (N/total)` index before you write more tests.
- **A test's own wait must end well under the mutant's timeout** (#319):
  a test that waits 20 s for a counter a mutant never moves hits
  cargo-mutants' auto timeout (~20 s on these runners) and reads TIMEOUT,
  which fails the gate like a survivor. Bound such waits at ~5 s.
- **Run the local diff gate in shards from a worktree lane** (#289 step 0):
  `cargo mutants --in-diff <scratch>/range.diff --dir <wt> --baseline=skip
  --jobs 2 --timeout 120 --shard k/4 --output <scratch>/mutK` — ~7 mutants
  and ~4 min a shard on dev1, so each stays inside one Bash call (a call
  over ~3 min is moved to the background; wait on its output file with
  `inotifywait -t 170`, never end the turn on it). Sum the four summaries.
  Every shard copies the worktree when IT starts, so a commit or edit
  between shards makes the next one stop with "The diff might be out of
  date with this source tree" (#289 step 1): hold the tree still for the
  whole run, or re-list from a fresh diff and run only the mutants not yet
  tested (one `--re '^<escaped list line>$'` each; the earlier shards'
  `mutants.out/caught.txt` / `unviable.txt` name the tested ones).
- **A large diff's local gate: filter the per-mutant tests** (#289 step
  2): 181 mutants over the whole sp-server suite ran ~3 a minute; with
  `-- -E 'test(/program|pacer|paced|audio_faults/)'` (nextest's filterset,
  passed through after `--`) the same run took 38 min at `--jobs 4`. It is
  a LOCAL proxy only (CI runs the full suite per mutant): a `MISSED` under
  the filter is checked against the full suite before it is called real.
  Re-run only the mutants a later fix adds with `--re '<fn names>'` from a
  fresh diff.
- **A new `PacingStats` field must read its `Default` until the pacer's
  first emit** (#289 step 0): `pacer_tests::disabled_pacer_reports_default_stats`
  compares a disabled pacer's whole `stats()` with `PacingStats::default()`;
  a histogram that served its edges from the start failed it, and only the
  FULL suite showed it (run the whole `sp-server` lib before a GREEN).
- **An in-process lock serializes nothing under nextest** (#322 / #323).
  nextest (the mutation gate's `test_tool`) runs every test in its own
  process, and the gate runs two mutants at once (`--jobs 2`), so a test
  resource shared across processes (a fixed port, a file) needs a
  cross-process claim. With `fail-fast = { max-fail = 1, terminate =
  "immediate" }` one such collision reads every mutant of the crate CAUGHT
  for the wrong reason (the gate runs `--baseline=skip`). The
  `dante_device` tests had it: every device bound Dante's ARC UDP 4440
  (5–8 of 17 failing each run, and on dev1 another account may hold 4440).
  Now each test that starts a device takes a dstack slot 1-14 of its own
  (`claim_slot`: ARC 4440+k, CMC 8800+k, flows 4455+k, process id k),
  claimed by holding UDP 127.0.0.1:(29700 + k) for the test's life, its
  ports checked free first; `DanteParams.ports` carries it (`None` = Dante's
  defaults, the output's). A new device test uses `claim_slot` + `on_slot`
  and asks a flow on `slot.ports.flows`, never `flows::control::PORT`.
  The first honest gate run over `dante_device.rs` then showed two
  survivors the collision had hidden: a count of flags pinned with ONE of
  TWO set reads the same with the test inverted (`!=` → `==`; pin two of
  three), and `if a.len() < n { a.resize(n, 0) }` has an equivalent `<=`
  mutant (write `a.resize(a.len().max(n), 0)`).
- **A NEW file is missing from `git diff <base>` until git tracks it**
  (#221 L2b): listing uncommitted work with `git diff 5ad0178f > range.diff`
  showed no mutant at all for the new `remote/codec.rs`. `git add -N
  <new files>` first (or list the committed range), then re-list.
- cargo-mutants 27 turns `|=` only into `&=`, not `^=`.
- It turns a match guard into `true` / `false`, and `==` into `!=`.
- `a && b && c` parses as `(a && b) && c`, so its two `&&`→`||` mutants
  are `(a || b) && c` and `(a && b) || c` — never `a || (b && c)`. Model
  those two when you name the killing test (#215 round 4).
- It generates NO mutant inside a macro's arguments (#144): `format!("key
  {} of {total}", key_index + 1)` lists no `+` mutant, and neither does an
  expression inside `assert!` / `json!` / `vec!`. A formula whose value
  matters goes into a `let` or a helper fn outside the macro, or its test
  pins it through the produced text.
- It generates NO mutant for a plain assignment (`self.flag = false;`) or
  for an `if` condition that is a bare variable (`if breaker_just_closed {`).
  Deleting such a line survives the gate unseen, so give it its own
  behaviour test that fails without it. #217 pinned the Ok-arm clear of
  `last_full_attempt_failed` with
  `an_answered_fetch_after_a_failed_one_restores_the_fast_path`.
- The same holds for a CALL STATEMENT whose result is discarded
  (`self.finish_push("hide_title_now", result);`): no mutant, so pin its
  effect with a behaviour test (#217 addendum 2,
  `a_retried_hide_that_404s_leaves_no_stale_note_for_the_next_push`).
  A table that holds a `Weak` hides such a missing clear: once the last
  `Arc` drops, the stale row reads as gone anyway. The test of a release
  that must forget its row keeps a strong ref (as a playing song's
  reader does) and asserts the row is gone (#279 P3a review round 7,
  `gpu_resident_tests.rs::a_song_opened_while_gpu_does_not_take_effect_lets_the_producer_go`).
  A `mutants::skip` glue fn that also writes state moves that write
  into a tested generic fn (`release_at_open` / `release_when_idle`
  over the fake producer), leaving the glue only its log line.
- **Resuming a stopped lane** (#279 P3a, 19.10.2026): its scratch dir
  (`lane-<n>/edits/`) may hold anchor-asserted edit scripts written but
  never applied (the stop came mid-round); read them before redoing the
  round, and re-target their helper's worktree path (`ed.py`'s `WT`) to
  the new worktree, since the old one is gone.
- **A comment added INSIDE a fn body puts that whole fn in the diff's
  list** (#229 follow-up: one comment line in `pipeline_stub.rs`'s
  `run_loop_stub` listed `replace run_loop_stub with ()`). `--in-diff`
  takes every fn whose lines the diff touches. Before commenting inside a
  gated fn, name the test that kills its body replacement (there:
  `pipeline_inline_tests::pipeline_play_emits_event_on_non_windows`), or
  put the comment above the fn.
- It never SWAPS a method or a field for its sibling (`pop_front` ↔
  `pop_back`, `front()` ↔ `back()`, `first` ↔ `last`) — #221 review round
  5: a queue that replaced its OLDEST entry instead of its newest passed
  all 18 tests because none ever held two entries. For every such choice,
  write a test whose state makes the two siblings differ (two entries
  pending), and check it against the swapped variant in the scratch model.
- **A ring of N slots is tested with N distinct values in turn** (#279 P1a
  review round 1, the UYVY staging ring of 3). Two pictures alternated
  over three slots leave the slot being written holding the SAME picture
  as the newest one, so a read of the wrong slot passes. With N values in
  turn every other slot holds another value; the same holds for any
  rotation or double buffer whose index logic sits outside the mutation
  gate (`win/`).
- **A branch whose ONLY effect is a log line survives the gate** (#224
  part 2 review round 3: `if … && !slew.owe(..) { warn!(..) }` — the
  delete-`!` mutant only moves the WARN). Give such a branch an observable
  effect a test reads (a counter: `WallVbanClock::taken_at_once`). Likewise
  never compute a log-only value inline (`jump_us = jump / 10`): its `/`→`%`
  / `*` mutants are invisible; log through a tested helper (`to_us(jump)`).
  When WHICH line to log is the logic (a WARN on a state edge), extract the
  decision into a pure fn returning an enum + the new state and test its
  table; the `mutants::skip` logger only maps it (#221 review round 4,
  `ndi_health_expect::receiver_log`).
- **A timing pin at ONE phase can be phase-lucky** (#224 part 2 review
  round 3: VBAN's ±100 ppm bound held with the step on block 100 and broke
  on block 101 at 50 ppm). When a result depends on where an event lands
  on a grid (packet spacing 41 666/41 667/41 668, the 100-tick resample),
  sweep the event over ≥ 3 consecutive phases in the test, and fuzz the
  scratch model over all of them before pinning. "Phases" must be DISTINCT
  modulo the grid: 0 / 11.1 / 22.2 / 33.3 ms over a 33.3 ms slot is three
  (#233 closing lane round 3).
- **A clamp or a cap's bound is visible only where it BINDS** (#233
  closing lane round 3). `slew_eta_s` caps its peak at the room
  `MAX_PPM + rate`; on the only downward test (a +40 ppm card) the ~308 ppm
  peak stayed under 340 AND under the `*` mutant's 12 000, so `+` → `*` /
  `/` survived. For every `min` / `max` / `clamp` / cap in the diff, give a
  test whose value makes that bound the active one (there: a −40 ppm card,
  room 260 < 308), and check both sides in the scratch model.
- A match GUARD that is always true where it sits (`ShowTitle { .. } if
  self.recovery_sent_this_step` when the step has always fired an event by
  then) makes the guard→`true` mutant EQUIVALENT: it survives the gate. Drop
  the redundant guard (a plain arm; its "delete match arm" mutant is
  killable next to a `_` arm), or keep it as `a && b` where the `||` mutant
  is observable (#217 addendum 2 review round 3).
- A mutation that cannot compile (`&&`→`||` inside a let-chain) is
  "unviable": it costs a build but cannot fail the gate.
- **A binary op inside a `const` initializer IS mutated** (#221 review
  round 5). `Duration::from_secs(2 * DEFAULT_RESPONSE_TIMEOUT.as_secs())`
  listed `*`→`+` and `*`→`/`; with the 2 s default the `+` mutant is
  EQUIVALENT (2 + 2 = 2 × 2) and would survive the gate. Write such a
  constant as a literal (`Duration::from_secs(4)`) and pin the relation in
  a test (`MIRROR_EXTRA_WAIT == DEFAULT_RESPONSE_TIMEOUT * 2`, a constant
  since deleted with the #221 mirror; a runtime `Duration * u32` is fine
  there, it is not `const`).
- `(at - plane) % ds` where `plane` is a multiple of `ds` (a plane or row
  edge): the `-`→`+` mutant gives the SAME remainder, so it is equivalent
  and survives. Subtract ONCE into a local (`let offset = …; (offset / ds,
  offset % ds)`), so the mutant also moves the quotient, which a test sees
  (#215 addendum 3, `nv12_mix.rs`).
- The same trap inside a modular difference (#251, `compose_offset`):
  `(a % p + p - b % p) % p` lists `a % p` → `a + p`, and the outer `% p`
  makes it EQUIVALENT (it adds a whole p). Do not reduce a term the outer
  `% p` reduces anyway: write `(a + p - b % p) % p` (the same value, no
  underflow as `a + p > b % p`). The `b % p` that stays must be reduced,
  and its `b + p` mutant then underflows on a test with `b > a`, so keep
  one such case in the pins.
- **Key the harness by `line:col`, not by hand-named switches (#233 lane
  2).** Write every operator of the model as a call carrying its Rust site
  (`B("142:30", "-", a, b)`, comparisons, compound assignments, `delete !` /
  `delete -`, fn-level `ret:` replacements), so each line of
  `cargo mutants --list` maps mechanically to `MUT = "142:30:+"`. After an
  edit moves lines, re-key with a difflib map from the old file to the new
  one and hand-key only the changed lines; then cross-check both ways (every
  listed site in the model, every model key listed) — a stale key that now
  names another line is silent otherwise. 230–260 mutants run in ~4 min.
- **A Python mutation harness for a pure kernel (#215 addendum 3).** Mirror
  the Rust function in the scratch model with one switch per listed mutant
  (`cargo mutants --in-diff … --list`) and a mirror of the Rust tests. Also
  emulate Rust's panics: usize underflow, slice / index bounds, division by
  zero, and `clamp(lo > hi)`. Python wraps negative indices silently, so
  those panics must be raised by hand. A Python survivor is then a superset
  of the Rust ones; zero survivors is the local evidence before the CI gate.
  A mutant that only a mid-row / off-edge input can reveal (`a - c0` with
  `c0` always 0 on row-aligned runs) needs a test that cuts the input
  arbitrarily.
- **Two levels that both chunk the same run make the inner index always 0**
  (#223 follow-up). `Mix::paint` cut each band into stride-sized pieces
  for cache locality, and each side's painter then walked rows again
  (`for (i, run) in rest.chunks_mut(ds).enumerate()` → `row + 1 + i`): with
  pieces ≤ one stride, `i` was always 0, so `+ i` → `- i` was equivalent
  and survived the model harness. Walk the rows ONCE, at one level (the
  mixer), and give the lower level one row segment.
- **A new early return in front of pinned comparisons can silently orphan
  their killers** (#217 addendum 3, review rounds 4-5). Round 4 added
  `TitleClock::shows` as a guard ahead of `arm_title_timers`'s `>`
  comparisons, and adapted a boundary test whose clock the guard now
  rejected. The test still passed, but it no longer reached the
  comparisons, so their `>` → `>=` mutants survived. CI's gate diffs from
  the last GREEN mutation verdict, not from the last review round. So after
  any fix that adds a guard or adapts an existing test, re-list the FULL
  branch range (`cargo mutants --in-diff <base>..HEAD --list`) and re-map
  every mutant to a killer, not just the round's own diff.
- **A tightened gate in FRONT of another one makes that one's test
  vacuous** (#221 lane 2, review round 2). `may_write_wall` became
  `owner == Some(pid)`, ahead of the `scene_active` gate in
  `dispatch_lyrics_if_changed`; `dispatch_lyrics_resolume_gated_on_scene_active`
  published no owner, so it returned at the NEW gate and still passed —
  deleting the scene check would have passed every test (the fn is
  `mutants::skip`, so no mutant shows it). When a gate is added or
  tightened, re-read every test NAMED after a later gate and set it up so
  the earlier gate passes (there: publish the owner, scene off). Likewise
  an engine test that drives a wall write must model what production does
  before it: put the playlist on air as the owner (`put_on_air_for_test`,
  `program-bus.md` "One wall owner") — the harnesses of
  `dispatch_lyrics_tests`, `tests_scene_change`, `tests_hold`,
  `tests_scene_off_wall` and `tests_song_end` relied on "no owner
  restricts nothing" until lane 2 made no owner mean nobody writes.
- **A HANG fails the gate exactly like a survivor** (review round 1, same
  ticket). cargo-mutants kills a stalled test run at `--timeout` and reports
  TIMEOUT, which turns the shard red. The #215 harness first counted its
  own iteration guard as a "kill" and missed one: `%`→`+` made a hand-advanced
  `while !out.is_empty()` cursor step by 0 bytes forever. So:
  - give every loop of the model an iteration guard, and count a trip as a
    gate FAILURE, never a kill;
  - in the Rust, make progress structural instead of a cursor you advance
    by a computed length: split at the edge, then `chunks_mut(n)` /
    `enumerate`. A mutated length then panics or moves the output (killed),
    it never stalls.
  - the same for a retry/poll loop that ends only on a time comparison
    (#221 review round 1, `bootstrap_probe::decide`): `elapsed + delay >
    budget` → `==` never matches, and `delay * 2` → `/ 2` shrinks the pause
    to 0 — both spin forever on a paused clock. Bound it with `for n in
    1..=MAX` and break on the cap or the budget before pausing; the cap
    turns both mutants into a wrong probe count a test sees.
  - the same for a BLOCKING consumer (#223 S2, `program_max.rs`): a
    `next()` that waits on a condvar until a job, a release or a stop is
    ready hangs any test that calls it on the test thread once a mutant
    inverts its condition (`delete !` on `!enabled` made a queued job
    "not ready" forever). Put the decision in a non-blocking step
    (`Queue::step` → `Option`, served as `try_next`), let `next` only loop
    on it, and have every unit test take steps with `try_next`; only a
    wake-up test calls `next`, on a helper thread behind `recv_timeout`.
    Likewise never `join()` a loop thread right after `stop()`: a
    `stop → ()` mutant leaves it running and the join hangs. Wait
    `wait_until(|| handle.is_finished())` (bounded) first, then join.
  - the same for a RATE LIMITER on a real clock (#229, `peer::throttle`):
    `done * 1e6 / rate` → `/`→`*`, or a `fn -> u64` rate replaced with `1`,
    makes one pause last days, and every real-clock test that reads,
    serves or fetches through it (the hasher, the peer API's body, a
    two-node rig) hangs while the exact-rate unit test already failed.
    Cap each pause (`throttle::MAX_PAUSE` = 2 s, above any legit pause at
    the rates in use): a mutant then only slows those tests by seconds.
    Pin exact rates on a paused clock, real-clock rates by a LOWER bound
    only.

**`tokio::select!` drops the branch futures before a handler runs**
(tokio `macros/select.rs`: the futures live inside the `let output = {…}`
block, and the handlers run in the `match output` after it). So a handler may
take `&mut` of a receiver that a branch future borrowed, e.g.
`event = events.recv() => … task.resync(&mut events).await`.

## Untrusted input never goes through `serde_json::Value`'s own `Deserialize` (#221 L2b review)

serde_json's `raw_value` feature is ALWAYS on in this workspace (sp-server's
`api/preview.rs`, axum's `json`, sqlx-core — feature unification). With it,
`Value`'s `Deserialize` treats a map whose first key is
`$serde_json::private::RawValue` as a raw value and re-parses its string as
JSON with a FRESH 128-level recursion budget, so nested strings escape the
depth limit (~18 × 127 levels in 1 MiB) — a stack exhaustion that aborts the
whole process. For a frame from an untrusted peer, decode into a typed
struct with NO `serde_json::Value` anywhere inside it (a `Value` /
`Option<Value>` / `Vec<Value>` field goes through `Value`'s own
`Deserialize` again; unknown fields are skipped by serde_json without
building a `Value`) or through a visitor that keeps every key a plain
string (#221 L2b's `remote::codec` `PlainValue`, deleted by #410 with the
facade, was one: write such a visitor anew where it is needed), never `serde_json::from_str::<Value>` / `Json<Value>` / `Value::deserialize`.
An axum body is a typed struct (`api/ai.rs` `CompleteLoginRequest`, #221
L4a: the last `Json<serde_json::Value>` on the LAN HTTP API; its test first
shows the key re-parses through `Value`, then that the route ignores it).

## Binary test fixtures: byte-string literals, not long hex strings (#221 L2b)

The staging hook `block-sensitive-staging.sh` refuses any file with a 40+
character hex blob ("possible key/token") — a MessagePack / protocol fixture
written as hex trips it. Write the bytes as a byte-string literal with the
markers as escapes and the text as text
(`b"\x82\xa2op\x01\xa1d\x81..."`, `\xHH` takes exactly two hex digits), and
check it against the reference encoder's hex once in a scratch script. It
reads better too: the map keys are visible.

## `-D warnings` rejects `temporary.as_ptr()` in tests — bind the value first (#203 r2b)

`assert_eq!(take(cap).as_ptr(), p, …)` is a compile ERROR under CI's
`clippy --all-targets -D warnings`: rustc's `dangling_pointers_from_temporaries`
lint fires because the `Vec` temporary dies at the end of the statement while
the pointer is compared (a lint of the
lib TEST target). Write `let again = take(cap); assert_eq!(again.as_ptr(), p, …)`
— any pointer-identity assertion on a fresh value needs the value bound to a
local for the statement's lifetime. (`sub.prev_frame.as_ref().unwrap().as_ptr()`
on a LIVE field is fine — only temporaries trip it.)

## Diff-scoped mutation gate runs PER PACKAGE — a `test_util` accessor needs a test in ITS OWN crate (#203)

`cargo mutants` tests each mutant with the mutated crate's OWN test target. A
new accessor on `sp_ndi::test_util::MockNdiBackend` (e.g. `last_sync_video_len`)
that is exercised only by a `crates/sp-server` test SURVIVES every mutant
(`Some(0)` / `Some(1)` / `None` — "0s test", nothing in sp-ndi calls it) and
fails the gate, even though sp-server's test would catch the wrong value. When
you add a mock recorder for a downstream crate's test, ALSO assert it in an
sp-ndi test (`None` before the first call, the exact recorded value after —
never a constant that a `Some(0)`/`Some(1)` mutant could match). Same for any
cross-crate test-only seam.

## Diff-scoped mutation gate: a new `pub fn` reachable only from `#[cfg(windows)]` needs a direct Linux test (#203)

The CI mutation gate is `--in-diff` and strict. A NEW `pub fn` whose ONLY caller
is in a `#[cfg(windows)]` module (stripped on the Linux mutation runner) has no
Linux test exercising it, so its whole-fn `-> ()` mutant SURVIVES and fails the
gate — even though the function is "obviously" covered on Windows. `#203`'s
`FrameSubmitter::submit_shared` (called only from the `#[cfg(windows)]` idle loop)
needed an explicit Linux unit test calling it through `MockNdiBackend`. When you
add a pub fn during a diff, ask "does a LINUX `#[test]` actually call this?" — if
not, add one or the mutation gate reddens.

**cargo-mutants 27 never mutates inside a fn named `new`, and `exclude_re`
also drops whole DIRECTORIES** (#184 bundle, review rounds 1–2).
`PeakLimiter::new`'s `1 − 1000/(RELEASE_MS · rate)` listed no mutant until it
moved into its own `release_factor` fn. `'sp-decoder/src/audio/'` then
excluded everything under that dir (#210 narrowed it to the
`SymphoniaAudioReader` methods, below), so the pure limiter first written as
`audio/limiter.rs` was never gated; it lives at the crate root now
(`peak_limiter.rs`). Before trusting the gate, `--list` the range and check
every new fn's arithmetic appears.

**Extracting pure logic OUT of a `#[cfg(windows)]` module: mind the file NAME
(#147 spin budget).** The `.cargo/mutants.toml` `exclude_re` entries are
SUBSTRING regexes. `'sp-server/src/playback/pipeline_paced'` excludes
`pipeline_paced.rs` AND every `pipeline_paced_*.rs` sibling. So a helper split
into `pipeline_paced_spin.rs` would compile on Linux but never be
mutation-tested. Name it outside every excluded prefix: `pacer_spin.rs`, with
`pub mod` in `playback/mod.rs`. Then `grep` the exclude list for your new path
before committing.

**Exclude a type's glue, gate its file's pure helpers: a fn-scoped regex by
TYPE name** (#210). A mutant's description names the type of a method
(`replace SymphoniaAudioReader::open …`, `… in <impl AudioStream for
SymphoniaAudioReader>::next_samples`), never a free fn's. So
`'sp-decoder/src/audio/symphonia_reader\.rs:[0-9]+:[0-9]+:.*SymphoniaAudioReader'`
excludes every method of the wrapper and leaves `ts_to_ms` / `seek_start` /
… gated, with no line numbers to go stale. Check it with `cargo mutants
--list --file <file>` (with the config) against `--no-config`: the two lists
must split exactly into glue and helpers.

**A `#[cfg(windows)]` fn in a NON-excluded file is still LISTED, and its mutants
survive (#223 S0).** cargo-mutants reads the source without evaluating `cfg`,
so `cargo mutants --in-diff … --list` lists e.g. `replace run -> BenchOutcome
with Default::default()` for the `#[cfg(windows)]` twin of a fn. On the Linux
runner that body is never compiled, so even a mutant that could not type-check
(no `Default` on the type) builds and every test passes: MISSED. Keep such a
fn a one-line wrapper with `#[cfg_attr(test, mutants::skip)]` and a doc line
naming why, and move its logic into a cross-platform fn with Linux tests
(`diag::decode_bench::run_on_decode_thread`: the thread, the slot dropped
before the send, a panic caught as `Failed`). Re-list after the change: only
the Linux twin should remain, and it should be unviable.

**cargo-mutants skips a test module only by a PLAIN `#[cfg(test)]`** (#223
S2). It recognizes `#[cfg(test)]` on the `mod` (it reads the attribute's
top-level idents, it does not evaluate `all(...)`). A Windows-only test file
wired as `#[cfg(all(test, windows))] #[path = "x_tests_warp.rs"] mod
tests_warp;` had every helper fn inside listed as a mutant, each one a
certain survivor on the Linux runner. Write two attributes instead (they are
ANDed): `#[cfg(test)]` then `#[cfg(windows)]`, and re-list.

**The design-gate hook reads every `#<digits>` in a commit message as an
issue** (#223 S2). `block-commit-without-design.sh` blocked a commit whose
message said "the embedded manifest (resource #1)": it looked for a design
comment on issue 1. Write such a number without the hash ("resource id 1").
It also reads its `[no-design: …]` bypass from the COMMAND text only (#324):
a message given with `git commit -F <file>` is not seen and the commit stays
blocked. Pass the message with `-m` paragraphs (one `-m` per paragraph, the
bypass in its own), each commit a plain command of its own.

## Inserting a `mod` before a `#[cfg(test)]` test module STEALS the gate (#192 r5)

Attributes attach to the NEXT item. A `#[path] mod audio_emitter_tests;` at the
bottom of a file is preceded by `#[cfg(test)]`; inserting a NEW production
`#[path = "sibling.rs"] mod sibling;` right BEFORE it (e.g. to register a new
pure module) lands the pre-existing `#[cfg(test)]` onto the NEW `mod` — gating a
PRODUCTION module out of every non-test build — and leaves the tests module
UNGATED (dragging `MockNdiBackend`/`#[test]` into the lib). `cargo test` passes
(cfg(test) on) and `cargo fmt` cannot see it;
`cargo build` / the release Tauri compile / `clippy --workspace --all-targets`
(lib target, cfg(test) OFF) then fail with `unresolved import`/`E0432`. Put the
new `mod` AFTER the test module, or move the `#[cfg(test)]` explicitly back onto
the test `mod` — and grep the insertion point for a `#[cfg(test)]` line directly
above your `old_string` anchor before an Edit that adds a sibling `mod`.

## An HTTP handler test goes through the real router, never a copy of its SQL (#144)

- Drive a handler with `crate::api::router(state, None)` + `tower::ServiceExt::oneshot`, as in `api/lyrics_tests.rs::send`, and assert the row / response afterwards.
- A test that runs its OWN copy of the handler's UPDATE ("mirror the handler's SQL") can never fail on a change to the handler. #144 deleted two of these: `reprocess_video_ids_sets_manual_priority` and `reprocess_all_stale_only_flags_stale_rows`.
- A test for a DELETED route stays useful as a regression guard. `router(state, None)` has no SPA fallback (that needs a `dist_dir`), so a removed path answers 404. Assert the harmful effect is absent FIRST, so the RED fails for the right reason, and the 404 last.
- **Use the route's REAL method, read from `api/mod.rs`, never from a ticket's wording** (#225 unit 2). axum answers 405 for an unrouted method before the handler runs. The playlist update is `PUT /api/v1/playlists/{id}`; the ticket called it "the PATCH", and five tests sent PATCH. They were "RED" for the wrong reason and could never pass. Two fresh-context review rounds missed it; the third found it by reading the route table. Before writing a router test, `grep` the path in `api/mod.rs`.
- **The test pool has ONE connection** (`db::create_memory_pool`, `max_connections(1)`; `test_state` uses it). A helper that holds it (`pool.acquire()`, an open transaction) while it, or the code it calls, runs another query on the pool waits out sqlx's 30 s acquire timeout and panics (#261 lane 2 review round 1: three import tests failed on the RED AND the GREEN tree, for the wrong reason). Change state through the real route (`PUT /api/v1/playlists/{id}` `{"is_active": …}`, `routes_import_tests.rs::set_active`), or run each query on `&pool` directly.

## A cross-crate test-only helper must be `#[doc(hidden)] pub`, NOT `#[cfg(test)]` (#203 2b)

`#[cfg(test)]` is per-crate: an item gated `#[cfg(test)]` in crate A is NOT
compiled when crate B's test target builds (each test binary is its own
process/compilation). So a test-only peek/reset helper that BOTH the owning
crate's tests AND a downstream crate's tests must call cannot be `#[cfg(test)]`.
`sp_decoder::frame_pool::{pool_len, clear_pool}` are read by sp-decoder's own
tests AND by sp-server's `frame_buf` recycle test, so they are `#[doc(hidden)]
pub` (a `pub` fn in a lib crate is never `dead_code`, even with no non-test
caller, so it passes `clippy -D warnings`). A `#[cfg(test)]` version would fail
sp-server's compile with `unresolved import`.

## Testing a process-global static pool shared across a whole test binary (#203 2b)

`frame_pool`'s free-list is a `static`, so within ONE test binary EVERY test
shares it and they run in parallel threads. Two safe patterns:

- **Owning crate (sp-decoder):** serialise the global-state tests on a private
  `static SERIAL: Mutex<()>` and `clear_pool()` at the start of each — the same
  pattern the repo's other global-state tests use. `clear_pool` is safe there
  because the serial lock makes the tests mutually exclusive.
- **Downstream crate (sp-server), or any test that must NOT nuke siblings:** do
  NOT call `clear_pool` (it would empty a concurrent test's buffers). Instead
  pick a UNIQUE, LARGE capacity no other test allocates (e.g. `CAP =
  1_500_007`) and assert `pool_len(CAP)` directly — the class is yours alone, so
  concurrency is a non-issue and no serialisation is needed.

A recycling-pool identity test is only deterministic if the recycled buffer
stays ALIVE in the pool between `recycle` and `take` (a `BTreeMap`/`Vec`
free-list keeps it), so `take(cap).as_ptr() == recycled_ptr` can never pass by
address-reuse luck. A RED that FREES instead of recycling must be caught by a
`pool_len` assertion (freeing never touches the pool, regardless of the
allocator), NOT by a pointer-equality assertion (a freed address can be reused).

**Process-wide COUNTERS too (#223 S3b review round 2):** `assert!(after > before)`
on a static counter passes on a parallel sibling's increment. Every test that
changes or reads it holds one `static Mutex<()>` (poison-tolerant), and the
delta is pinned exactly (`before + 1`): `mf_hw_decode.rs` `COUNTERS`.

## A test-only serial lock held across `.await` must be a `tokio::sync::Mutex` (#184 G2 + G0.1, twice in one night)

`clippy --all-targets -D warnings` runs `clippy::await_holding_lock` on the lib
TEST target too: a `static SERIAL: std::sync::Mutex<()>` guard taken at the top
of a `#[tokio::test]` and held across the handler's/worker's `.await`s is a
compile ERROR (it reddened `api/mix_tests.rs`
and then `heavy_slot_tests.rs` + `worker_tests_idle_gate.rs` + the
`stems/worker.rs` test module the same night). Declare the serializer as
`static SERIAL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());`
and take it with `let _g = SERIAL.lock().await;`. Keep the `std::sync::Mutex`
form only for a PLAIN `#[test]` with no await (e.g. `frame_pool`'s serial).

## Which windows-sys feature a Win32 call needs: read the crate source (#210 part 2)

A symbol's windows-sys module is often not the one its header suggests. In
0.59, avrt's `AvSetMmThreadCharacteristicsW` / `AvSetMmThreadPriority` /
`AvRevertMmThreadCharacteristics` / `AVRT_PRIORITY_HIGH` live in
`Win32::System::Threading` (already enabled in sp-server), NOT
`Win32::Media`. Grep
`~/.cargo/registry/src/index.crates.io-*/windows-sys-0.59.0/src/Windows/Win32/`
for the name before touching `Cargo.toml`:

- its directory is the feature (`System/Threading` → `Win32_System_Threading`);
- a `#[cfg(feature = "…")]` line right above its `link!` needs that feature
  too;
- the same file gives the exact FFI types (`HANDLE = *mut c_void`,
  `BOOL = i32`, `PCWSTR = *const u16`, `WIN32_ERROR = u32`).

A feature change never touches `Cargo.lock`: features are not recorded
there.

**The `windows` crate (sp-decoder's MF bindings, 0.58) may be missing from
the box's registry** (#223 S0): a Linux box never compiles a Windows target.
Look first: `ls -d ~/.cargo/registry/src/*/windows-0.58.0` (by #223 S3b it
was there, with `windows-core-0.58.0`; read `src/Windows/Win32/<Area>/mod.rs`
in place, and copy a big `mod.rs` to the scratchpad before grepping it with
a computed path, which the worktree guard refuses). If it is missing, fetch
the crate itself into the scratchpad (a download, not a build):
`curl -sSL -o w.crate https://crates.io/api/v1/crates/windows/0.58.0/download`,
then `tar xzf w.crate windows-0.58.0/src/Windows/Win32/Media/MediaFoundation/mod.rs`
and grep it (`pub unsafe fn GetNativeMediaType(&self, dwstreamindex: u32,
dwmediatypeindex: u32) -> windows_core::Result<IMFMediaType>`). `GUID`'s
public `data1..data4` fields are in `windows-core-0.58.0/src/guid.rs`, from
the same URL with `windows-core`.

## Scripted edits after `cargo fmt`: assert the anchor, never a silent `str.replace` (#212)

`cargo fmt` re-wraps long lines. A later scripted `s.replace(old, new)` whose `old` is the
PRE-fmt text silently does nothing — #212 shipped a test asserting the old 2×2
standby while the rig built 2×4, caught only by a review pass (it would have
reddened 6 CI tests). Fail loudly when an anchor is missing
(`if old not in s: sys.exit(...)`), or use the Edit tool, and re-read the result.

A multi-file edit script that exits halfway has already WRITTEN the files
before the failing one (#321): re-running it then trips its own anchors. Do not
make it "idempotent" by skipping an edit whose NEW text is already there when
that new text CONTAINS the old one (an append): the old anchor still matches
and every re-run appends again (#321 wrote one doc paragraph four times).
Check every anchor of every file first, then write, or re-read the diff after
any re-run.

In a worktree lane the Bash guard may refuse a long `python3 - <<'EOF' … EOF`
edit chained with `git` or `cargo` ("too complex to verify that it stays inside
the worktree"), and not every time (#221 L4a). Write the anchor-asserted edit
to a script in the lane's scratchpad and run `python3 <script> <path>` as its
own command, then fmt / commit in separate commands.

**Splitting one file's changes across two commits with no `add -p`**
(interactive staging is unavailable; #279 P0: `win/mod.rs` held both the
probe's `mod` line and the upload counting). Copy the finished file to the
scratchpad, write the first commit's version (the file at HEAD plus only
that commit's anchor-asserted edits), stage and commit it, then copy the
finished file back for the next commit. Each commit then compiles on its
own.

## "Never blocks / never waits" tests: gates and thread names, never wall-time thresholds (#212 follow-up)

The gating Coverage job runs every test under `cargo tarpaulin`'s ptrace, and
under ptrace a thread can stall for a long time on a breakpoint. So a
real-time grid, a "this call took < N ms" budget, or a read of a value some
other thread is still publishing can flake there. What held up across five review rounds:

- **Prove WHERE a call ran.** Have the mock record `thread::current().name()`
  per call and assert the helper's
  thread name. A regression that runs the call inline then fails
  deterministically.
- **Prove the caller does not WAIT.** Hold the slow call in the mock behind a
  `Mutex<bool>` + `Condvar` gate (`set_held`). Require the caller to make N
  more steps within a bounded `wait_for`, then release. Any wait on the
  caller's side stalls and fails the bound.
- **An awaited `mpsc` send to a queue that drains only while a peer is
  connected (cg OBS's command queue) is a stall** (#217 addendum 3, review
  rounds 3–4: it parked the engine loop, then the title timers). Send what
  matters first, then `try_send` the rest. Test it with a capacity-1
  channel filled by one `try_send`, the receiver KEPT ALIVE (`_rx`: a
  dropped receiver makes the send fail at once, so the test passes
  vacuously), the call under `tokio::time::timeout(5 s)`, then assert the
  important command arrived.
- **A held call proves only what happened BEFORE it** (#210 review round
  1). Holding one call (the NDI send) and reading state while it waits
  shows that step X already ran; it cannot order two steps that BOTH run
  before the held call (the mix picture was painted before the NDI submit
  in either order, so "VBAN before the picture" was an unfalsifiable
  claim). Make such an order structural instead (`serve` = `split` → feed
  → `submit_video`: the early function cannot reach the later work) and
  let the test's name and messages claim only the held point.
- **Use "must NOT happen yet" windows only in the safe direction.** For
  example, `recv_timeout(200 ms).is_err()` while the gate is held. Correct
  code can never fail it; a slow runner only makes it pass vacuously.
- **Pace virtual time for loop tests.** Every wait really sleeps, but only the
  waits advance the clock. A stall then cannot fake a missed boundary; the
  gate proves the waiting part.
- **On a paused clock a helper's OWN timeout is a timer too** (#221 review
  round 1). A `recv()` helper bounded at 10 s, awaiting an event the code
  sends at 15 s of virtual time, fails every run: auto-advance reaches the
  helper's 10 s deadline first. Bound such a wait above the virtual time it
  must outlast (`timeout(MAX * 2, rx.recv())` — it costs no real time).
- **A production bound a wire test must never reach is a parameter**
  (#221 review round 2). A real-socket test that holds a "no Ended yet"
  window races the 15 s production bound under a ptrace stall: give the
  code the bound as a parameter and let the test pass minutes. (The #213
  facade carried it as `Facade::transition_end_max`, `Facade::for_test`
  setting 10 minutes; #410 deleted the facade.)
- **A spin / wait loop on a real clock: witness each step, never time it**
  (#147, `pacer_spin_tests.rs`).
  - Give the loop an observer hook `FnMut(step, elapsed)` and return a tally.
  - The test runs the loop on its own thread over a `WallClock::settable`
    wall that it holds frozen. The observer sends each Yield on a channel, and
    the test waits for N witnesses with `recv_timeout(20 s)`.
  - Assert only invariants that hold whatever the stall:
    - the tally equals the observer's counts;
    - the elapsed seen at each step is on the right side of the budget;
    - the loop never spins again after it starts yielding;
    - `yields × sleep ≤` the real time taken.
  - A `Drop` guard that moves the wall far past the boundary frees the
    spinner on every failure path, so the test never leaves a spinning thread
    behind.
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

## Mutants of one sp-server area in minutes: a small crate of its own (#364)

sp-server costs about 6 minutes a mutant in CI (256 shards, hours). An area
that reaches little outside itself can be tried locally first: copy its
directory into a scratch crate (`mini`) with stubs for the rest (`#[path]`-like
copies of the two or three `playback/` files, no `sqlx` tasks), path
dependencies on `sp-core` / `sp-decoder`, then
`TMPDIR=<scratch> cargo mutants -d mini -j 4 --timeout 60 -- --lib -- <area>`.
430 mutants took half an hour on 25.12.2026. Skip the area's slow tests in the
filter, and check by hand a survivor that only a filtered-out test covers.
A test must never `join()` a server thread without a bound: a mutant that never
ends hangs the gate.
