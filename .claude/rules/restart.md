---
paths:
  - "crates/sp-keeper/**"
  - "crates/sp-core/src/crash_restarts*.rs"
  - "crates/sp-server/src/crash_restarts*.rs"
  - "crates/sp-server/src/playback/playing_point*.rs"
  - "crates/sp-server/tests/child_sockets.rs"
  - "src-tauri/keeper.nsh"
  - "src-tauri/src/bin/sp-keeper.rs"
  - "src-tauri/src/lib.rs"
  - "src-tauri/src/tray.rs"
  - "scripts/app-gone.ps1"
  - "scripts/crash-record-aside.mjs"
  - "scripts/keeper-e2e.ps1"
  - "scripts/tests/test_app_gone.py"
  - "scripts/tests/test_no_crash_gate.py"
  - ".github/workflows/ci.yml"
  - ".github/workflows/deploy-pp.yml"
  - "e2e/health-crash.spec.ts"
  - "e2e/no-crash.mjs"
---

# Restart after a crash: `sp-keeper.exe` (#414)

- MediaPlayer starts `sp-keeper.exe` (installed beside it) first thing. The keeper waits for
  MediaPlayer's process to END and starts it again. It never judges a hang.
- **To stop the app for good, end `sp-keeper.exe` first, or use tray Exit.** A bare
  `taskkill` of MediaPlayer, also from Task Manager, looks like a crash and it comes back.
- Not a crash: exit code 0, an end the app announced (tray Exit sets the keeper's named
  event), Windows logging off, another MediaPlayer already running.
- Waits: 2, 5, 15, 60, 300 s (`sp_core::crash_restarts::WAITS_S`). After the sixth crash in a row
  it gives up; 10 minutes of running end the row.
- It waits for the helpers of the old process (`HELPERS`) and ends the ones left after 15 s.
  30 s after that first attempt it starts the app whatever is left, and logs the names: one
  output that stays taken is better than no app. A process list it cannot read counts as a
  helper left. If it cannot wait for the app itself, it does nothing while MediaPlayer is listed.
  A new helper exe of ours goes into `HELPERS` and into `scripts/app-gone.ps1`
  (`test_app_gone.py` compares them).
- **Everything else the app starts ends with it** (#418, `sp-keeper/src/children.rs`): the app
  puts itself into a Windows job right after it started the keeper. No child can leave that job,
  so a program that must outlive the app cannot be started by the app.
- A child gets every INHERITABLE handle of the app, and a socket it got stays taken after the app
  is gone. Std's and tokio's sockets are not inheritable (mio from 1.2.6). On Windows a
  `try_clone()` of a std socket IS: clear `HANDLE_FLAG_INHERIT` on the clone. **Still open:** dstack
  clones its 32 Dante RX sockets so (dstack#664), and `uxplay.exe`, which always runs, gets them.
  Until that is fixed and our pin moved, EVERY reopening of the Dante output inside the running app
  fails with os error 10048 until uxplay ends (seen live 23.12.2026: FOH silent for 45 s).
- What the program does then (`playing_point.rs`, setting `playing_point`, at most 5 s old):
  - After the FIRST crash of a row it plays on at the same item and position. A paused one opens
    paused on its picture, one held at its end on its last picture (at most 0.5 s before the end).
    An older point gives no position: what was heard is picked anew, what was paused opens paused
    from its start.
  - After a later crash it steps past that song, which may be the cause: a presentation goes to
    its next item, a custom playlist to its next song, Loop loops another song from then on.
  - **A silent program never starts to play by itself.** Paused: what it steps to opens paused, also
    when the paused song is gone; with nothing to open it stays black. Song ended or failed
    with none to follow (`ended` in the point, `song_over` in the engine): nothing is picked, also
    not when a download finishes. The operator starts it: ▶ on a YouTube playlist; a tap on the
    song on a custom playlist in Single, a tap on the item in a presentation (▶ picks nothing there).
  - That silence is of one RUN: a planned start and the restarts after its crashes (`--run` in the
    keeper's and the app's arguments, stored with the point). A planned start ends it. From an
    earlier run's point a second crash takes only the song to step past.
  - The only song or item there plays again. A crash is not proven to be its fault, a black wall
    is no better, and the keeper gives up after the sixth crash anyway.
  - Only the playlist that is on program when the app comes back; a later cut starts as always.
- Where to look: `C:\ProgramData\SongPlayer\sp-keeper.log`, `crash-restarts.json` (the last 20),
  the fault ledger (path `app`, kind `crash`, amount = the exit code),
  `GET /api/v1/crash-restarts`, the health bar's segment. Its `error` says that the record cannot
  be read, or that the keeper could not write a crash (`--unrecorded` in the app's arguments; a
  later start by hand forgets that one). The health bar then warns "Záznam o pádoch nie je úplný".
  A deploy renames a record it cannot read to `crash-restarts.unreadable-<time>.json`
  (`scripts/crash-record-aside.mjs`): that deploy's gate fails, the next one's does not.
- A keeper-started app is no child of the Windows task: the task reads `Ready` while the app runs.

## Deploys and the installer

- Every step that stops the app: `taskkill` `sp-keeper.exe`, then the app, then
  `scripts/app-gone.ps1`, which waits for the app, all our helpers and every program that runs
  from `cache\tools` (found by that folder, never by a bare name), ends the ones left after 5 s
  and exits 1 naming what still runs after 30 s. Nothing is installed then: SNV starts the app
  the box had, says whether it answers and a keeper watches it, and fails; PP fails and its
  always() step does it. An evaluation started by hand from `cache\tools` (`lyrics_venv`) is
  ended by a deploy too.
- Both E2E jobs end with `e2e/no-crash.mjs`: red when the app crashed since the deploy stopped
  the old one, when no keeper watches it, or when the answer has an `error`. The suite alone can pass over a crashing build.
- `src-tauri/keeper.nsh` does the same first step in the installer and the uninstaller.
- `scripts/keeper-e2e.ps1` (end of the job `Build Tauri (Windows)`) installs the built
  installer on the hosted runner, kills the app and sees it come back, and sees it stay down
  after a planned end, a deploy's stop and an install.
