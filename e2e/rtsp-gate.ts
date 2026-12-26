// #364: the verdict on a test cast from an Android phone's stand-in
// (ffmpeg), pure (rtsp-gate.spec.ts). `share.rtsp` on GET /api/v1/program
// counts over the server's life, so a cast is judged by the difference.

export type RtspFigures = {
  enabled: boolean;
  address?: string | null;
  reason?: string | null;
  units: number;
  broken_units: number;
  audio_packets: number;
  bad_packets: number;
  filled_frames: number;
  stale_frames: number;
  relays: number;
  sound_moves: number;
};

export const CAST_S = 8;
export const CAST_FPS = 30;
/** Opus packets of 20 ms. */
const SOUND_PER_S = 50;

/** ffmpeg as the phone: a small moving picture and a tone, H.264 and Opus. */
export function castArgs(address: string): string[] {
  return [
    ...["-hide_banner", "-loglevel", "error"],
    ...["-re", "-f", "lavfi", "-i", `testsrc2=size=640x360:rate=${CAST_FPS}`],
    ...["-re", "-f", "lavfi", "-i", "sine=440:sample_rate=48000"],
    ...["-t", String(CAST_S), "-threads", "2"],
    ...["-c:v", "libx264", "-preset", "ultrafast", "-tune", "zerolatency", "-g", "30", "-pix_fmt", "yuv420p"],
    ...["-c:a", "libopus", "-ac", "2"],
    ...["-f", "rtsp", "-rtsp_transport", "tcp", address],
  ];
}

/** ffmpeg's own words, without the address: it carries the PIN. */
export function withoutAddress(text: string, address: string): string {
  return text.split(address).join("<address>").replace(/rtsp:\/\/\S+/g, "<address>");
}

/** Why phones cannot come in (empty = they can, or are switched off). */
export function doorFailures(r: RtspFigures | null | undefined): string[] {
  if (!r) return ["GET /api/v1/program has no share.rtsp (a server before #364)"];
  if (!r.enabled || r.address) return [];
  return [`Android phones are switched on but not let in: ${r.reason ?? "no reason given"}`];
}

/** Why the cast between two readings is not whole (empty = passes). */
export function castFailures(before: RtspFigures, after: RtspFigures): string[] {
  const more = (k: "units" | "audio_packets") => after[k] - before[k];
  const out: string[] = [];
  // the last picture is whole only with the next one's first packet
  const pictures = CAST_S * CAST_FPS - 1;
  if (more("units") < pictures) out.push(`${more("units")} pictures of ${pictures}`);
  const sound = CAST_S * SOUND_PER_S;
  if (more("audio_packets") < sound) out.push(`${more("audio_packets")} sound packets of ${sound}`);
  for (const k of ["broken_units", "bad_packets", "filled_frames", "stale_frames", "relays", "sound_moves"] as const) {
    if (after[k] !== before[k]) out.push(`${k} +${after[k] - before[k]}`);
  }
  return out;
}
