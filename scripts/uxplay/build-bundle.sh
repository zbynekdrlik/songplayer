#!/usr/bin/env bash
# #364: build UxPlay (the AirPlay mirroring receiver, GPL-3.0, run by
# SongPlayer as a separate child process) in MSYS2 UCRT64 and collect a
# self-contained bundle: uxplay.exe + its DLL closure + only the GStreamer
# plugins its pipelines use + the licence texts and the source pointers.
#
# Runs inside the MSYS2 UCRT64 shell (CI: msys2/setup-msys2). Output:
#   $OUT_DIR/uxplay/...          the bundle tree
#   $OUT_DIR/uxplay-bundle.zip   the zip SongPlayer downloads (sha256-pinned)
#
# UxPlay is built with SongPlayer's patches (patches/*.patch, applied in
# order; a patch that does not apply fails the build). They ship in the
# bundle's licenses/ with a note: the modified source is upstream at
# $UXPLAY_COMMIT plus these patches (GPL-3.0: offered with the binary).
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
UXPLAY_REPO="https://github.com/FDH2/UxPlay.git"
UXPLAY_COMMIT="${UXPLAY_COMMIT:?set UXPLAY_COMMIT (full sha)}"
OUT_DIR="${OUT_DIR:?set OUT_DIR}"
WORK="${WORK_DIR:-$(mktemp -d)}"
PREFIX="${MINGW_PREFIX:?not in an MSYS2 MinGW shell}"   # e.g. /ucrt64

# The GStreamer plugins UxPlay's pipelines name (renderers/*.c), and the ones
# the RTP-forwarding pipelines (-vrtp / -artp) add. Kept as small as that.
# (`videoscale` lives in `videoconvertscale` since GStreamer 1.22.) UxPlay
# refuses to start without app / libav / playback / autodetect /
# videoparsersbad (`renderers/audio_renderer.c` `needed[]`).
PLUGINS=(
  coreelements app libav audioconvert audioresample volume level
  videoparsersbad audioparsers rtp udp videofilter videoconvertscale
  imagefreeze pango playback typefindfunctions autodetect
)

echo "== UxPlay ${UXPLAY_COMMIT}"
git clone --quiet "$UXPLAY_REPO" "$WORK/UxPlay"
git -C "$WORK/UxPlay" checkout --quiet "$UXPLAY_COMMIT"
mapfile -t PATCHES < <(find "$here/patches" -name '*.patch' | sort)
test "${#PATCHES[@]}" -gt 0 || { echo "no patches in $here/patches" >&2; exit 1; }
for p in "${PATCHES[@]}"; do
  echo "== patch $(basename "$p")"
  git -C "$WORK/UxPlay" apply --verbose "$p"
done
# 0001 (#364 round 8): RTP mode stamps both forwarded streams on the phone clock
grep -q "songplayer-0001" "$WORK/UxPlay/renderers/video_renderer.c"
grep -q "songplayer-0001" "$WORK/UxPlay/renderers/audio_renderer.c"
cmake -S "$WORK/UxPlay" -B "$WORK/build" -G Ninja -DCMAKE_BUILD_TYPE=Release \
  -DNO_MARCH_NATIVE=ON
cmake --build "$WORK/build"
test -f "$WORK/build/uxplay.exe"
bash "$here/check_baseline.sh" "$WORK/build/uxplay.exe"

# #364 round 8: with no phone, prove UxPlay's own renderers (the source just
# built) forward BOTH streams with RTP times that run on the phone clock:
# `rtp_pts_check` links renderers/video_renderer.c + audio_renderer.c, feeds
# them pictures and frames with phone-clock times the way uxplay.cpp does,
# and reads every RTP packet back. The pipelines are SongPlayer's own
# (`child::uxplay_args`; a test there keeps them alike).
VRTP="config-interval=1 timestamp-offset=0 perfect-rtptime=false ! udpsink host=127.0.0.1 port=5600 sync=false"
ARTP="pt=96 timestamp-offset=0 perfect-rtptime=false ! udpsink host=127.0.0.1 port=5602 sync=false"
gst_flags="$(pkg-config --cflags --libs gstreamer-1.0 gstreamer-app-1.0 gstreamer-video-1.0 gio-2.0)"
# shellcheck disable=SC2086
gcc -O1 -Wall -o "$WORK/rtp_pts_check.exe" "$here/rtp_pts_check.c" \
  "$WORK/UxPlay/renderers/video_renderer.c" "$WORK/UxPlay/renderers/audio_renderer.c" \
  -I"$WORK/UxPlay" $gst_flags -lm
"$WORK/rtp_pts_check.exe" "$here/rtp_pts_check.h264" 5600 5602 "$VRTP" "$ARTP"

B="$OUT_DIR/uxplay"
rm -rf "$B" && mkdir -p "$B/bin" "$B/lib/gstreamer-1.0" "$B/libexec/gstreamer-1.0" "$B/licenses"

cp "$WORK/build/uxplay.exe" "$B/bin/"
cp "$PREFIX/bin/gst-inspect-1.0.exe" "$B/bin/"
cp "$PREFIX/libexec/gstreamer-1.0/gst-plugin-scanner.exe" "$B/libexec/gstreamer-1.0/"
for p in "${PLUGINS[@]}"; do
  src="$PREFIX/lib/gstreamer-1.0/libgst${p}.dll"
  test -f "$src" || { echo "missing plugin $src" >&2; exit 1; }
  cp "$src" "$B/lib/gstreamer-1.0/"
done

# The DLL closure of every executable and plugin, taken from the MSYS2 prefix
# only (never Windows' own system DLLs).
win_prefix="$(cygpath -m "$PREFIX" | tr '[:upper:]' '[:lower:]')"
collect() {
  ntldd -R "$1" | awk '{print $3}' | tr '\\' '/' | while read -r dll; do
    lower="$(echo "$dll" | tr '[:upper:]' '[:lower:]')"
    case "$lower" in "$win_prefix"/*) echo "$dll" ;; esac
  done
}
mapfile -t roots < <(find "$B" -name '*.exe' -o -name '*.dll')
for r in "${roots[@]}"; do collect "$r"; done | sort -u | while read -r dll; do
  cp -n "$(cygpath -u "$dll")" "$B/bin/"
done

# Licences: UxPlay's own (with SongPlayer's patches to it), and every MSYS2
# package the bundle's files come from.
cp "$WORK/UxPlay/LICENSE" "$B/licenses/UxPlay-LICENSE.txt"
mkdir -p "$B/licenses/uxplay-patches"
cp "${PATCHES[@]}" "$B/licenses/uxplay-patches/"
cp "$here/build-bundle.sh" "$B/licenses/uxplay-patches/"
{
  echo "UxPlay ${UXPLAY_COMMIT} (${UXPLAY_REPO}), GPL-3.0-or-later"
  echo "MODIFIED by SongPlayer (https://github.com/zbynekdrlik/songplayer): uxplay.exe is built from"
  echo "UxPlay ${UXPLAY_COMMIT} with the patches in licenses/uxplay-patches/ applied in name order:"
  for p in "${PATCHES[@]}"; do echo "  $(basename "$p")"; done
  echo "That is the complete corresponding source of uxplay.exe. The script that builds it"
  echo "(MSYS2 UCRT64, cmake + ninja) is licenses/uxplay-patches/build-bundle.sh; the same"
  echo "patches and script are in SongPlayer's repository under scripts/uxplay/."
  echo "Built with MSYS2 UCRT64. Source of every component below: https://packages.msys2.org/ (each package links its PKGBUILD and upstream source)."
  echo
  find "$B" -type f \( -name '*.dll' -o -name '*.exe' \) ! -name uxplay.exe -printf '%f\n' | sort -u | while read -r f; do
    owner="$(pacman -Qqo "$PREFIX/bin/$f" 2>/dev/null || pacman -Qqo "$PREFIX/lib/gstreamer-1.0/$f" 2>/dev/null || pacman -Qqo "$PREFIX/libexec/gstreamer-1.0/$f" 2>/dev/null || true)"
    test -n "$owner" || { echo "no MSYS2 package owns $f" >&2; exit 1; }
    echo "$owner"
  done | sort -u | while read -r pkg; do
    pacman -Qi "$pkg" | awk -F': ' -v p="$pkg" '/^Version/{v=$2} /^Licenses/{l=$2} /^URL/{u=$2} END{printf "%s %s — %s — %s\n", p, v, l, u}'
    lic_dir="$PREFIX/share/licenses/${pkg#mingw-w64-ucrt-x86_64-}"
    if [ -d "$lic_dir" ]; then cp -r "$lic_dir" "$B/licenses/${pkg#mingw-w64-ucrt-x86_64-}"; fi
  done
} > "$B/licenses/COMPONENTS.txt"
echo "$UXPLAY_COMMIT" > "$B/UXPLAY_COMMIT"

(cd "$OUT_DIR" && rm -f uxplay-bundle.zip && zip -qr -X uxplay-bundle.zip uxplay)
sha256sum "$OUT_DIR/uxplay-bundle.zip"
du -sh "$B" "$OUT_DIR/uxplay-bundle.zip"
