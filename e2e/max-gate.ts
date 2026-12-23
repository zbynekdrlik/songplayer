/**
 * The `SP-program-MAX` post-deploy gate's decision (#223 S2), pure so the
 * mock suite tests it without a box (`max-gate.spec.ts`); the box read is
 * `post-deploy-max.spec.ts`. #239: and the decision for the `SP-program`
 * Spout sender (1920×1080) the same thread runs next to MAX
 * (`fhdGateFailures`).
 */

/** #239: `GET /api/v1/program` → `max.fhd` (sp-server `FhdStatus`). #251
 *  step 2: the FHD target is drawn by MAX's compose from MAX's upload, so it
 *  has no `upload_us_p99` of its own; `draw_us_p99` is its own part of the
 *  draw. */
export interface FhdStatus {
  enabled: boolean;
  state: string;
  reason: string | null;
  spout_name: string;
  listed_width: number;
  listed_height: number;
  submitted: number;
  failed: number;
  sender_backoffs: number;
  draw_us_p99: number;
  send_us_p99: number;
}

/** #272: `GET /api/v1/program` → `max.arena` (sp-server `ArenaStatus`): the
 *  grid the sends follow, Arena's own frames read through wall-bridge or the
 *  display's refresh. */
export interface ArenaStatus {
  /** `arena` | `display` | `none`. */
  grid: string;
  /** What wall-bridge's engine last answered (`ok`, `unreachable`, …). */
  engine: string;
  /** `null`: the setting is `off`, the display paces. */
  offset_us: number | null;
  arrival_age_ms: number | null;
  period_ns: number;
  /** From a send to Arena's next arrival instant, measured, µs. */
  send_to_arrival_us_p1: number;
  send_to_arrival_us_p50: number;
  send_to_arrival_us_p99: number;
  steps: number;
  source_changes: number;
}

/** `GET /api/v1/program` → `max` (sp-server `MaxStatus`). */
export interface MaxStatus {
  enabled: boolean;
  state: string;
  width: number;
  height: number;
  submitted: number;
  coalesced: number;
  failed: number;
  upload_us_p99: number;
  draw_us_p99: number;
  send_us_p99: number;
  /** #279 P0: plane bytes uploaded, MB/s, and pictures uploaded per second
   *  (logged, not gated). */
  upload_mb_s?: number;
  uploads_per_s?: number;
  send_at_us_p50: number;
  send_at_us_p99: number;
  send_at_us_max: number;
  send_late: number;
  vblank_output: string | null;
  vblank_tracking: boolean;
  /** #243: `measuring` | `ticking` | `not_ticking`, `null` with no tracker. */
  vblank_state: string | null;
  vblank_period_ns: number;
  vblank_phase_us: number;
  /** #251: the setting `program_max_compose_phase_ms`, µs. */
  compose_phase_us: number;
  send_off_grid: number;
  send_phase_us_p50: number;
  send_phase_us_p99: number;
  /** #251: where after the vblank the composes started, µs. */
  compose_phase_us_p50: number;
  compose_phase_us_p99: number;
  /** #251: jobs taken after their compose instant (composed at once). */
  compose_late: number;
  slot_repicks: number;
  device_resets: number;
  sender_backoffs: number;
  spout_name: string;
  adapter: string | null;
  fhd: FhdStatus;
  /** #272. */
  arena: ArenaStatus;
}

/** Boundaries that must go out between the two reads: one grid second (the
 *  program sends one per 30 fps slot, standby pairs included). */
export const MIN_BOUNDARIES = 30;

/** #223 follow-up: each Spout send starts in a slot of the grid Arena
 *  renders in (#272: its own frames, `max.arena.grid` "arena", else the
 *  primary display's refresh; either way the phases count from the grid's
 *  origin, which the texts below call the vblank),
 *  `vblank_phase_us` after its vblank (`program_max_vblank.rs`), so the
 *  median start lies in [phase, phase + `SEND_PHASE_SLACK_US`]: outside it
 *  the sends are not paced on Arena's rhythm and the wall stutters. */
export const SEND_PHASE_SLACK_US = 1_500;

/** #251: each MAX compose (the 4K uploads and the blend draw) starts at its
 *  own phase of the same grid, `compose_phase_us` after the vblank, so its
 *  GPU work keeps clear of the instants Arena renders and reads Spout in
 *  (SNV's wall jumped back one picture while it drifted through them). The
 *  median start lies in [phase, phase + `COMPOSE_PHASE_SLACK_US`] while the
 *  grid ticks. */
export const COMPOSE_PHASE_SLACK_US = 1_500;

/** #272: on Arena's frames the median start may lie this far BEFORE the
 *  phase. The period is fitted anew with every picture (16 668 – 16 700 us in
 *  the first 20 minutes on resolume-snv, 23.12.2026), so a start counted into
 *  the refresh of its own time is not the setting modulo the period read
 *  later. On the display's grid no start may lie before it. */
export const REFIT_SLACK_US = 50;

/** #272: on Arena's own frames the MEASURED time from a send to Arena's next
 *  picture lies this near to what the settings ask (offset − phase): the
 *  grid's own phase cannot show a grid that lost Arena. */
export const ARRIVAL_SLACK_US = 1_500;

/** A phase setting as a median start reads it: a setting of a refresh or
 *  more lands that far into a later refresh (#243), so it is read modulo
 *  the refresh. */
function phaseInRefresh(settingUs: number, periodUs: number): number {
  return periodUs > 0 ? Math.floor(settingUs % periodUs) : settingUs;
}

/** A slot is picked anew when the drift between Arena's frames (or the
 *  display) and SongPlayer's 30 fps carries the lead out of its window. With
 *  Arena at 16.669 ms a frame that is once per 110-155 s, and a step of its
 *  clock can bring one forward: 14 in 25 minutes of undisturbed playback, two
 *  of them 42 s apart (23.12.2026, #272). The two reads lie about two seconds
 *  apart, so a second pick between them means the pick flaps. */
export const MAX_SLOT_REPICKS = 1;

/**
 * #365 (owner, 9.12.2026): a PC with NO display refresh to pace on — its
 * primary does not tick (resolume-pp: a notebook with its lid closed on
 * purpose) AND Arena draws on no display (`GET /api/v1/wall` state
 * `no_display_output`: the wall is fed through wall-bridge, which reads
 * Spout on its own clock) AND Arena's own frames cannot be read either (#272: with
 * them the sends have a grid, and it is judged). Measured there: DWM composes on demand, its
 * refresh count moves once per query, so no 60 Hz grid exists to send on.
 * The grid checks are not judged on such a PC; every other check is.
 * resolume-snv's wall output ticks, so it keeps the whole gate.
 */
export function noDisplayToPaceOn(second: MaxStatus, wallState: string | null): boolean {
  return (
    second.vblank_state === "not_ticking" &&
    wallState === "no_display_output" &&
    second.arena.grid !== "arena"
  );
}

/** #272: whether this node's sends must follow Arena's own frames: every
 *  node but PP, whose Arena no wall-bridge engine reads. */
export function mustFollowArena(nodeName: string | null): boolean {
  return nodeName !== "pp";
}

/** #272: why the sends do not follow Arena's own frames, measured; empty
 *  when they do. The display's grid under a dead or old engine, or nothing
 *  measured, is the feature not working. */
export function arenaReadFailures(arena: ArenaStatus): string[] {
  if (arena.offset_us === null) {
    return [
      `the setting program_max_arena_offset_ms is "off": the sends follow the grid "${arena.grid}", not Arena's frames`,
    ];
  }
  if (arena.grid !== "arena") {
    const still =
      arena.engine === "ok" ? ", but its pictures make no grid (none for 8 s, or another rate)" : "";
    return [
      `the sends follow the grid "${arena.grid}", not Arena's frames: wall-bridge's engine answers "${arena.engine}"${still}`,
    ];
  }
  const failures: string[] = [];
  if (!(arena.send_to_arrival_us_p99 > 0)) {
    failures.push("no send was measured against Arena's pictures (send_to_arrival_us_p99 0)");
  }
  if (!(arena.period_ns > 0)) {
    failures.push("Arena's refresh is not measured (arena.period_ns 0)");
  }
  return failures;
}

/** #272: the sends on Arena's grid, measured against its own pictures. */
function arrivalFailures(max: MaxStatus): string[] {
  const { grid, offset_us, send_to_arrival_us_p50: median, send_to_arrival_us_p99 } = max.arena;
  if (grid !== "arena" || offset_us === null || send_to_arrival_us_p99 === 0) return [];
  const periodUs = max.vblank_period_ns / 1_000;
  const want = (((offset_us - max.vblank_phase_us) % periodUs) + periodUs) % periodUs;
  const past = Math.abs(median - want);
  if (Math.min(past, periodUs - past) <= ARRIVAL_SLACK_US) return [];
  return [
    `the Spout sends start ${median} us before Arena's next picture (median), not ${Math.round(want)} us`,
  ];
}

/**
 * Why the box fails the gate between two reads of `max` (`first` before
 * `second`); empty when it passes: the setting on, the 3840×2160 canvas under
 * `SP-program-MAX`, a hardware adapter (never the Basic Render Driver), the
 * thread `running`, at least `MIN_BOUNDARIES` more boundaries out, and in
 * between none coalesced (the thread kept up with the program's 30
 * boundaries a second: a 2-deep queue drops the oldest only when it falls
 * behind), none failed and no device lost; and every boundary in between
 * sent on the grid (Arena's frames or the display's refresh), the median at the phase setting,
 * the slot picked anew at most `MAX_SLOT_REPICKS` times; and (#251) while
 * the grid ticks, the median compose start at the compose phase setting; and
 * (#272) on Arena's own frames, the sends where its pictures ask for them.
 * `wallState` is `GET /api/v1/wall`'s `state` (#365: `noDisplayToPaceOn`);
 * with `arenaRequired` (`mustFollowArena`) a grid not made of Arena's
 * measured frames fails (`arenaReadFailures`).
 */
export function maxGateFailures(
  first: MaxStatus,
  second: MaxStatus,
  wallState: string | null = null,
  arenaRequired = false,
): string[] {
  const failures: string[] = [];
  if (!second.enabled) failures.push("program_max_enabled is off");
  if (second.width !== 3840 || second.height !== 2160) {
    failures.push(`the canvas is ${second.width}x${second.height}, not 3840x2160`);
  }
  if (second.spout_name !== "SP-program-MAX") {
    failures.push(`the Spout name is ${second.spout_name}`);
  }
  if (second.adapter === null) {
    failures.push("no compositor was built (no adapter)");
  } else if (/basic render/i.test(second.adapter)) {
    failures.push(`it composes on ${second.adapter}, not a hardware GPU`);
  }
  if (second.state !== "running") failures.push(`the state is ${second.state}`);
  const sent = second.submitted - first.submitted;
  if (sent < MIN_BOUNDARIES) {
    failures.push(`only ${sent} boundaries went out (at least ${MIN_BOUNDARIES})`);
  }
  const coalesced = second.coalesced - first.coalesced;
  if (coalesced > 0) {
    failures.push(`${coalesced} boundaries coalesced (MAX fell behind the program)`);
  }
  const failed = second.failed - first.failed;
  if (failed > 0) failures.push(`${failed} boundaries failed`);
  const lost = second.device_resets - first.device_resets;
  if (lost > 0) failures.push(`the device was lost ${lost} times`);
  if (second.vblank_output === null) {
    failures.push("no display output paces the sends (no vblank tracker)");
  }
  if (arenaRequired) failures.push(...arenaReadFailures(second.arena));
  if (noDisplayToPaceOn(second, wallState)) return failures;
  const onArena = second.arena.grid === "arena";
  const offGrid = second.send_off_grid - first.send_off_grid;
  if (offGrid > 0 || !second.vblank_tracking) {
    failures.push(`${offGrid} boundaries were sent off the ${onArena ? "grid of Arena's frames" : "display's refresh grid"}`);
  }
  // #272: a display that does not tick matters only while it is the grid.
  if (!onArena && second.vblank_state === "not_ticking") {
    failures.push(
      `the display output ${second.vblank_output} does not tick (vblank_state not_ticking): WaitForVBlank does not wait`,
    );
  }
  const phase = second.send_phase_us_p50;
  const setting = second.vblank_phase_us;
  // #243: a setting of a refresh or more lands that far into a later
  // refresh (the pacer's slot is vblank + phase), so the median start is the
  // setting modulo the refresh: SNV's 19 ms = 2333 us at 16 666.7 us.
  const periodUs = second.vblank_period_ns / 1_000;
  const want = phaseInRefresh(setting, periodUs);
  const early = onArena ? REFIT_SLACK_US : 0;
  if (phase < want - early || phase > want + SEND_PHASE_SLACK_US) {
    const into = want === setting ? "" : ` (${want} us into the refresh)`;
    failures.push(
      `the Spout sends start ${phase} us after the vblank (median), not at the ${setting} us phase${into}`,
    );
  }
  if (onArena || second.vblank_state === "ticking") {
    const composed = second.compose_phase_us_p50;
    const composeSetting = second.compose_phase_us;
    const composeWant = phaseInRefresh(composeSetting, periodUs);
    if (composed < composeWant - early || composed > composeWant + COMPOSE_PHASE_SLACK_US) {
      const into = composeWant === composeSetting ? "" : ` (${composeWant} us into the refresh)`;
      failures.push(
        `the MAX composes start ${composed} us after the vblank (median), not at the ${composeSetting} us compose phase${into}`,
      );
    }
  }
  failures.push(...arrivalFailures(second));
  const repicks = second.slot_repicks - first.slot_repicks;
  if (repicks > MAX_SLOT_REPICKS) {
    failures.push(`the send slot was picked anew ${repicks} times between the reads`);
  }
  return failures;
}

/**
 * #239: why the box fails the `SP-program` (1920×1080) Spout gate between
 * two reads of `max.fhd` (`first` before `second`); empty when it passes:
 * its setting on and no switch keeping it off, the sender `SP-program`
 * `running`, Spout's registry listing it at 1920×1080 (the thread's own
 * read, as a receiver reads it), at least `MIN_BOUNDARIES` more boundaries
 * out, and in between none failed and no sender refused.
 */
export function fhdGateFailures(first: FhdStatus, second: FhdStatus): string[] {
  const failures: string[] = [];
  if (!second.enabled) failures.push("program_spout_fhd_enabled is off");
  if (second.reason !== null) failures.push(`the SP-program sender is off: ${second.reason}`);
  if (second.spout_name !== "SP-program") {
    failures.push(`the FHD Spout name is ${second.spout_name}`);
  }
  if (second.state !== "running") failures.push(`the SP-program sender is ${second.state}`);
  if (second.listed_width !== 1920 || second.listed_height !== 1080) {
    failures.push(
      `Spout lists SP-program at ${second.listed_width}x${second.listed_height}, not 1920x1080`,
    );
  }
  const sent = second.submitted - first.submitted;
  if (sent < MIN_BOUNDARIES) {
    failures.push(`only ${sent} SP-program boundaries went out (at least ${MIN_BOUNDARIES})`);
  }
  const failed = second.failed - first.failed;
  if (failed > 0) failures.push(`${failed} SP-program boundaries failed`);
  const refused = second.sender_backoffs - first.sender_backoffs;
  if (refused > 0) failures.push(`the SP-program sender was refused ${refused} times`);
  return failures;
}
