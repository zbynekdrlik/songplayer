---
paths:
  - "src-tauri/src/picker.rs"
  - "src-tauri/capabilities/**"
  - "src-tauri/build.rs"
  - "sp-ui/src/components/app_window.rs"
  - "crates/sp-server/src/presentation/picked*.rs"
  - "e2e/presentations-app-window.spec.ts"
---

# The dashboard in the app's own window (#430)

- The app runs as administrator (its Windows task, #147). There WebView2 159
  opens no file dialog for `<input type="file">` and "Save as"
  (WebView2Feedback#5848). So a page that wants a file asks the app:
  `app_window::here()` → `pick_files` → the parts by key. A new file input
  needs the same branch.
- To Tauri the page is a REMOTE origin (`http://127.0.0.1:8920`): a new
  command is named in `build.rs`, handled in `lib.rs` and allowed in
  `capabilities/dashboard.json`, else the page gets "not allowed".
- `cargo clippy` in `src-tauri` works on Linux once
  `resources/sp-web-host.dll` exists (an empty file does; remove it after).
  A small Tauri app with these commands runs under
  `dbus-run-session -- xvfb-run` with the mock server; the dialog itself only
  shows on Windows.
