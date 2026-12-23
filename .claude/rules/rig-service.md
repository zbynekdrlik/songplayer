---
paths:
  - "crates/sp-server/src/rig/**"
  - "crates/sp-core/src/rig*.rs"
  - "crates/sp-core/src/program_transition_save.rs"
  - "docs/rig-service.md"
  - "sp-ui/src/components/rig_machine_field.rs"
  - "e2e/rig-service-gate*.ts"
  - "e2e/post-deploy-rig-service.spec.ts"
  - "e2e/settings-rig-machine.spec.ts"
---

# The rig-service contract (#405): dcontroller watches and sets SongPlayer

dcontroller defines the contract (its `docs/rig-service-contract.md`,
version 2); SongPlayer's side is `docs/rig-service.md`. What the contract
does not cover goes to dcontroller as a ticket, never a shape of our own.

## One tree, three uses (`rig/tree.rs`, `rig/config.rs`)

- `config::tree(stored)` builds the fields with their values, bounds and
  Slovak titles; `Node::config`, `Node::schema` and `Node::read` (a `PUT`)
  walk it. A new field is one entry there plus its key in `KEYS` (and one `?`
  in `load`'s SQL) and one row in the doc (`doc_tests.rs` fails without it).
- Bounds are the constants of the module that owns the setting
  (`output_gain`, `presentation_gain`'s volume limits, `config`'s transition
  lengths, `FxProfile::ALL`, `TransitionMode::NAMES`), never a number written
  here; `the_schema_and_the_settings_checks_agree_at_every_edge` compares
  them with the settings PATCH's own checks. The PATCH has no check of
  `program_transition*` (a bad value reads as the default), so there the
  schema is the only one.
- Never a field: a secret, an output's transport, adding or removing an
  output. An unknown key in a `PUT` is refused by name.
- The config shows what SongPlayer PLAYS (a blank reads as its default, a
  value out of range clamped); only changed fields are written, so an
  unchanged `PUT` never turns a blank setting into `0`.

## Writing

- `put` holds `playlist_fx::WRITES`, the lock every settings PATCH and
  playlist sound write takes, from the read to the commit: the `If-Match`
  comparison and the write are one. A new writer of one of these settings
  takes that lock too.
- It stores through `api::settings::prepare` + `store` (split out of
  `update_settings` for this), so what a save sets off (PP's copy loaded at a
  switch into `pp`, PP's push at a presentation gain) happens here too.
- An outputs change rewrites the whole list: refused while a stored entry is
  unreadable (`whole_list`), it would be lost.
- After `store` the answer is built from the read + the writes: a second read
  could fail and call a stored change refused.
- `caller` in the log line is the connection's address: both listeners serve
  `into_make_service_with_connect_info::<rig::caller::Caller>()`. Through the
  cloudflared tunnel it is 127.0.0.1.

## Status facts that look right and are not

- `health.last_stamp_100ns` moves with NO NDI sender attached (#357: the loop
  serves every boundary); `last_wire_stamp_100ns` moves only with one, and
  `bad` is judged from it.
- A program that goes out can still be black: `source_problem` reads the
  on-air playlist's own health row (`open_failures.count` from
  `failure_backoff::FIRST_PAUSED`, so a try under way does not hide it) and
  the NDI input.
- `machine.addresses` come from the LAN leg's and the Dante guard's subnets,
  never "all but loopback": dcontroller joins to the machine whatever it
  reads at one of them.

## What dcontroller's form and Map need (read in its code, 22.12.2026)

- A link's `direction` is seen from the service: `up` comes to it, `down`
  leaves it (`crates/api/src/service.rs::Link::arrows`). Every output is
  `down`.
- An `object` with no `properties` becomes a raw JSON field unless it is
  `readOnly`; hence `readOnly` on `audio_outputs` with no output.
- With an `additionalProperties` SCHEMA a map's items are titled by their
  keys; with listed `properties` by their `title`. Outputs are listed, so the
  form shows their names.
- The save sends a whole number as an integer (`-6`) and an untouched one as
  read; `Json::Number` writes whole numbers as integers too.
- A 400's `error` is shown as it is.

## Nastavenia

- `rig_machine_name` (`sp_core::rig`): blank = `COMPUTERNAME` in lower case;
  sent only when changed.
- The form sends `program_transition` and `_ms` each only when changed
  (`kind_to_send`, `ms_to_send`): every change saves the whole form, and an
  open tab would put back what dcontroller set. A setting added to the contract's list
  needs the same in the form.
