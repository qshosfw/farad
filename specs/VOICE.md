# VOICE — the live over-the-air voice codec (2400 / 4000 bps)

**Status:** current. Implementation: [`impl/vocodec/vox.c`](impl/vocodec/vox.c) (+ `vox.h`,
`vox_tables.h`), a self-contained C99 fixed-point codec for Cortex-M0+ (thumbv6m, no heap, no
`__int128`). This is the *live* radio voice codec — distinct from the clip-storage codecs in
[AUDIO.md](AUDIO.md).

**One sentence:** 20 ms frames of 8 kHz speech, LPC (order 10, LSF-coded) plus a pitch-synchronous
excitation model — pulse train + recursive LTP comb + shaped noise + sparse correction pulses —
packed into 12-byte (Tier A, 2400 bps) or 20-byte (Tier B, 4000 bps) frames, two frames per
40 ms superframe.

---

## 1. Format

| | Tier A | Tier B |
|---|---|---|
| rate | 2400 bps | 4000 bps |
| frame | 12 B / 20 ms | 20 B / 20 ms |
| superframe | 24 B / 40 ms | 40 B / 40 ms |
| LSF | 20 bits | 48 bits |
| pitch frac | none (`frac_q8 = 0`) | {-128, 0, +128} (3 bits) |
| phase idx | 3 bits (8) | 4 bits (16) |
| sparse pulses | 1 per frame | 1 per 80-sample half |

Per-frame excitation parameters (both tiers): mode (2 bits, Gray), lag (7 bits, 20..147),
frac (B only), phase_idx, pulse-train gain `pg`, noise gain `ng`, LTP gain `lg`, sparse-pulse
position/amp (sign + magnitude code). LSF indices ride in the superframe's first half only;
the second half reuses them, with intra-superframe LSF interpolation in both directions.

Modes: `SILENCE` (noise gain only, encoder still advances pitch phase with the first candidate
lag so the decoder stays in sync), `VOICED` (pulse + LTP), `MIXED` (pulse + LTP + noise),
`UNVOICED` (pulse + noise). Mode is chosen from the exact Q15 normalized correlation `nc` of the
chosen pitch lag (`>= 0.50` voiced, `>= 0.32` mixed), or silence when frame RMS < 49 (pre-emphasized
domain).

## 2. Decoder (`vox_dec_frame` / `vox_dec_apply`)

- LSF interpolation → `a_mid` (first 80 samples) / `a_cur` (second 80), bandwidth-expanded Q13.
- Excitation: pulse train (phase accumulator advances **every** frame in all modes — sync
  contract), recursive pitch comb with gain inside the recursion, white noise from a xorshift
  PRNG (also advanced every frame), sparse pulses. Excitation is int16-clamped per sample.
- Two-filter synthesis with int16 state, then de-emphasis output filter.
- PLC on erasure: repeat last frame's parameters with `pg`/`lg` decayed by
  `max(0.25, 0.8^run)` and noise boosted by `min(2, 1 + 0.3·run)`; sparse pulses dropped.
- Wire pack/unpack is bit-exact: `unpack(pack(p))` round-trips byte-identically (verified over
  randomized frames, both tiers).

## 3. Encoder (`vox_enc_frame`)

Per 20 ms frame: pre-emphasis → pitch (pick2 rules over squared normalized correlations:
best lag, first lag at 90 % of max, previous-lag continuity, subharmonic preference /, then /3,
low-lag guard; winner's exact `nc` computed once) → LPC analysis (autocorrelation + Q20/int64
Levinson — Q14 was measurably unstable on near-singular frames) → LSF root-finding
(256-step sign scan with direct-table trig + bisection; dense fallback on degenerate frames) →
zero-state response subtraction → candidate search → exact refit → sparse pulses → closed-loop
commit through the mirrored decoder (identical synthesis code path, so encoder/decoder state
cannot drift).

### Candidate search (the expensive part)

For voiced/mixed/unvoiced frames the encoder searches `(lag, frac, phase)` triples:

- Candidate lags: `det_lag x {0.5, 1, 2}` with radii {±1, ±2, ±1} (round-half-even, clamped
  20..147, sorted) — octave-error recovery around the pitch detector.
- **Stage A** (diagonal model): with `h` = zero-state impulse response of `1/A_cur` (truncated
  to 48 taps for scoring), its autocorrelation `hh` and the `err0 x h` correlation `ch` give
  approx Gram/rhs terms per `(lag, frac)`; pulse-train phases are scored by
  `rhs_p^2 / Gpp + rhs_l^2 / Gll` (reciprocal-multiply, no division). First pass scores
  `frac = 0` at all lags and keeps the top-5 lags; second pass scores the other fracs for those
  lags; odd phases are then scored for the top-3 `(lag, frac)` pairs.
- **Stage B**: the top-6 Stage-A triples are scored *exactly* — pulse basis by impulse-response
  superposition, LTP basis by the exact comb fill + `1/A_cur` filtering (2-entry cache in the
  Stage-A scratch buffers), joint gain solve (scaled Gaussian elimination, Q20 multipliers,
  Tikhonov `1074`), direct residual energy.
- **Refit**: the winner is refit sequentially (LTP gain quantized first, exact decoder comb,
  then pulse gain, then noise gain) against exact two-filter responses.
- **Sparse pulses**: greedy per-half search in the speech domain (`find_pulse`, step-2 scan with
  neighbour refinement) on the residual the decoder would produce.

Silence keeps the first candidate (all score identically; preserves float-prototype parity of
the phase advance).

## 4. Measured quality (clean channel)

New reference corpus (female 12 s / male 10 s, 8 kHz, 300–3400 Hz): PESQ (ITU P.862 NB, mapped
(raw)) / STOI.

| | Tier A | Tier B |
|---|---|---|
| female | 1.18 (1.10) / 0.426 | 1.33 (1.52) / 0.612 |
| male | 1.14 (0.88) / 0.465 | 1.25 (1.30) / 0.576 |

Channel stress, Tier B (same corpus): BER 1 % → −0.08 PESQ; 10 % frame drop → −0.12; combined
BER 0.1 % + drop 2 % → −0.04. Degradation is graceful; PLC covers erasures.

For calibration on the same corpus, Codec2 3200 measures F 2.58/STOI 0.823, M 3.14/0.859 —
this codec trades quality for a much smaller, division-light M0+ footprint (see §5); it is a
robustness-first 2400/4000 bps design, not a Codec2 competitor at equal rate.

## 5. Measured cost (PY32F071-class, Unicorn thumbv6m instruction counts)

Per 20 ms frame, encoder includes the mirrored-decoder state update.

| path | insns/frame | @48 MHz | @72 MHz |
|---|---|---|---|
| decoder | 47,700 | 0.99 ms | — |
| encoder, female speech (avg) | 898,000 (B) / 836,000 (A) | 18.7 / 17.4 ms | — |
| encoder, male speech (corpus mean) | 1,205,000 (B) | 25.1 ms | 16.7 ms |
| encoder, loud sustained vowel (worst 5-frame avg) | 1,425,000 (B) | 29.7 ms | 19.8 ms |

Consequences: the **decoder fits 48 MHz easily**. The **encoder fits 48 MHz for female speech**
on average but **requires the 72 MHz overclock profile** (`overclock_72mhz` in `farad.toml`)
for sustained male speech; at 72 MHz mean load is 84 % of one frame budget with worst-case
5-frame bursts at ~99 %, so the TX path should carry a small (≥60 ms) audio FIFO and drain
during unvoiced/silence frames, which cost 3–5× less than voiced frames.

Sizes: `vox_enc_t` 5376 B (includes the mirrored decoder), `vox_dec_t` 1744 B; encoder stack
peak ≈ 6.3 KB, decoder ≈ 2.3 KB (bench harness includes its own frames). Code size: 25,160 B
at `-Os`/`-Oz` — **build the codec -Os or -Oz** (at -O2 it is 67.5 KB and will not fit the
release-flash budget). Undefined symbols are only the standard `__aeabi_*` runtime helpers
(div/lmul/memcpy) supplied by compiler-rt; there are no other dependencies and no heap.

## 6. API

```c
void vox_enc_init(vox_enc_t *st, vox_tier_t tier);   /* VOX_TIER_A / VOX_TIER_B */
void vox_dec_init(vox_dec_t *st, vox_tier_t tier);
/* Returns 1 when a superframe is complete in wire_out (every second frame). */
int  vox_enc_frame(vox_enc_t *st, const int16_t pcm[160],
                   uint8_t *wire_out, vox_params_t *params_out);
int  vox_dec_frame(vox_dec_t *st, const uint8_t *wire, int erasure,
                   int16_t out_pcm[160]);
int  vox_bytes_per_superframe(vox_tier_t tier);      /* 24 / 40 */
size_t vox_enc_state_bytes(void);                     /* 5376 */
size_t vox_dec_state_bytes(void);                     /* 1744 */
```

`vox_params_t` is the wire-domain parameter struct (LSF indices, lag/frac/phase, gain indices,
sparse pulses); `vox_pack_superframe` / `vox_unpack_superframe` convert between parameter pairs
and wire bytes. The decoder's PRNG and pulse-phase state advance on every frame regardless of
mode or erasure — packet loss therefore costs concealment quality, not synchronization.
