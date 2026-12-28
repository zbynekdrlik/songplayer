# sp-web-host: the web page host (songplayer#415)

Shows web pages off-screen with CEF, in its own contained process. It runs in one
of two forms, chosen by its one argument:

- `--sp-pipe=<name>`: SongPlayer's (`src/serve/`). SongPlayer's side is
  `crates/sp-server/src/web_host/`; both speak `crates/sp-web/src/protocol.rs`.
  It runs only while a page is loaded.
- `--sp-trial-config=<file>`: the trial, which shows one page and measures it.

It never listens on a port, opens no window and no sound device.

- `src/`: `sp_web_host.dll`, loaded by CEF's own `bootstrap.exe` (renamed to
  `sp-web-host.exe`), which is how CEF gives a Windows program its sandbox.
- `trial/`: `sp-web-trial.exe`: gets the CEF build, starts the host in a Job
  object, watches it from outside, and checks it against local test pages.
- `trial.ps1`: a trial on a real PC, with the packet counters of every network
  adapter without the page, with it, and without it again.

CEF is OBS's build, because it plays H.264 and AAC. `crates/sp-web/src/bundle.rs` pins its
address and sha256; each PC downloads it from OBS. Do not put its files into our
artifacts: that would redistribute the codecs. The one exception is `lib/libcef.lib`,
the import library: a list of names without code, so that a build needs no download.
`web-host.yml` checks that it is the pinned build's; a new pin brings a new one. The `cef` crate's bindings fit it
because both have the same C interface hash, which the host checks at every
start. When you change one of the two versions, compare that hash first.

## Build

Run cargo inside this folder: `.cargo/config.toml` stops the `cef-dll-sys` build
script from downloading a second CEF, and it counts only from here.

```powershell
cargo build --release -p sp-web-trial -p sp-web-host
$cef = target\release\sp-web-trial.exe bundle --tools C:\Temp\tools
$exe = target\release\sp-web-trial.exe assemble --cef $cef --dll target\release\sp_web_host.dll
target\release\sp-web-trial.exe selftest --host $exe --out C:\Temp\selftest
```

On Linux the Windows code can be checked with
`cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu`.

`ci/build.ps1` builds `sp-web-host.dll` the same way for the installer.
SongPlayer's own client is tried with the host by
`crates/sp-server/examples/web_host_selftest` (see `web-host.yml`, which also
leads its names to 127.0.0.1).

## No admin rights

The host never runs elevated. An elevated starter gives it a filtered copy of its
own token (`crates/sp-web/src/win/token.rs`) and adds the user to the rights of the output
and profile folders, which the host could otherwise not write. The host refuses to
start as an admin. This matters for SongPlayer too: Chromium, started elevated by a
UAC admin, starts itself a second time and ends the first process, so its parent
believes that the browser has ended. `ci/uac.ps1` reproduces that on a hosted runner.

When the host ends badly, its reason (also the text of a panic) is in `host.log`,
at the end of `report.json` as `said`, and on the screen.

## The built-in pages

`trial.ps1 -Page <name>` (or `sp-web-trial run --page <name>`) shows a page of our
own instead of a web address: `numbered` (an animation with a readable picture
number), `tone` (1 kHz), `clip`, `clip-1080` and `clip-2160` (H.264 with AAC).
`-Size` sets the page, for example `3840x2160`. `findings` in `report.json` says
what had to be true and what was measured; `host.players` names the decoder.
Chromium decodes the small `clip` on the processor by choice.

These pages come from a server on 127.0.0.1, whose one port is opened for them.
No page reaches anything else on this PC, because SongPlayer's API listens there
(`crates/sp-web/src/reach.rs`). In the trial a foreign name that resolves to this
PC still gets through. In SongPlayer's form the browser has one way to the
network: SongPlayer's proxy on 127.0.0.1, which looks each server up, judges it
and connects to the very address it judged
(`crates/sp-server/src/web_host/proxy.rs`), and lets a page reach a program on
this PC only by the port that a page's own address names outright.

## A script of clicks and text

`-Script` takes a JSON list. `at_ms` counts from the end of the first load; the
places are pixels of the page.

```json
[
  { "at_ms": 2000, "do": "click", "x": 640, "y": 400 },
  { "at_ms": 3000, "do": "text", "text": "ľščťžýáíé" },
  { "at_ms": 3500, "do": "key", "code": 13 },
  { "at_ms": 5000, "do": "snapshot", "name": "after" }
]
```

A click measures the time until its own pixel changes colour; `"watch": [x, y]`
watches another one. The other steps are in `trial/src/config.rs`.
