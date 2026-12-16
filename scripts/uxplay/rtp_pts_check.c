/*
 * #364: proves, without an iPhone, that the PATCHED UxPlay renderers
 * (patches/0001-rtp-mode-phone-clock-pts.patch) forward H.264 and L16 whose
 * RTP timestamps RUN on the phone clock: UxPlay's own `video_renderer.c` and
 * `audio_renderer.c` are linked in, driven the way `uxplay.cpp`'s
 * `video_process` / `audio_process` drive them (one access unit / one audio
 * frame per call with its phone-clock time `ntp_time`, ns), and every RTP
 * packet the `-vrtp` / `-artp` pipelines send is read back from UDP.
 *
 *   rtp_pts_check <annex-b.h264> <video port> <audio port>
 *                 "<the -vrtp pipeline>" "<the -artp pipeline>"
 *
 * Passes (exit 0) when every video unit's packets carry EXACTLY
 * ntp_time * 90000 / 1e9 mod 2^32 (PTS = ntp_time: base_time 0 and
 * timestamp-offset 0), all distinct, and the sound's first packet carries
 * its frame's ntp_time * 44100 / 1e9 mod 2^32 with each next packet on by
 * the frames of the one before (a running 44.1 kHz phone clock) — except
 * across one frame never handed over, where it moves on by that frame too
 * (a lost frame is a gap SongPlayer fills, never time squeezed out). Unpatched
 * UxPlay sends one random stamp on every video packet and fails. The sound
 * goes through UxPlay's ALAC renderer (ct 2, uncompressed ALAC frames of 352
 * samples made here, so no encoder is needed): the mirror's AAC-ELD (ct 8)
 * runs the same pipeline after its own decoder, its sync switch set by the
 * same patch lines (no AAC-ELD encoder exists to make its frames here).
 *
 * Built and run by build-bundle.sh against the patched source tree; GPL-3.0
 * like the file it links (it is never shipped in the bundle).
 */
#include <gio/gio.h>
#include <gst/gst.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "lib/logger.h"
#include "renderers/audio_renderer.h"
#include "renderers/video_renderer.h"

#define FRAME_NS 40000000ULL               /* 25 fps: 3600 ticks of 90 kHz */
#define T0_NS 1765000000000000000ULL       /* a phone-clock time far into the day, 1e7 ns aligned */
#define ALAC_FRAME 352                      /* samples per frame (UxPlay's ALAC cookie) */
#define ALAC_FRAMES 40
#define ALAC_LOST 20                        /* this frame never comes: its gap must show in the RTP times */
#define MAX_UNITS 64
#define MAX_PACKETS 4096

/* UxPlay's logger API (lib/logger.h), kept here so the check links the two
 * renderers alone: every message at INFO or above is printed. */
struct logger_s {
    int level;
};

logger_t *logger_init(void) {
    logger_t *l = calloc(1, sizeof(logger_t));
    l->level = LOGGER_INFO;
    return l;
}

void logger_destroy(logger_t *logger) {
    free(logger);
}

void logger_set_level(logger_t *logger, int level) {
    logger->level = level;
}

int logger_get_level(logger_t *logger) {
    return logger->level;
}

void logger_set_callback(logger_t *logger, logger_callback_t callback, void *cls) {
    (void) logger;
    (void) callback;
    (void) cls;
}

void logger_log(logger_t *logger, int level, const char *fmt, ...) {
    if (level > logger->level) {
        return;
    }
    va_list ap;
    va_start(ap, fmt);
    printf("uxplay: ");
    vprintf(fmt, ap);
    printf("\n");
    va_end(ap);
    fflush(stdout);
}

typedef struct {
    unsigned char *data;
    int len;
    int nals;
} unit_t;

/* Split an Annex B stream into access units (one slice per picture: a VCL
 * NAL, type 1 or 5, ends its unit), every NAL re-written with a 4-byte start
 * code as UxPlay hands them over. */
static int split_units(const unsigned char *s, size_t n, unit_t *units) {
    size_t starts[1024];
    size_t heads[1024];
    int count = 0;
    for (size_t i = 0; i + 3 <= n && count < 1024; i++) {
        if (s[i] == 0 && s[i + 1] == 0 && s[i + 2] == 1) {
            starts[count] = (i > 0 && s[i - 1] == 0) ? i - 1 : i;
            heads[count] = i + 3;
            count++;
            i += 2;
        }
    }
    int nunits = 0;
    GByteArray *cur = g_byte_array_new();
    int nals = 0;
    for (int k = 0; k < count; k++) {
        size_t end = (k + 1 < count) ? starts[k + 1] : n;
        static const unsigned char sc[4] = {0, 0, 0, 1};
        g_byte_array_append(cur, sc, 4);
        g_byte_array_append(cur, s + heads[k], (guint) (end - heads[k]));
        nals++;
        int type = s[heads[k]] & 0x1f;
        if ((type == 1 || type == 5) && nunits < MAX_UNITS) {
            units[nunits].len = (int) cur->len;
            units[nunits].nals = nals;
            units[nunits].data = g_byte_array_free(cur, FALSE);
            nunits++;
            cur = g_byte_array_new();
            nals = 0;
        }
    }
    g_byte_array_free(cur, TRUE);
    return nunits;
}

/* Bind 127.0.0.1:port for the pipeline's packets. */
static GSocket *listen_udp(int port) {
    GError *err = NULL;
    GSocket *sock = g_socket_new(G_SOCKET_FAMILY_IPV4, G_SOCKET_TYPE_DATAGRAM, G_SOCKET_PROTOCOL_UDP, &err);
    if (!sock) {
        fprintf(stderr, "FAIL: socket: %s\n", err->message);
        exit(1);
    }
    GInetAddress *lo = g_inet_address_new_from_string("127.0.0.1");
    GSocketAddress *addr = g_inet_socket_address_new(lo, (guint16) port);
    if (!g_socket_bind(sock, addr, TRUE, &err)) {
        fprintf(stderr, "FAIL: bind 127.0.0.1:%d: %s\n", port, err->message);
        exit(1);
    }
    g_socket_set_timeout(sock, 2);
    return sock;
}

/* Every packet until 2 s pass with none: its RTP time and payload bytes. */
static int receive_all(GSocket *sock, guint32 *ts, int *payload) {
    int n = 0;
    char buf[65536];
    while (n < MAX_PACKETS) {
        gssize r = g_socket_receive(sock, buf, sizeof buf, NULL, NULL);
        if (r < 0) {
            break;
        }
        if (r < 12) {
            fprintf(stderr, "FAIL: a %d-byte datagram is no RTP\n", (int) r);
            exit(1);
        }
        const unsigned char *p = (const unsigned char *) buf;
        ts[n] = ((guint32) p[4] << 24) | ((guint32) p[5] << 16) | ((guint32) p[6] << 8) | p[7];
        payload[n] = (int) r - 12 - 4 * (p[0] & 0x0f);
        n++;
    }
    return n;
}

/* Bits, most significant first. */
typedef struct {
    unsigned char *buf;
    size_t bit;
} bits_t;

static void put_bits(bits_t *w, guint32 value, int n) {
    for (int i = n - 1; i >= 0; i--) {
        if ((value >> i) & 1) {
            w->buf[w->bit / 8] |= (unsigned char) (0x80 >> (w->bit % 8));
        }
        w->bit++;
    }
}

/* One uncompressed ALAC frame (a channel pair, its sample count given, the
 * escape flag set; then the END element), `frame`'s 352 samples a ramp. */
static int alac_frame(unsigned char *out, int frame) {
    bits_t w = {out, 0};
    memset(out, 0, 8 + ALAC_FRAME * 4);
    put_bits(&w, 1, 3);   /* ID_CPE */
    put_bits(&w, 0, 4);   /* element instance */
    put_bits(&w, 0, 12);  /* unused */
    put_bits(&w, 1, 1);   /* the sample count follows */
    put_bits(&w, 0, 2);   /* no extra bits */
    put_bits(&w, 1, 1);   /* not compressed */
    put_bits(&w, ALAC_FRAME, 32);
    for (int i = 0; i < ALAC_FRAME; i++) {
        guint32 v = (guint32) (guint16) (gint16) ((frame * ALAC_FRAME + i) % 2000 - 1000);
        put_bits(&w, v, 16);
        put_bits(&w, v, 16);
    }
    put_bits(&w, 7, 3);   /* ID_END */
    return (int) ((w.bit + 7) / 8);
}

int main(int argc, char **argv) {
    if (argc != 6) {
        fprintf(stderr, "usage: %s <h264> <video port> <audio port> \"<-vrtp>\" \"<-artp>\"\n", argv[0]);
        return 2;
    }
    gst_init(NULL, NULL);
    gchar *raw = NULL;
    gsize raw_len = 0;
    GError *err = NULL;
    if (!g_file_get_contents(argv[1], &raw, &raw_len, &err)) {
        fprintf(stderr, "FAIL: cannot read %s: %s\n", argv[1], err->message);
        return 1;
    }
    static unit_t units[MAX_UNITS];
    int nunits = split_units((const unsigned char *) raw, raw_len, units);
    if (nunits < 2) {
        fprintf(stderr, "FAIL: %s holds %d access units, need at least 2\n", argv[1], nunits);
        return 1;
    }
    GSocket *vsock = listen_udp(atoi(argv[2]));
    GSocket *asock = listen_udp(atoi(argv[3]));

    logger_t *logger = logger_init();

    /* uxplay.cpp's defaults: h264parse, audio_sync = false, video_sync = true */
    bool audio_sync = false, video_sync = true;
    audio_renderer_init(logger, "autoaudiosink", &audio_sync, &video_sync, argv[5]);
    videoflip_t flip[2] = {NONE, NONE};
    video_renderer_init(logger, "rtp-pts-check", flip, "h264parse", argv[4], "decodebin", "videoconvert",
                        "autovideosink", "", false, video_sync, false, false, 3, NULL);
    video_renderer_start();
    video_geometry_t geo = {64, 64, 0, 0, 64, 64};
    if (video_renderer_choose_codec_and_size(false, false, &geo) != 0) {
        fprintf(stderr, "FAIL: the h264 renderer did not start\n");
        return 1;
    }
    unsigned char ct = 2;
    audio_renderer_start(&ct);

    static guint32 want[MAX_UNITS];
    for (int u = 0; u < nunits; u++) {
        uint64_t ntp = T0_NS + (uint64_t) u * FRAME_NS;
        want[u] = (guint32) ((ntp / 100000ULL) * 9ULL);
        int len = units[u].len;
        int nals = units[u].nals;
        uint64_t mismatch = video_renderer_render_buffer(units[u].data, &len, &nals, &ntp);
        if (mismatch) {
            fprintf(stderr, "FAIL: unit %d refused, pts mismatch %llu ns\n", u, (unsigned long long) mismatch);
            return 1;
        }
    }
    static unsigned char frame[8 + ALAC_FRAME * 4];
    for (int f = 0; f < ALAC_FRAMES; f++) {
        if (f == ALAC_LOST) {
            continue;
        }
        /* the frame's phone-clock time, ns (352 samples of 44.1 kHz each) */
        uint64_t ntp = T0_NS + (uint64_t) f * ALAC_FRAME * 1000000000ULL / 44100ULL;
        int len = alac_frame(frame, f);
        unsigned short seq = (unsigned short) f;
        audio_renderer_render_buffer(frame, &len, &seq, &ntp);
    }

    static guint32 vts[MAX_PACKETS], ats[MAX_PACKETS];
    static int vlen[MAX_PACKETS], alen[MAX_PACKETS];
    int nv = receive_all(vsock, vts, vlen);
    int na = receive_all(asock, ats, alen);
    video_renderer_stop();
    video_renderer_destroy();
    audio_renderer_stop();
    audio_renderer_destroy();

    printf("video: units %d, packets %d\n", nunits, nv);
    int distinct = 0;
    int unit = -1;
    for (int k = 0; k < nv; k++) {
        if (k == 0 || vts[k] != vts[k - 1]) {
            distinct++;
            unit++;
            if (unit >= nunits || vts[k] != want[unit]) {
                fprintf(stderr, "FAIL: video packet %d carries RTP time %u, unit %d's phone-clock time is %u\n", k,
                        vts[k], unit, unit < nunits ? want[unit] : 0);
                return 1;
            }
        }
    }
    printf("video: distinct RTP times %d (first %u, last %u)\n", distinct, nv ? vts[0] : 0, nv ? vts[nv - 1] : 0);
    if (distinct != nunits) {
        fprintf(stderr, "FAIL: %d video units went out under %d distinct RTP times\n", nunits, distinct);
        return 1;
    }

    printf("audio: frames %d, packets %d\n", ALAC_FRAMES, na);
    if (na < 2) {
        fprintf(stderr, "FAIL: the sound sent %d packets\n", na);
        return 1;
    }
    guint32 first = (guint32) ((T0_NS / 10000000ULL) * 441ULL);
    gint32 off = (gint32) (ats[0] - first);
    if (off < -1 || off > 1) {
        fprintf(stderr, "FAIL: the first sound packet carries RTP time %u, its phone-clock time is %u\n", ats[0],
                first);
        return 1;
    }
    long long samples = 0;
    int gaps = 0;
    for (int k = 1; k < na; k++) {
        gint32 step = (gint32) (ats[k] - ats[k - 1]);
        int had = alen[k - 1] / 4;
        samples += had;
        if (step >= had + ALAC_FRAME - 1 && step <= had + ALAC_FRAME + 1) {
            gaps++;
            continue;
        }
        if (step < had - 1 || step > had + 1) {
            fprintf(stderr, "FAIL: sound packet %d's RTP time moved %d, the packet before held %d frames\n", k,
                    step, had);
            return 1;
        }
    }
    samples += alen[na - 1] / 4;
    printf("audio: first RTP time %u (phone clock %u), %lld frames over %d packets, %d gap\n", ats[0], first, samples,
           na, gaps);
    if (samples != (long long) (ALAC_FRAMES - 1) * ALAC_FRAME || gaps != 1) {
        fprintf(stderr, "FAIL: the sound sent %lld frames with %d gaps, %d went in around 1 lost frame\n", samples,
                gaps, (ALAC_FRAMES - 1) * ALAC_FRAME);
        return 1;
    }
    printf("PASS: both streams' RTP times run on the phone clock (90 kHz / 44.1 kHz)\n");
    return 0;
}
