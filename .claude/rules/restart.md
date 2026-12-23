---
paths:
  - "crates/sp-keeper/**"
  - "crates/sp-core/src/crash_restarts*.rs"
  - "crates/sp-server/src/crash_restarts*.rs"
  - "crates/sp-server/src/playback/playing_point*.rs"
  - "src-tauri/keeper.nsh"
  - "src-tauri/src/bin/sp-keeper.rs"
  - "src-tauri/src/lib.rs"
  - "src-tauri/src/tray.rs"
  - "scripts/app-gone.ps1"
  - "scripts/keeper-e2e.ps1"
  - "scripts/tests/test_app_gone.py"
  - ".github/workflows/ci.yml"
  - ".github/workflows/deploy-pp.yml"
  - "e2e/health-crash.spec.ts"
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
- It starts nothing while a helper of the old process lives (`HELPERS`); a helper left after
  15 s is ended. A new helper exe of ours goes into `HELPERS` and into `scripts/app-gone.ps1`
  (`test_app_gone.py` compares them).
- After the FIRST crash of a row the program plays on at the item and position of at most
  5 s before (setting `playing_point`). After a second one it picks a song as always, so a
  song that kills the app is not played for ever.
- Where to look: `C:\ProgramData\SongPlayer\sp-keeper.log`, `crash-restarts.json` (the last 20),
  the fault ledger (path `app`, kind `crash`, amount = the exit code),
  `GET /api/v1/crash-restarts`, the health bar's segment.
- A keeper-started app is no child of the Windows task: the task reads `Ready` while the app runs.

## Deploys and the installer

- Every step that stops the app: `taskkill` `sp-keeper.exe`, then the app, then
  `scripts/app-gone.ps1`, which waits for the app and all our helpers, ends helpers left after
  5 s and exits 1 naming what still runs after 30 s. Nothing is installed then: SNV starts the
  app the box had and fails, PP fails and its always() step starts the app.
- `src-tauri/keeper.nsh` does the same first step in the installer and the uninstaller.
- `scripts/keeper-e2e.ps1` (end of the job `Build Tauri (Windows)`) installs the built
  installer on the hosted runner, kills the app and sees it come back, and sees it stay down
  after a planned end, a deploy's stop and an install.
