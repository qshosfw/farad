/*
 * vox.h - integer hybrid LPC/LTP speech codec for Cortex-M0+ handheld radios.
 *
 * Normative wire format: specs/VOICE.md. Reference implementation: vox.c (C99,
 * integer-only: no floating point, no division in the decoder path).
 *
 * Signal model (20 ms frames, 8 kHz, order-10 LPC):
 *   excitation = pulse-train(pitch, phase) * pgain
 *              + LTP(excitation history) * ltpgain
 *              + pulses (sparse correction, Tier B / Tier A mode-dependent)
 *              + noise(PRNG) * noisegain
 *   speech = excitation through 1/A(z) (LSF-quantized, bandwidth-expanded,
 *            interpolated), pre-emphasis removed at the output.
 *
 * Tiers (byte-aligned frames, MSB-first packing, see VOICE.md):
 *   VOX_TIER_A  2400 bps exactly (12 bytes / 40 ms superframe)
 *   VOX_TIER_B  4000 bps exactly (20 bytes / 40 ms superframe)
 *
 * Zero heap, zero recursion. Encoder and decoder states are separate types;
 * a half-duplex radio allocates one at a time (union them in board code).
 */
#ifndef VOX_H
#define VOX_H

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

#define VOX_FRAME_SAMPLES 160u /* 20 ms @ 8 kHz */
#define VOX_SUPERFRAME_SAMPLES 320u /* 40 ms */
#define VOX_ORDER 10u
#define VOX_LAG_MIN 20u
#define VOX_LAG_MAX 147u

#define VOX_BYTES_A 12u /* per 40 ms superframe */
#define VOX_BYTES_B 20u

typedef enum {
    VOX_TIER_A = 0, /* live radio stream, <=2400 bps */
    VOX_TIER_B = 1 /* voice notes, 4000 bps, richer excitation */
} vox_tier_t;

/* Frame mode field (2 bits, Gray-coded on the wire). */
enum {
    VOX_MODE_SILENCE = 0,
    VOX_MODE_UNVOICED = 1,
    VOX_MODE_VOICED = 2,
    VOX_MODE_MIXED = 3
};

/* One sparse correction pulse. amp is a signed Q15 excitation-domain value
 * already quantized to the wire level table (decoder applies as-is). */
typedef struct {
    uint8_t pos; /* 0..159 within the 20 ms frame */
    int16_t amp; /* Q15 */
} vox_pulse_t;

#define VOX_MAX_PULSES 4u

/* Decoded parameter set for one 20 ms frame (host/test API; the packed wire
 * format is the interop contract, this struct is only a convenience). */
typedef struct {
    uint8_t mode; /* VOX_MODE_* */
    uint8_t lag; /* integer pitch lag 20..147 */
    int16_t frac_q8; /* fractional pitch offset in 1/256 sample (Tier B) */
    uint8_t phase_idx; /* pulse-train phase offset index */
    uint8_t pg_idx; /* pulse gain level index */
    uint8_t ng_idx; /* noise gain level index */
    uint8_t ltp_idx; /* LTP gain level index */
    uint8_t npulses;
    vox_pulse_t pulses[VOX_MAX_PULSES];
    uint8_t lsf_idx[VOX_ORDER]; /* scalar-quantizer indices (wire domain) */
    uint16_t lsf_w16[VOX_ORDER]; /* dequantized LSF angles, units angle/(2pi)*65536 */
    uint8_t has_lsf; /* nonzero when lsf_w16 carries a fresh update */
} vox_params_t;

/* ---------------- Decoder ---------------- */

typedef struct {
    vox_tier_t tier;
    /* synthesis / de-emphasis state */
    int16_t syn_hist[VOX_ORDER]; /* y[n-1], y[n-2], ... Q15 */
    int32_t de_state; /* de-emphasis accumulator (Q15 domain int32) */
    /* excitation history for LTP (most recent last), Q15 */
    int16_t exc_hist[320];
    /* LSF state (w16 angles) */
    uint16_t lsf_prev[VOX_ORDER];
    uint16_t lsf_cur[VOX_ORDER];
    uint8_t lsf_init;
    /* pulse-train phase accumulator, Q32 cycles */
    uint32_t phase_q32;
    /* noise PRNG (xorshift32); advances every frame, incl. erasures */
    uint32_t prng_state;
    /* last good parameters for PLC */
    vox_params_t last;
    uint8_t have_last;
    uint8_t plc_run; /* consecutive erasures */
    uint32_t frame_count; /* 20 ms frames since init (superframe parity) */
    /* scratch */
    int16_t exc[VOX_FRAME_SAMPLES];
    int16_t white[VOX_FRAME_SAMPLES];
    int16_t synth_in[VOX_FRAME_SAMPLES];
} vox_dec_t;

void vox_dec_init(vox_dec_t *st, vox_tier_t tier);

/* Decode one 20 ms superframe half.
 * `wire` points to the packed superframe (VOX_BYTES_A/B bytes) at the first
 * call of a pair and is ignored at the second; pass NULL (or erasure!=0) for
 * a lost superframe -> PLC for both halves. Returns 0 on success. */
int vox_dec_frame(vox_dec_t *st, const uint8_t *wire, int erasure,
                  int16_t out_pcm[VOX_FRAME_SAMPLES]);

/* Apply one already-unpacked parameter set (used by the wire decoder and by
 * host tests / channel simulators). erasure!=0 forces PLC from `st->last`. */
void vox_dec_apply(vox_dec_t *st, const vox_params_t *p, int erasure,
                   int16_t out_pcm[VOX_FRAME_SAMPLES]);

/* ---------------- Encoder ---------------- */

typedef struct {
    vox_tier_t tier;
    vox_dec_t dec; /* mirrored decoder state (closed-loop commit) */
    int32_t pre_state; /* previous input sample for pre-emphasis */
    uint8_t prev_voiced;
    uint8_t prev_lag;
    vox_params_t pending; /* first half of superframe parameters */
    /* scratch */
    int16_t xp_hist[VOX_FRAME_SAMPLES]; /* previous pre-emphasized frame */
    int16_t xp_cur[VOX_FRAME_SAMPLES];
    int16_t err0[VOX_FRAME_SAMPLES];
    int16_t work[VOX_FRAME_SAMPLES];
    int16_t resp[VOX_FRAME_SAMPLES];
    int16_t a_mid[VOX_ORDER + 1];
    int16_t a_cur[VOX_ORDER + 1];
    /* closed-loop search scratch (stage-A correlations; see vox.c) */
    int32_t sb_h[VOX_FRAME_SAMPLES];  /* zero-state impulse response of 1/A_cur */
    int32_t sb_hh[VOX_FRAME_SAMPLES]; /* its autocorrelation (>>24) */
    int32_t sb_ch[VOX_FRAME_SAMPLES]; /* err0 x h correlation (>>12) */
} vox_enc_t;

void vox_enc_init(vox_enc_t *st, vox_tier_t tier);

/* Encode one 20 ms frame. At the second frame of each superframe, copies the
 * packed superframe (VOX_BYTES_A/B bytes) to `wire_out` if non-NULL.
 * Returns 1 when a superframe was completed, else 0. */
int vox_enc_frame(vox_enc_t *st, const int16_t pcm[VOX_FRAME_SAMPLES],
                  uint8_t *wire_out, vox_params_t *params_out);

/* ---------------- Wire packing ---------------- */

/* Pack a superframe (two 20 ms parameter sets; `first` carries the LSF
 * update) into `out` (VOX_BYTES_A/B bytes). Returns byte count. */
int vox_pack_superframe(vox_tier_t tier, const vox_params_t *first,
                        const vox_params_t *second, uint8_t *out);

/* Unpack one half-frame. `half` 0/1 selects which 20 ms parameter set.
 * `lsf_update` must be 1 for half==0 (LSF rides in the first half). */
int vox_unpack_superframe(vox_tier_t tier, const uint8_t *wire, int half,
                          vox_params_t *out);

/* Bit budget helpers (for tests/docs). */
int vox_bits_per_superframe(vox_tier_t tier);
int vox_bytes_per_superframe(vox_tier_t tier);

/* Size reporting for firmware budgets (static state only, excludes stack). */
size_t vox_enc_state_bytes(void);
size_t vox_dec_state_bytes(void);

#ifdef __cplusplus
}
#endif

#endif /* VOX_H */
