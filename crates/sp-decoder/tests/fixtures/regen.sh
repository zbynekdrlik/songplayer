#!/usr/bin/env bash
# Regenerate committed test fixtures for sp-decoder.
#
# These fixtures are used by integration tests in crates/sp-decoder/tests/.
# They are committed as binary blobs (~3 KB each) so CI does not need FFmpeg
# to run the tests. Run this script after any intentional change to the
# fixture shape.
set -euo pipefail

cd "$(dirname "$0")"

# Silent stereo 48 kHz FLAC, exactly 3.000 seconds.
# FLAC compresses pure silence extremely well — ~3 KB.
ffmpeg -y \
  -f lavfi -i "anullsrc=r=48000:cl=stereo" \
  -t 3 \
  -c:a flac -compression_level 5 \
  silent_3s.flac

# The same, exactly 4.000 seconds (192000 frames): audio that outlasts the
# 3 s video by 1 s (#257, `split_synced.rs`: a seek past the video's end).
ffmpeg -y \
  -f lavfi -i "anullsrc=r=48000:cl=stereo" \
  -t 4 \
  -c:a flac -compression_level 5 \
  silent_4s.flac

# 160x120 testsrc2 H.264 video, exactly 3.000 seconds, no audio track.
#
# The original intent was a 32x32 all-black fixture (smaller file) but
# Media Foundation's H.264 decoder returned end-of-stream immediately on
# such a tiny all-zero source — either a minimum-size constraint inside
# the hardware transform or an optimisation that folds constant-colour
# frames away. testsrc2 at 160x120 produces a real coloured test pattern
# that MF decodes normally. The filename is kept as `black_3s.mp4` for
# history; the test fixture is no longer black, only silent and tiny.
ffmpeg -y \
  -f lavfi -i "testsrc2=s=160x120:d=3:r=30" \
  -c:v libx264 -pix_fmt yuv420p \
  -an \
  black_3s.mp4

# Sample-index ramps (#148 v3 — seek trimming). 24-bit stereo 48 kHz, 3.000 s
# (144000 frames). Frame n encodes its own index: left = n, right = -n
# (n / 2^23 as float → exactly n in the top 24 bits of the s32 sample). The two
# files differ ONLY in the FLAC block size, so symphonia's Accurate seek lands on
# different block starts — the stem-mix alignment test relies on that.
# `-lpc_type fixed` keeps them small (~45 KB); the ramp is exact either way.
for block in 4096 4608; do
  ffmpeg -y \
    -f lavfi -i "aevalsrc=exprs=n/8388608|-n/8388608:s=48000:d=3" \
    -c:a flac -sample_fmt s32 -bits_per_raw_sample 24 \
    -frame_size "$block" -lpc_type fixed \
    "ramp_${block}.flac"
done

# #360: the screen share's H.264 decode test (tests/h264_mft.rs): a moving
# 64x50 picture (50 rows: the decoder pads them to 64), baseline, 6 frames, a
# key frame every 3, one access unit per access-unit delimiter, raw Annex B;
# and the same stream decoded by ffmpeg, the exact pictures expected.
ffmpeg -y -f lavfi -i "testsrc2=s=64x50:r=30,hue=H=t*20" -frames:v 6 \
  -c:v libx264 -qp 12 -profile:v baseline -pix_fmt yuv420p -bf 0 \
  -x264-params aud=1:keyint=3:scenecut=0 -f h264 share_64x50.h264
ffmpeg -y -i share_64x50.h264 -pix_fmt nv12 -f rawvideo share_64x50.nv12

# #388 review item 3: a presentation photo as the import makes it (ONE
# picture, 1 fps, libx264 stillimage, `presentation/convert.rs`), 202 wide:
# no whole number of macroblocks (13 = 208 coded columns) nor of rows (120:
# 128 coded rows); and its one picture decoded by ffmpeg, the exact NV12
# expected (`tests/mf_padded_photo.rs`: the software reader must hand over
# the visible 202x120, never the decoder's padding).
ffmpeg -y -f lavfi -i "testsrc2=s=202x120:r=1" -frames:v 1 -r 1 \
  -c:v libx264 -preset veryfast -crf 18 -pix_fmt yuv420p -tune stillimage \
  -an -sn -dn -f mp4 photo_202x120.mp4
ffmpeg -y -i photo_202x120.mp4 -pix_fmt nv12 -f rawvideo photo_202x120.nv12

echo "Regenerated silent_3s.flac ($(stat -c%s silent_3s.flac) bytes), black_3s.mp4 ($(stat -c%s black_3s.mp4) bytes), ramp_4096.flac ($(stat -c%s ramp_4096.flac) bytes), ramp_4608.flac ($(stat -c%s ramp_4608.flac) bytes)"
