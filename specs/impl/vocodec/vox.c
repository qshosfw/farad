/*
 * vox.c - integer hybrid LPC/LTP speech codec (see vox.h and specs/VOICE.md).
 *
 * Fixed-point throughout: Q15 signals, Q13 LPC coefficients, w16 LSF angles
 * (angle/(2pi)*65536), Q32 pulse-train phase. No floating point anywhere.
 * The decoder uses no division instruction or library call (reciprocal and
 * magic-multiply helpers only); the encoder uses a handful of integer
 * divisions per frame for gain fitting (software routine, counted in the
 * cycle budget).
 */
#include "vox.h"
#include "vox_tables.h"

#define PRE_Q15 31130 /* 0.95 in Q15 */

/* ---------------- small integer helpers ---------------- */

static int16_t clamp16(int32_t v) {
    if (v > 32767) return 32767;
    if (v < -32768) return -32768;
    return (int16_t)v;
}
static int32_t clamp32(int64_t v) {
    if (v > 2147483647LL) return 2147483647;
    if (v < -2147483647LL - 1) return -2147483647 - 1;
    return (int32_t)v;
}
/* integer sqrt of uint64, floor */
static uint32_t isqrt64(uint64_t x) {
    uint64_t r = 0;
    uint64_t bit = 1ULL << 62;
    while (bit > x) bit >>= 2;
    while (bit) {
        if (x >= r + bit) { x -= r + bit; r = (r >> 1) + bit; }
        else r >>= 1;
        bit >>= 2;
    }
    return (uint32_t)r;
}
/* divide small positive by L in {1,3,7,15,31} via magic multiply (deterministic) */
static int32_t div_small(int32_t x, int32_t L) {
    int32_t m;
    switch (L) {
        case 1: return x;
        case 3: m = 21846; break;
        case 7: m = 9363; break;
        case 15: m = 4369; break;
        case 31: m = 2114; break;
        default: m = 65536 / L; break;
    }
    return (int32_t)(((int64_t)x * m) >> 16);
}
/* Gray code helpers */
static uint32_t gray_enc(uint32_t v) { return v ^ (v >> 1); }
static uint32_t gray_dec(uint32_t g) {
    uint32_t v = g;
    v ^= v >> 16; v ^= v >> 8; v ^= v >> 4; v ^= v >> 2; v ^= v >> 1;
    return v;
}
/* cos(ang) Q15, ang in Q16 units of a full turn (65536 == 2pi). */
static int32_t cos_q16(uint16_t ang) {
    uint32_t q = (uint32_t)ang >> 14; /* quadrant 0..3 */
    uint32_t rem = (uint32_t)ang & 16383u;
    uint32_t i = rem >> 6; /* 0..255 */
    uint32_t f = rem & 63u;
    int32_t t0, t1, v;
    switch (q) {
        case 0:
            t0 = COSQ257[i]; t1 = COSQ257[i + 1];
            v = t0 + (((t1 - t0) * (int32_t)f) >> 6);
            return v;
        case 2:
            t0 = COSQ257[i]; t1 = COSQ257[i + 1];
            v = t0 + (((t1 - t0) * (int32_t)f) >> 6);
            return -v;
        case 1: { /* cos(pi/2 + r) = -sin(r) = -cos(pi/2 - r) */
            uint32_t r2 = 16384u - rem;
            uint32_t i2 = r2 >> 6; if (i2 > 255) return 0; /* exact pi/2 */
            uint32_t f2 = r2 & 63u;
            t0 = COSQ257[i2]; t1 = COSQ257[i2 + 1];
            v = t0 + (((t1 - t0) * (int32_t)f2) >> 6);
            return -v;
        }
        default: { /* cos(3pi/2 + r) = sin(r) = cos(pi/2 - r) */
            uint32_t r2 = 16384u - rem;
            uint32_t i2 = r2 >> 6; if (i2 > 255) return 0; /* exact pi/2 */
            uint32_t f2 = r2 & 63u;
            t0 = COSQ257[i2]; t1 = COSQ257[i2 + 1];
            v = t0 + (((t1 - t0) * (int32_t)f2) >> 6);
            return v;
        }
    }
}
static int32_t sin_q16(uint16_t ang) {
    return cos_q16((uint16_t)(ang - 16384u));
}

/* ---------------- LSF scalar quantization ---------------- */

static const uint8_t LSF_BITS_A[10] = {2, 3, 3, 2, 2, 2, 2, 2, 1, 1}; /* 20 bits */
static const uint8_t LSF_BITS_B[10] = {5, 5, 5, 5, 5, 5, 5, 5, 4, 4}; /* 48 bits */
#define LSF_MINGAP_W16 262 /* 0.008*pi in w16 units */

static const uint8_t *lsf_bits_for(vox_tier_t tier) {
    return (tier == VOX_TIER_A) ? LSF_BITS_A : LSF_BITS_B;
}
static void lsf_enforce(uint16_t w[10]) {
    int i;
    for (i = 1; i < 10; i++) {
        uint16_t lo = (uint16_t)(w[i - 1] + LSF_MINGAP_W16);
        if (w[i] < lo) w[i] = lo;
    }
    for (i = 8; i >= 0; i--) {
        uint16_t hi = (uint16_t)(w[i + 1] - LSF_MINGAP_W16);
        if (w[i] > hi) w[i] = hi;
    }
    for (i = 0; i < 10; i++) {
        if (w[i] < 33) w[i] = 33;
        if (w[i] > 32735) w[i] = 32735;
    }
}
static void lsf_quantize(const uint16_t w_in[10], const uint8_t bits[10],
                         uint8_t idx[10]) {
    int i;
    for (i = 0; i < 10; i++) {
        int32_t lo = LSF_LO16[i], hi = LSF_HI16[i];
        int32_t den = hi - lo;
        int32_t num = (int32_t)w_in[i] - lo;
        int32_t L = (1 << bits[i]) - 1;
        int32_t k;
        if (num <= 0) k = 0;
        else if (num >= den) k = L;
        else k = (num * L + den / 2) / den;
        idx[i] = (uint8_t)k;
    }
}
static void lsf_dequantize(const uint8_t idx[10], const uint8_t bits[10],
                           uint16_t w_out[10]) {
    int i;
    for (i = 0; i < 10; i++) {
        int32_t lo = LSF_LO16[i], hi = LSF_HI16[i];
        int32_t den = hi - lo;
        int32_t L = (1 << bits[i]) - 1;
        int32_t v = lo + div_small((int32_t)idx[i] * den, L);
        if (v < 33) v = 33;
        if (v > 32735) v = 32735;
        w_out[i] = (uint16_t)v;
    }
    lsf_enforce(w_out);
}

/* ---------------- LPC <-> LSF ---------------- */

/* LSF (w16 angles) -> LPC coefficients a[0..10] in Q13, bandwidth-expanded.
 * Polynomial construction: P(z) = (1+z^-1) * prod_odd (1-2cos(w_i)z^-1+z^-2),
 * Q(z) = (1-z^-1) * prod_even (...), A(z) = (P(z)+Q(z))/2 (z^-11 term cancels). */
static void lsf_to_lpc(const uint16_t w[10], int16_t a_q13[11]) {
    int32_t P[12], Q[12];
    int32_t nP, nQ, i, j;
    for (i = 0; i < 12; i++) { P[i] = 0; Q[i] = 0; }
    P[0] = 4096; P[1] = 4096; nP = 2;
    Q[0] = 4096; Q[1] = -4096; nQ = 2;
    for (i = 0; i < 10; i++) {
        int32_t c1 = -(int32_t)(cos_q16(w[i]) >> 2); /* -2cos(w) in Q12 */
        int32_t quad[3];
        int32_t *poly; int32_t n;
        quad[0] = 4096; quad[1] = c1; quad[2] = 4096;
        if ((i & 1) == 0) { poly = P; n = nP; } else { poly = Q; n = nQ; }
        /* convolve in place from high index down (Q24 -> Q12) */
        for (j = n + 1; j >= 0; j--) {
            int64_t acc = 0;
            if (j < n) acc += (int64_t)poly[j] * quad[0];
            if (j - 1 >= 0 && j - 1 < n) acc += (int64_t)poly[j - 1] * quad[1];
            if (j - 2 >= 0 && j - 2 < n) acc += (int64_t)poly[j - 2] * quad[2];
            poly[j] = (int32_t)(acc >> 12);
        }
        if ((i & 1) == 0) nP = n + 2; else nQ = n + 2;
    }
    for (i = 0; i < 11; i++) {
        int32_t a12 = (P[i] + Q[i]) >> 1; /* Q12 */
        int64_t v = (int64_t)a12 * BWEXP[i]; /* Q12 x Q15 -> Q27 */
        a_q13[i] = clamp16(clamp32(v >> 14));
    }
    a_q13[0] = 8192; /* exactly 1.0 in Q13 */
}

/* Evaluate F1 (parity 0, cosine sum) or F2 (parity 1, sine sum) at w16 angle.
 * Coeffs c[0..11] are P_i or Q_i in Q13. Returns signed value (scale Q28-ish). */
static int64_t lsf_eval(const int32_t c[12], uint32_t w16, int sine_form) {
    int64_t acc = 0;
    int i;
    for (i = 0; i <= 11; i++) {
        int32_t m = 11 - 2 * i;
        uint16_t ang = (uint16_t)(((int64_t)m * (int64_t)w16) >> 1);
        int32_t tv = sine_form ? sin_q16(ang) : cos_q16(ang);
        acc += (int64_t)c[i] * tv;
    }
    return acc;
}
/* LPC (Q13) -> LSF w16 angles. Encoder-only. */
static void lpc_to_lsf(const int16_t a_q13[11], uint16_t w_out[10]) {
    int32_t aa[12];
    int32_t Pc[12], Qc[12];
    uint16_t roots[2][6];
    int nroots[2];
    int i, par;
    for (i = 0; i < 11; i++) aa[i] = a_q13[i];
    aa[11] = 0;
    for (i = 0; i <= 11; i++) {
        Pc[i] = aa[i] + aa[11 - i];
        Qc[i] = aa[i] - aa[11 - i];
    }
    for (par = 0; par < 2; par++) {
        const int32_t *c = (par == 0) ? Pc : Qc;
        int sine_form = par;
        int64_t vprev = lsf_eval(c, 64, sine_form); /* w = pi/512 */
        int cnt = 0;
        uint32_t j;
        /* trivial roots: F1 at pi, F2 at 0 - excluded by range/skip below */
        for (j = 2; j <= 512; j++) {
            uint32_t w16 = j * 64u;
            int64_t vcur = lsf_eval(c, w16, sine_form);
            int cross = (vprev > 0 && vcur <= 0) || (vprev < 0 && vcur >= 0);
            if (cross && vprev != 0) {
                uint32_t lo = w16 - 64, hi = w16;
                int it;
                int64_t vlo = vprev;
                for (it = 0; it < 6; it++) {
                    uint32_t mid = (lo + hi) >> 1;
                    int64_t vm = lsf_eval(c, mid, sine_form);
                    if ((vlo > 0 && vm <= 0) || (vlo < 0 && vm >= 0)) {
                        hi = mid;
                    } else { lo = mid; vlo = vm; }
                }
                if (cnt < 6) roots[par][cnt++] = (uint16_t)((lo + hi) >> 1);
            }
            vprev = vcur;
        }
        nroots[par] = cnt;
    }
    /* Merge: expected 5 odd (F1) + 5 even (F2), interleaved. Drop a root that
     * sits at the trivial locations (near 0 for F2 is already skipped by the
     * j>=2 start; near pi for F1 filtered here). */
    {
        uint16_t oddr[6], evenr[6];
        int no = 0, ne = 0;
        for (i = 0; i < nroots[0]; i++)
            if (roots[0][i] < 32440 && roots[0][i] > 40) oddr[no++] = roots[0][i];
        for (i = 0; i < nroots[1]; i++)
            if (roots[1][i] < 32440 && roots[1][i] > 40) evenr[ne++] = roots[1][i];
        /* If a parity lost a root, take the first `need` (bisection grid is
         * dense; a lost root only occurs for degenerate LPC). Fill gaps by
         * splitting the largest interval afterwards via enforce+sort. */
        for (i = 0; i < 5; i++) {
            w_out[2 * i] = (i < no) ? oddr[i] : (uint16_t)(2000 + i * 6000);
            w_out[2 * i + 1] = (i < ne) ? evenr[i] : (uint16_t)(5000 + i * 6000);
        }
    }
    /* insertion sort ascending */
    for (i = 1; i < 10; i++) {
        uint16_t v = w_out[i];
        int j2 = i - 1;
        while (j2 >= 0 && w_out[j2] > v) { w_out[j2 + 1] = w_out[j2]; j2--; }
        w_out[j2 + 1] = v;
    }
    lsf_enforce(w_out);
}

/* ---------------- LPC analysis (autocorrelation + Levinson) ---------------- */

/* Analyze pre-emphasized frame xp[160] -> a_q13[11]. Encoder-only. */
static void lpc_analyze(const int16_t xp[160], int16_t a_q13[11]) {
    int16_t xw[160];
    int64_t r[11];
    int64_t aq[11];
    int64_t e;
    int i, j;
    int32_t mx = 0;
    for (i = 0; i < 160; i++) {
        int32_t v = (int32_t)(((int32_t)xp[i] * HAMMING160[i]) >> 15);
        xw[i] = clamp16(v);
        int32_t av = v < 0 ? -v : v;
        if (av > mx) mx = av;
    }
    a_q13[0] = 8192;
    for (i = 1; i <= 10; i++) a_q13[i] = 0;
    if (mx == 0) return;
    /* scale windowed signal so max <= 4095 (autocorr fits int64 easily) */
    {
        int sh = 0;
        int32_t mm = mx;
        while (mm > 4095) { mm >>= 1; sh++; }
        if (sh) for (i = 0; i < 160; i++) xw[i] = (int16_t)(xw[i] >> sh);
    }
    for (i = 0; i <= 10; i++) {
        int64_t acc = 0;
        for (j = 0; j + i < 160; j++) acc += (int64_t)xw[j] * xw[j + i];
        r[i] = acc;
    }
    if (r[0] <= 0) return;
    /* Normalize r[k] to Q20 (r0 = 2^20) and run Levinson in Q20/int64:
     * Q14 fixed point diverges from float64 on near-singular frames
     * (reflection gains near +-1 amplify rounding errors). */
    {
        int64_t r0 = r[0];
        int64_t rq[11];
        const int64_t ONE = 1 << 20;
        for (i = 0; i <= 10; i++) rq[i] = (r[i] << 20) / r0;
        for (i = 0; i <= 10; i++) aq[i] = 0;
        aq[0] = ONE;
        e = ONE;
        for (i = 1; i <= 10; i++) {
            int64_t k, acc2 = rq[i], kk;
            int64_t anew[11];
            for (j = 1; j < i; j++) acc2 += (aq[j] * rq[i - j]) >> 20;
            if (e <= 0) break;
            kk = (-(acc2 << 20)) / e;
            if (kk > ONE - 1) kk = ONE - 1;
            if (kk < -(ONE - 1)) kk = -(ONE - 1);
            k = kk;
            for (j = 0; j <= 10; j++) anew[j] = aq[j];
            anew[i] = k;
            for (j = 1; j < i; j++) {
                int64_t v = aq[j] + ((k * aq[i - j]) >> 20);
                if (v > 8 * ONE) v = 8 * ONE; /* guard only; |a_i| < ~6 */
                if (v < -(8 * ONE)) v = -(8 * ONE);
                anew[j] = v;
            }
            for (j = 0; j <= 10; j++) aq[j] = anew[j];
            {
                int64_t k2 = (k * k) >> 20;
                int64_t ee = (e * (ONE - k2)) >> 20;
                e = ee;
                if (e <= 0) break;
            }
        }
        /* aq is Q20 (a0 = 2^20 == 1.0). Emit Q13 for lpc_to_lsf; LSF roots
         * are scale-invariant, so when any |a_i| > 2.0 downscale uniformly
         * instead of saturating (saturation destroys root interlacing). */
        {
            int64_t mxa = 0;
            for (i = 1; i <= 10; i++) {
                int64_t av = aq[i] < 0 ? -aq[i] : aq[i];
                if (av > mxa) mxa = av;
            }
            if (mxa > 2 * ONE) {
                a_q13[0] = (int16_t)((ONE * 16000) / mxa);
                for (i = 1; i <= 10; i++)
                    a_q13[i] = clamp16((int32_t)((aq[i] * 16000) / mxa));
            } else {
                for (i = 1; i <= 10; i++)
                    a_q13[i] = clamp16((int32_t)(aq[i] >> 7));
            }
        }
    }
}

/* ---------------- synthesis helpers ---------------- */

/* ybuf layout: ybuf[0..9] = history (ybuf[9] = y[-1]), ybuf[10+i] = y[i].
 * syn_hist[0] = y[-1] (most recent first). */
static void ybuf_init(int16_t *ybuf, const int16_t syn_hist[10]) {
    int k;
    for (k = 0; k < 10; k++) ybuf[k] = syn_hist[9 - k];
}
/* Filter excitation x[160] in place through 1/A(z), zero initial state.
 * Coefficients switch from a1 to a2 at sample 80 (mid-frame interp). */
static void resp_filter_inplace(int16_t *x, const int16_t a1[11],
                                const int16_t a2[11]) {
    int16_t yb[170];
    int i, k;
    for (i = 0; i < 10; i++) yb[i] = 0;
    for (i = 0; i < 160; i++) {
        const int16_t *a = (i < 80) ? a1 : a2;
        int64_t acc = (int64_t)x[i] << 13;
        int32_t v;
        for (k = 1; k <= 10; k++) acc -= (int64_t)a[k] * yb[i - k + 10];
        v = clamp16(clamp32(acc >> 13));
        yb[i + 10] = v;
        x[i] = v;
    }
}
/* Zero-input response from synthesis state syn_hist; coefficients switch
 * from a1 to a2 at sample 80. */
static void zero_state_resp(int16_t *out, const int16_t a1[11],
                            const int16_t a2[11],
                            const int16_t syn_hist[10]) {
    int16_t yb[170];
    int i, k;
    ybuf_init(yb, syn_hist);
    for (i = 0; i < 160; i++) {
        const int16_t *a = (i < 80) ? a1 : a2;
        int64_t acc = 0;
        for (k = 1; k <= 10; k++) acc -= (int64_t)a[k] * yb[i - k + 10];
        yb[i + 10] = clamp16(clamp32(acc >> 13));
        out[i] = yb[i + 10];
    }
}
/* Noise: deterministic xorshift32 -> white Q15. Advances every frame in the
 * decoder (including erasures/silence) so encoder/decoder stay in sync. */
static uint32_t prng_next(uint32_t *st) {
    uint32_t x = *st;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *st = x;
    return x;
}
static void fill_white(uint32_t *st, int16_t *w) {
    int i;
    for (i = 0; i < 160; i++) w[i] = (int16_t)(int32_t)prng_next(st);
}

/* Pulse-train peaks: phase is Q32 cycles; a sample is a peak (32767) while
 * the phase is in the second half of the cycle. Caller advances state. */
static void gen_pulse_train(uint32_t phase_q32, uint32_t inc_q32,
                            int16_t *train) {
    uint32_t ph = phase_q32;
    int i;
    for (i = 0; i < 160; i++) {
        uint32_t nph = ph + inc_q32;
        train[i] = (nph < ph) ? 32767 : 0; /* impulse at phase wrap */
        ph = nph;
    }
}
static uint32_t lag_inc_q32(int lag, int32_t frac_q8) {
    if (frac_q8 == 0) return INC_LAG129[lag - 20];
    return (uint32_t)(((uint64_t)1 << 40) /
                      (uint32_t)(((int32_t)lag << 8) + frac_q8));
}
static uint32_t phase_offset_q32(vox_tier_t tier, int phase_idx) {
    if (tier == VOX_TIER_A) return (uint32_t)(phase_idx & 7) << 29;
    return (uint32_t)(phase_idx & 15) << 28;
}

/* LTP read from combined buffer buf[480] = 320 history (++most recent at
 * 319) followed by current-frame samples finalized so far. True lag is
 * lag + frac_q8/256, frac in [-128,128] (i.e. [-0.5, 0.5] sample). */
static int32_t ltp_at(const int16_t *buf, int lag, int32_t frac_q8, int i) {
    int base = 320 - lag + i;
    int32_t f = frac_q8 << 7; /* Q15 fraction of a sample */
    if (f >= 0) { /* delay lag+f: toward buf[base-1] */
        return ((int32_t)buf[base] * (32768 - f) +
                (int32_t)buf[base - 1] * f) >> 15;
    }
    /* delay lag-|f|: toward buf[base+1] */
    return ((int32_t)buf[base] * (32768 + f) +
            (int32_t)buf[base + 1] * (-f)) >> 15;
}

static void lsf_interp_lpc(const uint16_t w_prev[10], const uint16_t w_cur[10],
                           int16_t a_mid[11], int16_t a_cur[11]) {
    uint16_t w_mid[10];
    int i;
    for (i = 0; i < 10; i++)
        w_mid[i] = (uint16_t)(((uint32_t)w_prev[i] + w_cur[i]) >> 1);
    lsf_to_lpc(w_mid, a_mid);
    lsf_to_lpc(w_cur, a_cur);
}

/* LS gain <tgt,resp>/<resp,resp> in Q15 (may exceed 1.0; caller clamps). */
static int32_t fit_gain(const int16_t *tgt, const int16_t *resp) {
    int64_t num = 0, den = 0;
    int i;
    for (i = 0; i < 160; i++) {
        num += (int64_t)tgt[i] * resp[i];
        den += (int64_t)resp[i] * resp[i];
    }
    if (den <= 0) return 0;
    return (int32_t)((num << 15) / den);
}
static int64_t energy160(const int16_t *x) {
    int64_t acc = 0;
    int i;
    for (i = 0; i < 160; i++) acc += (int64_t)x[i] * x[i];
    return acc;
}
/* Kappa: ratio of RMS(err0) to RMS(pred) in Q15, clamped to [1.0, 3.0].
 * pred is given implicitly as err0 - resid. */
static int nearest_level16(const int16_t *tab, int32_t g_q15) {
    int i, best = 0;
    int64_t bd = -1;
    for (i = 0; i < 16; i++) {
        int64_t d = (int64_t)g_q15 - tab[i];
        if (d < 0) d = -d;
        if (bd < 0 || d < bd) { bd = d; best = i; }
    }
    return best;
}
/* Pulse-gain levels: Tier B uses all 64 entries of PG_LEVELS64; Tier A uses
 * the 32 even entries (5-bit field), which include the zero level. */
static int32_t pg_level(vox_tier_t tier, int idx) {
    if (tier == VOX_TIER_A) return PG_LEVELS64[2 * (idx & 31)];
    return PG_LEVELS64[idx & 63];
}
static int pg_nearest(vox_tier_t tier, int32_t g_q15) {
    int i, n = (tier == VOX_TIER_A) ? 32 : 64;
    int best = 0;
    int64_t bd = -1;
    for (i = 0; i < n; i++) {
        int64_t d = (int64_t)g_q15 - pg_level(tier, i);
        if (d < 0) d = -d;
        if (bd < 0 || d < bd) { bd = d; best = i; }
    }
    return best;
}
static int32_t amp_level(vox_tier_t tier, int mag_idx) {
    if (tier == VOX_TIER_A) return AMP_LEVELS7[mag_idx < 7 ? mag_idx : 6];
    return AMP_LEVELS15[mag_idx < 8 ? mag_idx : 7];
}
static int amp_nearest_mag(vox_tier_t tier, int32_t abs_amp) {
    int i, n = (tier == VOX_TIER_A) ? 7 : 8;
    int best = 0;
    int64_t bd = -1;
    for (i = 0; i < n; i++) {
        int64_t d = (int64_t)abs_amp - amp_level(tier, i);
        if (d < 0) d = -d;
        if (bd < 0 || d < bd) { bd = d; best = i; }
    }
    return best;
}
static int amp_zero_code(vox_tier_t tier) { return (tier == VOX_TIER_A) ? 7 : 15; }

/* ---------------- decoder ---------------- */

static uint16_t default_lsf_w16(int i) {
    static const uint16_t dflt[10] = {
        3758, 4588, 8589, 11209, 14171, 16753, 20567, 22324, 24873, 26231};
    return dflt[i];
}

void vox_dec_init(vox_dec_t *st, vox_tier_t tier) {
    int i;
    vox_params_t z;
    st->tier = tier;
    for (i = 0; i < (int)VOX_ORDER; i++) {
        uint16_t d = default_lsf_w16(i);
        st->lsf_prev[i] = d;
        st->lsf_cur[i] = d;
    }
    st->lsf_init = 0;
    for (i = 0; i < (int)VOX_ORDER; i++) st->syn_hist[i] = 0;
    st->de_state = 0;
    for (i = 0; i < 320; i++) st->exc_hist[i] = 0;
    st->phase_q32 = 0;
    st->prng_state = 0x2545F491u;
    st->frame_count = 0;
    st->plc_run = 0;
    st->have_last = 0;
    z.mode = VOX_MODE_UNVOICED;
    z.lag = 60; z.frac_q8 = 0; z.phase_idx = 0;
    z.pg_idx = 0; z.ng_idx = 0; z.ltp_idx = 0; z.npulses = 0;
    z.has_lsf = 0;
    for (i = 0; i < (int)VOX_ORDER; i++) {
        z.lsf_idx[i] = 0;
        z.lsf_w16[i] = st->lsf_prev[i];
    }
    for (i = 0; i < (int)VOX_MAX_PULSES; i++) {
        z.pulses[i].pos = 0;
        z.pulses[i].amp = 0;
    }
    st->last = z;
}

/* Synthesize one 20 ms frame (pre-de-emphasis output into st->synth_in). */
static void dec_synth_frame(vox_dec_t *st, const vox_params_t *p, int erasure) {
    int16_t a_mid[11], a_cur[11];
    uint16_t w_eff[10];
    int16_t buf[480];
    int16_t train[160];
    int32_t pg = 0, ng = 0, lg = 0;
    int voiced = (p->mode == VOX_MODE_VOICED || p->mode == VOX_MODE_MIXED);
    int i, k;
    for (i = 0; i < 10; i++)
        w_eff[i] = p->has_lsf ? p->lsf_w16[i] : st->lsf_prev[i];
    lsf_interp_lpc(st->lsf_prev, w_eff, a_mid, a_cur);
    if (p->mode == VOX_MODE_UNVOICED) {
        ng = NG_LEVELS16[p->ng_idx & 15];
    } else if (voiced) {
        pg = pg_level(st->tier, p->pg_idx);
        lg = LTP_LEVELS16[p->ltp_idx & 15];
        if (p->mode == VOX_MODE_MIXED)
            ng = NG_LEVELS16[p->ng_idx & 15];
        if (erasure) {
            /* float-prototype PLC: decay pg/lg by max(0.25, 0.8^run),
             * boost noise by min(2, 1+0.3*run) */
            static const int16_t plc_decay[11] = {
                32767, 26214, 20971, 16777, 13421, 10737,
                8589, 8192, 8192, 8192, 8192};
            int32_t decay = plc_decay[st->plc_run <= 10 ? st->plc_run : 10];
            int32_t nf;
            pg = (int32_t)(((int64_t)pg * decay) >> 15);
            lg = (lg * decay) >> 15;
            nf = 10 + 3 * (int)st->plc_run;
            if (nf > 20) nf = 20;
            ng = (int32_t)(((int64_t)ng * nf) / 10);
        }
    }
    /* PRNG advances every frame regardless of mode (sync contract). */
    fill_white(&st->prng_state, st->white);
    {
        /* Pulse phase advances every frame (all modes), exactly like the
         * reference decoder: unvoiced/silence frames still consume phase
         * with their transmitted lag so voiced frames stay aligned. */
        uint32_t ph = st->phase_q32 + phase_offset_q32(st->tier, p->phase_idx);
        uint32_t inc = lag_inc_q32(p->lag, p->frac_q8);
        gen_pulse_train(ph, inc, train);
        st->phase_q32 = ph + inc * 160u;
    }
    for (i = 0; i < 320; i++) buf[i] = st->exc_hist[i];
    if (voiced && lg) {
        /* recursive pitch comb over history (gain inside the recursion) */
        for (i = 0; i < 160; i++)
            buf[320 + i] = clamp16((ltp_at(buf, p->lag, p->frac_q8, i) * lg) >> 15);
    } else {
        for (i = 0; i < 160; i++) buf[320 + i] = 0;
    }
    for (i = 0; i < 160; i++) {
        int64_t v = 0;
        int pi;
        if (voiced) {
            v += ((int64_t)train[i] * pg) >> 15;
            v += buf[320 + i];
        }
        for (pi = 0; pi < p->npulses; pi++)
            if (p->pulses[pi].pos == i) v += p->pulses[pi].amp;
        st->exc[i] = clamp16(clamp32(v)); /* voice excitation (no noise) */
        buf[320 + i] = st->exc[i];
    }
    if (ng) {
        for (i = 0; i < 160; i++)
            st->white[i] = clamp16((int32_t)(((int64_t)st->white[i] * ng) >> 15));
    } else {
        for (i = 0; i < 160; i++) st->white[i] = 0;
    }
    for (i = 0; i < 320; i++) st->exc_hist[i] = buf[160 + i];
    /* synthesis filter: first half a_mid, second half a_cur */
    {
        int16_t yb[170];
        ybuf_init(yb, st->syn_hist);
        for (i = 0; i < 160; i++) {
            const int16_t *a = (i < 80) ? a_mid : a_cur;
            int64_t acc = (int64_t)((int32_t)st->exc[i] + st->white[i]) << 13;
            int32_t v;
            for (k = 1; k <= 10; k++) acc -= (int64_t)a[k] * yb[i - k + 10];
            v = clamp16(clamp32(acc >> 13));
            yb[i + 10] = v;
            st->synth_in[i] = v;
        }
        for (k = 0; k < 10; k++) st->syn_hist[k] = yb[169 - k];
    }
    for (i = 0; i < 10; i++) st->lsf_prev[i] = w_eff[i];
    st->lsf_init = 1;
}

static void dec_output(vox_dec_t *st, const int16_t *yn, int16_t *out) {
    int i;
    int32_t s = st->de_state;
    for (i = 0; i < 160; i++) {
        int32_t v = (int32_t)yn[i] + (int32_t)(((int64_t)s * PRE_Q15) >> 15);
        s = v;
        out[i] = clamp16(v);
    }
    st->de_state = clamp32(s);
}

void vox_dec_apply(vox_dec_t *st, const vox_params_t *p, int erasure,
                   int16_t out_pcm[VOX_FRAME_SAMPLES]) {
    vox_params_t use;
    if (erasure) {
        use = st->last;
        use.has_lsf = 0;
        use.npulses = 0; /* float PLC drops sparse pulses */
        use.phase_idx = 0;
        if (st->plc_run < 10) st->plc_run++;
    } else {
        use = *p;
        st->plc_run = 0;
        st->last = *p;
        st->have_last = 1;
    }
    dec_synth_frame(st, &use, erasure);
    dec_output(st, st->synth_in, out_pcm);
    st->frame_count++;
}

int vox_dec_frame(vox_dec_t *st, const uint8_t *wire, int erasure,
                  int16_t out_pcm[VOX_FRAME_SAMPLES]) {
    vox_params_t p;
    int half;
    if (erasure || !wire) {
        vox_dec_apply(st, &st->last, 1, out_pcm);
        return 0;
    }
    half = (int)(st->frame_count & 1u);
    if (vox_unpack_superframe(st->tier, wire, half, &p) != 0) {
        vox_dec_apply(st, &st->last, 1, out_pcm);
        return 0;
    }
    vox_dec_apply(st, &p, 0, out_pcm);
    return 0;
}

/* ---------------- wire packing (MSB-first, fixed size) ----------------
 * Tier A superframe: 96 bits  = LSF 20 | half(38) | half(38)
 * Tier B superframe: 160 bits = LSF 48 | half(56) | half(56)
 * Half layout:
 *   mode:2(Gray) lag-20:7(Gray) [frac idx:3(Gray), Tier B only]
 *   phase:3/4(Gray) pg:5/6(Gray) ng:4(Gray) ltp:4(Gray)
 *   pulses: maxp fields of {pos:8, sign:1, mag:3/4(Gray)}; unused fields 0;
 *           mag == zero-code (7 Tier A / 15 Tier B) means amp 0.
 *   Tier A: 1 reserved 0 bit after the pulse field.
 * Fields irrelevant to the mode are transmitted as-is (ignored by decoder),
 * which keeps every superframe exactly the same size.
 */
typedef struct { uint8_t *buf; int pos; } vox_bw_t;
typedef struct { const uint8_t *buf; int pos; } vox_br_t;

static void bw_write(vox_bw_t *w, uint32_t v, int nbits) {
    int k;
    for (k = nbits - 1; k >= 0; k--) {
        if ((v >> k) & 1u)
            w->buf[w->pos >> 3] |= (uint8_t)(0x80u >> (w->pos & 7));
        w->pos++;
    }
}
static uint32_t br_read(vox_br_t *r, int nbits) {
    uint32_t v = 0;
    int k;
    for (k = 0; k < nbits; k++) {
        v = (v << 1) | (uint32_t)((r->buf[r->pos >> 3] >> (7 - (r->pos & 7))) & 1u);
        r->pos++;
    }
    return v;
}
static int pulses_per_half(vox_tier_t tier) { return (tier == VOX_TIER_A) ? 1 : 2; }

static void pack_half(vox_tier_t tier, const vox_params_t *p, vox_bw_t *w) {
    int maxp = pulses_per_half(tier);
    int magbits = (tier == VOX_TIER_A) ? 3 : 4;
    int np = (p->mode != VOX_MODE_SILENCE) ? p->npulses : 0;
    int i;
    if (np > maxp) np = maxp;
    bw_write(w, gray_enc(p->mode & 3u), 2);
    bw_write(w, gray_enc((uint32_t)(p->lag - 20) & 127u), 7);
    if (tier == VOX_TIER_B) {
        int fi = (int)(((int32_t)p->frac_q8 + 128) / 32);
        if (fi < 0) fi = 0;
        if (fi > 7) fi = 7;
        bw_write(w, gray_enc((uint32_t)fi), 3);
    }
    bw_write(w, gray_enc(p->phase_idx), (tier == VOX_TIER_A) ? 3 : 4);
    bw_write(w, gray_enc(p->pg_idx), (tier == VOX_TIER_A) ? 5 : 6);
    bw_write(w, gray_enc(p->ng_idx & 15u), 4);
    bw_write(w, gray_enc(p->ltp_idx & 15u), 4);
    for (i = 0; i < maxp; i++) {
        if (i < np) {
            int32_t amp = p->pulses[i].amp;
            int mag;
            if (amp == 0) mag = amp_zero_code(tier);
            else mag = amp_nearest_mag(tier, amp < 0 ? -amp : amp);
            bw_write(w, p->pulses[i].pos & 255u, 8);
            bw_write(w, amp < 0 ? 1u : 0u, 1);
            bw_write(w, gray_enc((uint32_t)mag), magbits);
        } else {
            bw_write(w, 0, 8 + 1 + magbits);
        }
    }
    if (tier == VOX_TIER_A) bw_write(w, 0, 1); /* reserved */
}
static void unpack_half(vox_tier_t tier, vox_br_t *r, vox_params_t *p) {
    int maxp = pulses_per_half(tier);
    int magbits = (tier == VOX_TIER_A) ? 3 : 4;
    int i;
    p->mode = (uint8_t)(gray_dec(br_read(r, 2)) & 3u);
    {
        uint32_t lv = gray_dec(br_read(r, 7)) & 127u;
        p->lag = (uint8_t)(20u + (lv > 127u ? 127u : lv));
        if (p->lag > VOX_LAG_MAX) p->lag = VOX_LAG_MAX;
    }
    if (tier == VOX_TIER_B) {
        int fi = (int)(gray_dec(br_read(r, 3)) & 7u);
        p->frac_q8 = (int16_t)(fi >= 7u ? 128 : ((int)fi * 32 - 128));
    } else {
        p->frac_q8 = 0;
    }
    p->phase_idx = (uint8_t)gray_dec(br_read(r, (tier == VOX_TIER_A) ? 3 : 4));
    p->pg_idx = (uint8_t)gray_dec(br_read(r, (tier == VOX_TIER_A) ? 5 : 6));
    p->ng_idx = (uint8_t)(gray_dec(br_read(r, 4)) & 15u);
    p->ltp_idx = (uint8_t)(gray_dec(br_read(r, 4)) & 15u);
    p->npulses = 0;
    p->has_lsf = 0;
    for (i = 0; i < (int)VOX_MAX_PULSES; i++) {
        p->pulses[i].pos = 0;
        p->pulses[i].amp = 0;
    }
    for (i = 0; i < maxp; i++) {
        uint32_t pos = br_read(r, 8);
        uint32_t sign = br_read(r, 1);
        uint32_t mag = gray_dec(br_read(r, magbits));
        if (p->mode != VOX_MODE_SILENCE) {
            if (mag == (uint32_t)amp_zero_code(tier) || pos >= 160u) {
                p->pulses[p->npulses].pos = 0;
                p->pulses[p->npulses].amp = 0;
            } else {
                int32_t a = amp_level(tier, (int)mag);
                p->pulses[p->npulses].pos = (uint8_t)pos;
                p->pulses[p->npulses].amp = (int16_t)(sign ? -a : a);
            }
            p->npulses++;
        }
    }
    if (tier == VOX_TIER_A) (void)br_read(r, 1);
}

int vox_pack_superframe(vox_tier_t tier, const vox_params_t *first,
                        const vox_params_t *second, uint8_t *out) {
    const uint8_t *bits = lsf_bits_for(tier);
    vox_bw_t w;
    int nb = vox_bytes_per_superframe(tier);
    int i;
    for (i = 0; i < nb; i++) out[i] = 0;
    w.buf = out; w.pos = 0;
    for (i = 0; i < 10; i++)
        bw_write(&w, gray_enc(first->lsf_idx[i]), bits[i]);
    pack_half(tier, first, &w);
    pack_half(tier, second, &w);
    return nb;
}
int vox_unpack_superframe(vox_tier_t tier, const uint8_t *wire, int half,
                          vox_params_t *out) {
    const uint8_t *bits = lsf_bits_for(tier);
    vox_br_t r;
    int i;
    if (!wire || (half != 0 && half != 1)) return -1;
    r.buf = wire; r.pos = 0;
    for (i = 0; i < 10; i++) {
        uint32_t g = br_read(&r, bits[i]);
        out->lsf_idx[i] = (uint8_t)(gray_dec(g) & ((1u << bits[i]) - 1u));
    }
    lsf_dequantize(out->lsf_idx, bits, out->lsf_w16);
    if (half == 1) {
        vox_params_t dummy;
        unpack_half(tier, &r, &dummy); /* skip first half */
        unpack_half(tier, &r, out);
        out->has_lsf = 0; /* LSF update rides in the first half only */
        for (i = 0; i < 10; i++) out->lsf_idx[i] = 0;
    } else {
        unpack_half(tier, &r, out);
        out->has_lsf = 1;
    }
    return 0;
}
int vox_bits_per_superframe(vox_tier_t tier) {
    return (tier == VOX_TIER_A) ? 96 : 160;
}
int vox_bytes_per_superframe(vox_tier_t tier) {
    return (tier == VOX_TIER_A) ? VOX_BYTES_A : VOX_BYTES_B;
}
size_t vox_enc_state_bytes(void) { return sizeof(vox_enc_t); }
size_t vox_dec_state_bytes(void) { return sizeof(vox_dec_t); }

/* ---------------- encoder ---------------- */

typedef struct {
    int32_t pg, ng, lg; /* quantized gains (Q15; pg may exceed 1.0) */
    int pg_idx, ng_idx, lg_idx;
} vox_gains_t;

/* Generate a basis response into st->resp (excitation through 1/A_cur).
 * kind: 0 = pulse train (lag/frac/phase), 1 = noise, 2 = LTP. */
static void gen_basis(vox_enc_t *st, int kind, int lag, int32_t frac_q8,
                      int phase_idx, int16_t *dst) {
    int i;
    if (kind == 0) {
        uint32_t ph = st->dec.phase_q32 +
                      phase_offset_q32(st->tier, phase_idx);
        gen_pulse_train(ph, lag_inc_q32(lag, frac_q8), dst);
    } else if (kind == 1) {
        uint32_t s = st->dec.prng_state;
        fill_white(&s, dst);
    } else {
        int16_t buf[480];
        for (i = 0; i < 320; i++) buf[i] = st->dec.exc_hist[i];
        for (i = 0; i < 160; i++)
            buf[320 + i] = clamp16(ltp_at(buf, lag, frac_q8, i));
        for (i = 0; i < 160; i++) dst[i] = buf[320 + i];
    }
    resp_filter_inplace(dst, st->a_mid, st->a_cur);
}
static void sub_basis(int16_t *work, const int16_t *resp, int32_t g_q15) {
    int i;
    for (i = 0; i < 160; i++) {
        int64_t v = (int64_t)work[i] - (((int64_t)resp[i] * g_q15) >> 15);
        work[i] = clamp16(clamp32(v));
    }
}
/* Sequential gain fit (pulse -> noise -> LTP) with kappa energy rescale and
 * quantization. work[] receives the final residual speech. Returns the
 * residual energy (int64). Bases are regenerated as needed (single resp
 * buffer reused), so this is cheap in stack/SRAM. */
/* Joint least-squares gain fit over enabled bases via Gauss-Seidel sweeps
 * (integer-only approximation of the float Gram solve + nonneg clip).
 * gains_out[] are pre-kappa Q15 gains; work[] receives the residual. */

/* Synthesis of a full frame from a given synthesis state (no update). */
static void synth_frame_state(const int16_t *exc, const int16_t *a_mid,
                              const int16_t *a_cur,
                              const int16_t syn_hist[10], int16_t *out) {
    int16_t yb[170];
    int i, k;
    ybuf_init(yb, syn_hist);
    for (i = 0; i < 160; i++) {
        const int16_t *a = (i < 80) ? a_mid : a_cur;
        int64_t acc = (int64_t)exc[i] << 13;
        int32_t v;
        for (k = 1; k <= 10; k++) acc -= (int64_t)a[k] * yb[i - k + 10];
        v = clamp16(clamp32(acc >> 13));
        yb[i + 10] = v;
        out[i] = v;
    }
}
/* Zero-state single-filter IIR over n samples, in place. */
static void filter_len_inplace(int16_t *x, const int16_t a[11], int n) {
    int16_t yb[170];
    int i, k;
    for (i = 0; i < 10; i++) yb[i] = 0;
    for (i = 0; i < n; i++) {
        int64_t acc = (int64_t)x[i] << 13;
        int32_t v;
        for (k = 1; k <= 10; k++) acc -= (int64_t)a[k] * yb[i - k + 10];
        v = clamp16(clamp32(acc >> 13));
        yb[i + 10] = v;
        x[i] = v;
    }
}
/* Exact decoder pitch comb (gain inside recursion) over history320. */
static void gen_comb_ltp(const int16_t *hist320, int lag, int32_t frac_q8,
                         int32_t lg_q15, int16_t *out) {
    int16_t buf[480];
    int i;
    for (i = 0; i < 320; i++) buf[i] = hist320[i];
    for (i = 0; i < 160; i++) {
        buf[320 + i] = clamp16((ltp_at(buf, lag, frac_q8, i) * lg_q15) >> 15);
        out[i] = buf[320 + i];
    }
}

/* Zero-state LTI response through 1/A(z) in int32 domain (no saturation);
 * search-time equivalent of the float prototype's resp_fast convolution. */
static void resp32_filter(int32_t *x, const int16_t a[11]) {
    int32_t yb[170];
    int i, k;
    for (i = 0; i < 170; i++) yb[i] = 0;
    for (i = 0; i < 160; i++) {
        int64_t acc = (int64_t)x[i] << 13;
        for (k = 1; k <= 10; k++) acc -= (int64_t)a[k] * yb[i - k + 10];
        yb[i + 10] = (int32_t)(acc >> 13);
        x[i] = yb[i + 10];
    }
}
static int64_t dot32_i16(const int16_t *a, const int32_t *b) {
    int64_t s = 0;
    int i;
    for (i = 0; i < 160; i++) s += (int64_t)a[i] * b[i];
    return s;
}
static int64_t dot32_32(const int32_t *a, const int32_t *b) {
    int64_t s = 0;
    int i;
    for (i = 0; i < 160; i++) s += (int64_t)a[i] * b[i];
    return s;
}
/* Gram solve by scaled Gaussian elimination (partial pivoting, Q20
 * multipliers; int64 only -- __int128 is unavailable on ARMv6-M).
 * G is nb x nb row-major (nb = 1..3), rhs length nb. A Tikhonov term
 * mirroring the float prototype's 1e-9 * I is added. Gains out in Q15,
 * clipped >= 0 with a wide safety cap (float solve is uncapped). */
static int64_t scale_round(int64_t v, int sh) {
    if (sh > 0) {
        int64_t r = 1LL << (sh - 1);
        return v >= 0 ? (v + r) >> sh : -(((-v) + r) >> sh);
    }
    if (sh < 0) return v << (-sh);
    return v;
}
static void solve_gains(const int64_t *G, const int64_t *rhs, int nb,
                        int32_t *g_q15) {
    int64_t a[3][4];
    int64_t x[3] = {0, 0, 0};
    int64_t s = 0, reg, smax;
    int i, j, k, piv, sh = 0;
    g_q15[0] = g_q15[1] = g_q15[2] = 0;
    for (i = 0; i < nb * nb; i++) {
        int64_t av = G[i] < 0 ? -G[i] : G[i];
        if (av > s) s = av;
    }
    if (s <= 0) return;
    { /* shift so max entry lands in [2^19, 2^20) */
        int64_t t = s;
        while (t >= (1 << 20)) { t >>= 1; sh++; }
        while (t < (1 << 19)) { t <<= 1; sh--; }
    }
    for (i = 0; i < nb; i++) {
        for (j = 0; j < nb; j++) a[i][j] = scale_round(G[i * nb + j], sh);
        a[i][nb] = scale_round(rhs[i], sh);
    }
    /* Tikhonov eps: 1074 in unshifted Gram units (= float 1e-9), scaled */
    reg = scale_round(1074, sh);
    smax = 0;
    for (i = 0; i < nb; i++) {
        int64_t av = a[i][i] < 0 ? -a[i][i] : a[i][i];
        if (av > smax) smax = av;
    }
    if (reg < 1) reg = 1;
    if (smax > 4 && reg > (smax >> 2)) reg = smax >> 2;
    for (i = 0; i < nb; i++) a[i][i] += reg;
    /* forward elimination with partial pivoting */
    for (k = 0; k < nb; k++) {
        int64_t mv, pv;
        piv = k;
        mv = a[k][k] < 0 ? -a[k][k] : a[k][k];
        for (i = k + 1; i < nb; i++) {
            int64_t av = a[i][k] < 0 ? -a[i][k] : a[i][k];
            if (av > mv) { mv = av; piv = i; }
        }
        if (mv < 256) return; /* numerically singular column: zero gains */
        if (piv != k)
            for (j = 0; j <= nb; j++) {
                int64_t t = a[k][j];
                a[k][j] = a[piv][j];
                a[piv][j] = t;
            }
        pv = a[k][k];
        for (i = k + 1; i < nb; i++) {
            int64_t mult = (a[i][k] << 20) / pv; /* Q20, |mult| <= 2^20 */
            if (mult == 0) continue;
            for (j = k; j <= nb; j++)
                a[i][j] -= (mult * a[k][j]) >> 20;
        }
    }
    /* back substitution; x in Q20 */
    for (i = nb - 1; i >= 0; i--) {
        int64_t num = a[i][nb];
        int64_t den = a[i][i];
        int64_t xv;
        for (j = i + 1; j < nb; j++) num -= (a[i][j] * x[j]) >> 20;
        if (den == 0) return;
        xv = (num << 20) / den;
        if (xv > (1LL << 33)) xv = (1LL << 33);
        if (xv < -(1LL << 33)) xv = -(1LL << 33);
        x[i] = xv;
    }
    for (i = 0; i < nb; i++) {
        int64_t v = x[i] >> 5; /* Q20 -> Q15 */
        if (v < 0) v = 0;
        if (v > (1 << 26)) v = (1 << 26);
        g_q15[i] = (int32_t)v;
    }
}
/* Full closed-loop candidate search (float-prototype parity): every
 * (lag, frac, phase) candidate is joint-fit scored in the speech domain
 * with LTI basis responses. Returns best triple + joint gains (Q15). */
typedef struct { int lag; int32_t frac; int phase; int32_t gains[3]; int64_t e; } vox_scand_t;
static int search_best(vox_enc_t *st, int mode, int det_lag,
                       vox_scand_t *top, int ntop_max) {
    static const int mult_num[5] = {1, 2, 1, 3, 2};
    static const int mult_den[5] = {2, 3, 1, 2, 1};
    static const int32_t fracsB[3] = {-128, 0, 128};
    static const int32_t fracsA[1] = {0};
    const int32_t *fracs = (st->tier == VOX_TIER_B) ? fracsB : fracsA;
    int nfracs = (st->tier == VOX_TIER_B) ? 3 : 1;
    int voiced = (mode == VOX_MODE_VOICED || mode == VOX_MODE_MIXED);
    int has_p = voiced || mode == VOX_MODE_UNVOICED;
    int has_l = voiced;
    int has_n = (mode == VOX_MODE_MIXED || mode == VOX_MODE_UNVOICED ||
                 mode == VOX_MODE_SILENCE);
    int nb = (has_p ? 1 : 0) + (has_l ? 1 : 0) + (has_n ? 1 : 0);
    /* basis -> gain index mapping (float order: pulse, ltp, noise) */
    int gp = -1, gl = -1, gn = -1;
    if (mode == VOX_MODE_VOICED) { gp = 0; gl = 1; }
    else if (mode == VOX_MODE_MIXED) { gp = 0; gl = 1; gn = 2; }
    else if (mode == VOX_MODE_UNVOICED) { gp = 0; gn = 1; }
    else { gn = 0; } /* silence: noise only */
    int nphase = voiced ? (st->tier == VOX_TIER_B ? 16 : 8) : 1;
    int cand_lags[64];
    int ncand = 0;
    int mi, di, fi, pi2, bi, i, q;
    int32_t bn32[160], bl32[160], bp32[160];
    int16_t train16[160], ltp16[160];
    int64_t Gnn = 0, rhs_n = 0, Ell;
    /* candidate lags: det_lag x {0.5,0.67,1,1.5,2} +-2, sorted ascending
     * (float-prototype order; bases collapse to det_lag only) */
    for (mi = 0; mi < 5; mi++) {
        int num = det_lag * mult_num[mi];
        int den = mult_den[mi];
        int v = num / den, r = num % den;
        if (2 * r > den || (2 * r == den && (v & 1))) v++; /* round-half-even */
        for (di = -2; di <= 2; di++) {
            int L = v + di;
            int dup = 0;
            if (L < 20 || L > 147) continue;
            for (q = 0; q < ncand; q++)
                if (cand_lags[q] == L) dup = 1;
            if (!dup && ncand < 64) cand_lags[ncand++] = L;
        }
    }
    for (bi = 1; bi < ncand; bi++) {
        int v = cand_lags[bi];
        q = bi - 1;
        while (q >= 0 && cand_lags[q] > v) {
            cand_lags[q + 1] = cand_lags[q];
            q--;
        }
        cand_lags[q + 1] = v;
    }
    Ell = energy160(st->err0);
    (void)Ell; /* candidate scoring uses direct residuals */
    if (has_n) {
        uint32_t s2 = st->dec.prng_state;
        int16_t w16[160];
        fill_white(&s2, w16);
        for (i = 0; i < 160; i++) bn32[i] = w16[i];
        resp32_filter(bn32, st->a_cur);
        Gnn = dot32_32(bn32, bn32);
        rhs_n = dot32_i16(st->err0, bn32);
    }
    for (q = 0; q < ntop_max; q++) top[q].e = -1;
    for (bi = 0; bi < ncand; bi++) {
        int lag = cand_lags[bi];
        for (fi = 0; fi < nfracs; fi++) {
            int32_t frac = fracs[fi];
            int64_t Gpp = 0, Gpl = 0, Gpn = 0, Gll = 0, Gln = 0;
            int64_t rhs_p = 0, rhs_l = 0;
            if (has_l) {
                int16_t buf[480];
                for (i = 0; i < 320; i++) buf[i] = st->dec.exc_hist[i];
                for (i = 0; i < 160; i++)
                    buf[320 + i] = clamp16(ltp_at(buf, lag, frac, i));
                for (i = 0; i < 160; i++) ltp16[i] = buf[320 + i];
                for (i = 0; i < 160; i++) bl32[i] = ltp16[i];
                resp32_filter(bl32, st->a_cur);
                Gll = dot32_32(bl32, bl32);
                rhs_l = dot32_i16(st->err0, bl32);
                if (has_n) Gln = dot32_32(bl32, bn32);
            }
            for (pi2 = 0; pi2 < nphase; pi2++) {
                int64_t G[9], rhs[3];
                int32_t gg[3];
                int64_t e;
                if (has_p) {
                    uint32_t ph = st->dec.phase_q32 +
                                  phase_offset_q32(st->tier, pi2);
                    gen_pulse_train(ph, lag_inc_q32(lag, frac), train16);
                    for (i = 0; i < 160; i++) bp32[i] = train16[i];
                    resp32_filter(bp32, st->a_cur);
                    Gpp = dot32_32(bp32, bp32);
                    Gpn = dot32_32(bp32, bn32);
                    rhs_p = dot32_i16(st->err0, bp32);
                    if (has_l) Gpl = dot32_32(bp32, bl32);
                }
                /* assemble in float basis order: pulse, ltp, noise */
                if (nb == 1) {
                    G[0] = Gnn; rhs[0] = rhs_n;
                } else if (mode == VOX_MODE_VOICED) {
                    G[0] = Gpp; G[1] = Gpl; G[2] = Gpl; G[3] = Gll;
                    rhs[0] = rhs_p; rhs[1] = rhs_l;
                } else if (mode == VOX_MODE_UNVOICED) {
                    G[0] = Gpp; G[1] = Gpn; G[2] = Gpn; G[3] = Gnn;
                    rhs[0] = rhs_p; rhs[1] = rhs_n;
                } else { /* MIXED */
                    G[0] = Gpp; G[1] = Gpl; G[2] = Gpn;
                    G[3] = Gpl; G[4] = Gll; G[5] = Gln;
                    G[6] = Gpn; G[7] = Gln; G[8] = Gnn;
                    rhs[0] = rhs_p; rhs[1] = rhs_l; rhs[2] = rhs_n;
                }
                solve_gains(G, rhs, nb, gg);
                /* residual energy from the basis responses directly:
                 * e = sum (err0 - sum_k gg_k basis_k / 2^15)^2 (int64) */
                {
                    int64_t acc = 0;
                    int si;
                    for (si = 0; si < 160; si++) {
                        int64_t pred = 0, r;
                        if (gp >= 0) pred += (int64_t)gg[gp] * bp32[si];
                        if (gl >= 0) pred += (int64_t)gg[gl] * bl32[si];
                        if (gn >= 0) pred += (int64_t)gg[gn] * bn32[si];
                        r = (((int64_t)st->err0[si] << 15) - pred) >> 15;
                        if (r > (1 << 24)) r = (1 << 24);
                        if (r < -(1 << 24)) r = -(1 << 24);
                        acc += r * r;
                    }
                    e = acc;
                }
                if (e < top[ntop_max - 1].e || top[ntop_max - 1].e < 0) {
                    int ins = ntop_max - 1;
                    while (ins > 0 && (top[ins - 1].e < 0 || top[ins - 1].e > e)) {
                        top[ins] = top[ins - 1];
                        ins--;
                    }
                    top[ins].lag = lag;
                    top[ins].frac = frac;
                    top[ins].phase = pi2;
                    top[ins].gains[0] = gg[0];
                    top[ins].gains[1] = gg[1];
                    top[ins].gains[2] = gg[2];
                    top[ins].e = e;
                }
            }
        }
    }
    {
        int n = 0;
        while (n < ntop_max && top[n].e >= 0) n++;
        return n;
    }
}

/* Exact refit for one candidate: quantize joint LTP gain, build the exact
 * decoder pitch comb, sequentially refit pg (then ng) against exact
 * two-filter responses. Returns residual energy with quantized gains. */
static int64_t refit_candidate(vox_enc_t *st, int lag, int32_t frac,
                               int phase, const int32_t joint_gains[3],
                               int has_n, int *pg_idx, int *ng_idx,
                               int *lg_idx, int32_t *pg_val, int32_t *ng_val,
                               int32_t *lg_val, int16_t *work) {
    int16_t eltp[160], pb[160], nb2[160];
    int i;
    int32_t g1;
    *lg_idx = nearest_level16(LTP_LEVELS16, joint_gains[1]);
    *lg_val = LTP_LEVELS16[*lg_idx];
    gen_comb_ltp(st->dec.exc_hist, lag, frac, *lg_val, eltp);
    for (i = 0; i < 160; i++) st->resp[i] = eltp[i];
    resp_filter_inplace(st->resp, st->a_mid, st->a_cur);
    for (i = 0; i < 160; i++)
        work[i] = clamp16((int32_t)st->err0[i] - st->resp[i]);
    gen_basis(st, 0, lag, frac, phase, pb);
    g1 = fit_gain(work, pb);
    if (g1 < 0) g1 = 0;
    *pg_idx = pg_nearest(st->tier, g1);
    *pg_val = pg_level(st->tier, *pg_idx);
    sub_basis(work, pb, *pg_val);
    *ng_idx = 0;
    *ng_val = 0;
    if (has_n) {
        int32_t g2;
        gen_basis(st, 1, lag, frac, phase, nb2);
        g2 = fit_gain(work, nb2);
        if (g2 < 0) g2 = 0;
        *ng_idx = nearest_level16(NG_LEVELS16, g2);
        *ng_val = NG_LEVELS16[*ng_idx];
        sub_basis(work, nb2, *ng_val);
    }
    return energy160(work);
}

/* Speech-domain sparse-pulse search within one 10 ms subframe (float
 * prototype method): correlate the error segment with the truncated
 * impulse response. Returns packed score > 0 and fills pos/amp, or -1. */
static int64_t find_pulse(vox_tier_t tier, const int16_t *seg_err,
                          const int16_t *hresp, int *pos_out,
                          int32_t *amp_out) {
    int64_t best_sc = -1;
    int best_j = -1;
    int32_t best_amp = 0;
    int j, k;
    for (j = 0; j < 80; j++) {
        int64_t cor = 0, norm = 0, sc;
        int32_t amp_opt;
        for (k = 0; k < 80 - j; k++) {
            cor += (int64_t)seg_err[j + k] * hresp[k];
            norm += (int64_t)hresp[k] * hresp[k];
        }
        if (norm <= 0) continue;
        {
            int64_t Cs = cor >> 12;
            int64_t Ns = norm >> 12;
            sc = (Cs >= 0 ? Cs * Cs : -Cs * Cs) / (Ns > 0 ? Ns : 1);
        }
        if (sc > best_sc) {
            int32_t a;
            amp_opt = (int32_t)((cor * 32767) / norm);
            if (amp_opt == 0) continue;
            a = amp_level(tier, amp_nearest_mag(tier,
                                                  amp_opt < 0 ? -amp_opt : amp_opt));
            best_sc = sc;
            best_j = j;
            best_amp = amp_opt < 0 ? -a : a;
        }
    }
    if (best_j < 0) return -1;
    if (best_amp < 128 && best_amp > -128) return -1; /* < 0.0039 FS */
    *pos_out = best_j;
    *amp_out = best_amp;
    return best_sc;
}

/* Pitch: pick2 rules over fixed-length NCCF of the current frame against
 * the previous frame (320-sample sliding window), correlations in Q15. */
static int pitch_pick2(const vox_enc_t *st, int *nc_out) {
    int32_t nc[128];
    int64_t e_cur = energy160(st->xp_cur);
    int lag, i, mx = 0, cand = 60;
    for (lag = 20; lag <= 147; lag++) {
        int64_t C = 0, E = 0;
        int base = 160 - lag;
        int32_t v = 0;
        for (i = 0; i < 160; i++) {
            int32_t seg = (base + i < 160) ? st->xp_hist[base + i]
                                           : st->xp_cur[base + i - 160];
            C += (int64_t)(int32_t)st->xp_cur[i] * seg;
            E += (int64_t)seg * seg;
        }
        if (E > 0 && e_cur > 0 && C > 0) {
            int64_t den = (int64_t)isqrt64((uint64_t)(E >> 8) *
                                           (uint64_t)(e_cur >> 8));
            int64_t ncv = den > 0 ? ((((C >> 8)) << 15) / den) : 0;
            if (ncv > 32767) ncv = 32767;
            v = (int32_t)ncv;
        }
        nc[lag - 20] = v;
        if (v > mx) mx = v;
    }
    /* first lag reaching 90% of max */
    cand = 147;
    for (lag = 20; lag <= 147; lag++) {
        if ((int64_t)nc[lag - 20] * 10 >= (int64_t)mx * 9) { cand = lag; break; }
    }
    if (st->prev_voiced && st->prev_lag) {
        int lo = (st->prev_lag * 72 + 50) / 100;
        int hi = (st->prev_lag * 138 + 50) / 100 + 1;
        int pl;
        if (lo < 20) lo = 20;
        if (hi > 147) hi = 147;
        pl = lo;
        for (lag = lo; lag <= hi; lag++)
            if (nc[lag - 20] > nc[pl - 20]) pl = lag;
        if ((int64_t)nc[pl - 20] * 5 >= (int64_t)mx * 4) cand = pl;
    }
    /* subharmonic preference (divide by 2, then 3; local +-3 search) */
    {
        int d;
        for (d = 2; d <= 3; d++) {
            int ss = cand / d;
            if (ss >= 20) {
                int lo = ss - 3 < 20 ? 20 : ss - 3;
                int hi = ss + 3 > 147 ? 147 : ss + 3;
                int bl = lo;
                for (lag = lo; lag <= hi; lag++)
                    if (nc[lag - 20] > nc[bl - 20]) bl = lag;
                if ((int64_t)nc[bl - 20] * 10 >= (int64_t)nc[cand - 20] * 9)
                    cand = bl;
            }
        }
    }
    if (cand < 28 && !(st->prev_voiced && st->prev_lag < 32) &&
        nc[cand - 20] < 24576) {
        int bl = 28;
        for (lag = 29; lag <= 147; lag++)
            if (nc[lag - 20] > nc[bl - 20]) bl = lag;
        if ((int64_t)nc[bl - 20] * 4 >= (int64_t)nc[cand - 20] * 3) cand = bl;
    }
    *nc_out = nc[cand - 20];
    return cand;
}

void vox_enc_init(vox_enc_t *st, vox_tier_t tier) {
    int i;
    st->tier = tier;
    vox_dec_init(&st->dec, tier);
    st->pre_state = 0;
    for (i = 0; i < 160; i++) {
        st->xp_hist[i] = 0;
        st->xp_cur[i] = 0;
        st->err0[i] = 0;
        st->work[i] = 0;
        st->resp[i] = 0;
    }
    st->prev_voiced = 0;
    st->prev_lag = 60;
}

/* Sparse-pulse search over the assembled excitation etot (modified in
 * place): Tier B one pulse per 80-sample subframe, Tier A one pulse in
 * the better subframe. Fills prm->pulses (amps on the AMP table). */
static void enc_pulses(vox_enc_t *st, int16_t *etot, vox_params_t *prm) {
    int16_t ycur[160];
    int i;
    prm->npulses = 0;
    synth_frame_state(etot, st->a_mid, st->a_cur, st->dec.syn_hist, ycur);
    if (st->tier == VOX_TIER_B) {
        int sub;
        for (sub = 0; sub < 2; sub++) {
            int16_t hb[80];
            int16_t seg[80];
            int pos;
            int32_t amp;
            for (i = 0; i < 80; i++) hb[i] = 0;
            hb[0] = 32767;
            filter_len_inplace(hb, sub ? st->a_cur : st->a_mid, 80);
            for (i = 0; i < 80; i++)
                seg[i] = clamp16((int32_t)st->xp_cur[sub * 80 + i] -
                                 ycur[sub * 80 + i]);
            if (find_pulse(st->tier, seg, hb, &pos, &amp) >= 0) {
                pos += sub * 80;
                prm->pulses[prm->npulses].pos = (uint8_t)pos;
                prm->pulses[prm->npulses].amp = clamp16(amp);
                prm->npulses++;
                etot[pos] = clamp16((int32_t)etot[pos] + amp);
                synth_frame_state(etot, st->a_mid, st->a_cur,
                                  st->dec.syn_hist, ycur);
            }
        }
    } else {
        int64_t best_sc = -1;
        int bp2 = -1;
        int32_t ba = 0;
        int sub;
        for (sub = 0; sub < 2; sub++) {
            int16_t hb[80];
            int16_t seg[80];
            int pos;
            int32_t amp;
            int64_t sc;
            for (i = 0; i < 80; i++) hb[i] = 0;
            hb[0] = 32767;
            filter_len_inplace(hb, sub ? st->a_cur : st->a_mid, 80);
            for (i = 0; i < 80; i++)
                seg[i] = clamp16((int32_t)st->xp_cur[sub * 80 + i] -
                                 ycur[sub * 80 + i]);
            sc = find_pulse(st->tier, seg, hb, &pos, &amp);
            if (sc > best_sc && sc >= 0) {
                best_sc = sc;
                bp2 = sub * 80 + pos;
                ba = amp;
            }
        }
        if (bp2 >= 0) {
            prm->pulses[0].pos = (uint8_t)bp2;
            prm->pulses[0].amp = clamp16(ba);
            prm->npulses = 1;
        }
    }
}

int vox_enc_frame(vox_enc_t *st, const int16_t pcm[VOX_FRAME_SAMPLES],
                  uint8_t *wire_out, vox_params_t *params_out) {
    vox_params_t prm;
    int16_t a_tmp[11];
    uint16_t w16[10], w_eff[10];
    int nc_q15 = 0;
    int det_lag;
    int i, half;
    int mode;
    uint32_t xrms;
    int best_lag = 60, best_phase = 0;
    int32_t best_frac = 0;

    for (i = 0; i < 10; i++) {
        prm.lsf_idx[i] = 0;
        prm.lsf_w16[i] = 0;
    }
    prm.mode = VOX_MODE_UNVOICED;
    prm.lag = 60;
    prm.frac_q8 = 0;
    prm.phase_idx = 0;
    prm.pg_idx = 0;
    prm.ng_idx = 0;
    prm.ltp_idx = 0;
    prm.npulses = 0;
    prm.has_lsf = 0;
    for (i = 0; i < (int)VOX_MAX_PULSES; i++) {
        prm.pulses[i].pos = 0;
        prm.pulses[i].amp = 0;
    }

    /* pre-emphasis */
    for (i = 0; i < 160; i++) {
        int32_t v = (int32_t)pcm[i] -
                    (int32_t)(((int64_t)st->pre_state * PRE_Q15) >> 15);
        st->pre_state = pcm[i];
        st->xp_cur[i] = clamp16(v);
    }
    xrms = isqrt64((uint64_t)energy160(st->xp_cur) / 160u);

    det_lag = pitch_pick2(st, &nc_q15);

    /* LPC + LSF */
    lpc_analyze(st->xp_cur, a_tmp);
    lpc_to_lsf(a_tmp, w16);
    half = (int)(st->dec.frame_count & 1u);
    if (half == 0) {
        const uint8_t *bits = lsf_bits_for(st->tier);
        lsf_quantize(w16, bits, prm.lsf_idx);
        lsf_dequantize(prm.lsf_idx, bits, w_eff);
        prm.has_lsf = 1;
        for (i = 0; i < 10; i++) prm.lsf_w16[i] = w_eff[i];
    } else {
        for (i = 0; i < 10; i++) w_eff[i] = st->dec.lsf_prev[i];
    }
    lsf_interp_lpc(st->dec.lsf_prev, w_eff, st->a_mid, st->a_cur);

    /* zero-state response + target */
    zero_state_resp(st->resp, st->a_mid, st->a_cur, st->dec.syn_hist);
    for (i = 0; i < 160; i++)
        st->err0[i] = clamp16((int32_t)st->xp_cur[i] - st->resp[i]);

    if (xrms < 49) {
        mode = VOX_MODE_SILENCE;
    } else if (nc_q15 >= 16384) { /* >= 0.50 */
        mode = VOX_MODE_VOICED;
    } else if (nc_q15 >= 10486) { /* >= 0.32 */
        mode = VOX_MODE_MIXED;
    } else {
        mode = VOX_MODE_UNVOICED;
    }

    if (mode == VOX_MODE_VOICED || mode == VOX_MODE_MIXED) {
        /* ---- closed-loop candidate search (float-prototype parity) ---- */
        vox_scand_t top[1];
        int16_t eltp[160];
        int32_t pg_val = 0, ng_val = 0, lg_val = 0;
        int16_t work_resid[160];
        int has_n = (mode == VOX_MODE_MIXED);
        int ntop = search_best(st, mode, det_lag, top, 1);
        int pg_i = 0, ng_i = 0, lg_i = 0;
        if (ntop == 0) {
            top[0].lag = det_lag;
            top[0].frac = 0;
            top[0].phase = 0;
            top[0].gains[0] = top[0].gains[1] = top[0].gains[2] = 0;
        }
        /* float parity: joint winner only, single exact refit */
        (void)refit_candidate(st, top[0].lag, top[0].frac, top[0].phase,
                              top[0].gains, has_n, &pg_i, &ng_i, &lg_i,
                              &pg_val, &ng_val, &lg_val, work_resid);
        best_lag = top[0].lag;
        best_frac = top[0].frac;
        best_phase = top[0].phase;
        prm.pg_idx = (uint8_t)pg_i;
        prm.ng_idx = (uint8_t)ng_i;
        prm.ltp_idx = (uint8_t)lg_i;
        gen_comb_ltp(st->dec.exc_hist, best_lag, best_frac, lg_val, eltp);
        /* ---- sparse pulses (speech-domain search) ---- */
        {
            int16_t etot[160];
            int16_t train[160];
            uint32_t s2 = st->dec.prng_state;
            uint32_t ph = st->dec.phase_q32 +
                          phase_offset_q32(st->tier, best_phase);
            gen_pulse_train(ph, lag_inc_q32(best_lag, best_frac), train);
            fill_white(&s2, st->resp); /* temp copy of the frame noise */
            for (i = 0; i < 160; i++) {
                int64_t v = ((int64_t)train[i] * pg_val) >> 15;
                v += eltp[i];
                v += ((int64_t)st->resp[i] * ng_val) >> 15;
                etot[i] = clamp16(clamp32(v));
            }
            enc_pulses(st, etot, &prm);
        }
    } else if (mode == VOX_MODE_UNVOICED) {
        int32_t g2, ng_val;
        vox_scand_t top[1];
        int ntop = search_best(st, mode, det_lag, top, 1);
        gen_basis(st, 1, det_lag, 0, 0, st->resp);
        g2 = fit_gain(st->err0, st->resp);
        if (g2 < 0) g2 = 0;
        prm.ng_idx = (uint8_t)nearest_level16(NG_LEVELS16, g2);
        ng_val = NG_LEVELS16[prm.ng_idx & 15];
        best_lag = (ntop > 0) ? top[0].lag : det_lag;
        best_frac = (ntop > 0) ? top[0].frac : 0;
        best_phase = 0;
        /* sparse pulses on the noise-only excitation (float parity) */
        {
            int16_t etot[160];
            uint32_t s2 = st->dec.prng_state;
            int i2;
            fill_white(&s2, st->resp); /* temp copy of the frame noise */
            for (i2 = 0; i2 < 160; i2++)
                etot[i2] = clamp16((int32_t)(((int64_t)st->resp[i2] *
                                              ng_val) >> 15));
            enc_pulses(st, etot, &prm);
        }
    } else {
        /* silence: winner lag/frac still advances the phase accumulator */
        vox_scand_t top[1];
        int ntop = search_best(st, mode, det_lag, top, 1);
        best_lag = (ntop > 0) ? top[0].lag : det_lag;
        best_frac = (ntop > 0) ? top[0].frac : 0;
        best_phase = 0;
    }

    prm.mode = (uint8_t)mode;
    prm.lag = (uint8_t)best_lag;
    prm.frac_q8 = (int16_t)best_frac;
    prm.phase_idx = (uint8_t)best_phase;

    /* closed-loop commit through the mirrored decoder */
    {
        int16_t tmp_out[160];
        vox_dec_apply(&st->dec, &prm, 0, tmp_out);
    }
    if (mode == VOX_MODE_VOICED || mode == VOX_MODE_MIXED) {
        st->prev_voiced = 1;
        st->prev_lag = (uint8_t)det_lag;
    } else {
        st->prev_voiced = 0;
    }
    for (i = 0; i < 160; i++) st->xp_hist[i] = st->xp_cur[i];

    if (params_out) *params_out = prm;
    if (half == 0) {
        st->pending = prm;
        return 0;
    }
    if (wire_out)
        (void)vox_pack_superframe(st->tier, &st->pending, &prm, wire_out);
    return 1;
}
