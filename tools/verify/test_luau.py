"""Unit and integration tests for Farad's typed Luau SDK compiler (`tools/luau_krx.py`)."""

from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

TOOLS_DIR = Path(__file__).resolve().parent.parent
REPO_ROOT = TOOLS_DIR.parent
SDK_C_DIR = REPO_ROOT / "sdk" / "c"
if str(TOOLS_DIR) not in sys.path:
    sys.path.insert(0, str(TOOLS_DIR))

import audit_krx  # noqa: E402
import luau_krx  # noqa: E402

HOST_SHIM_H = r"""
#ifndef KRX_HOST_SHIM_H
#define KRX_HOST_SHIM_H
#include <stdint.h>
#include <string.h>
#include <stdio.h>
#include <krx_ops.h>

typedef uint8_t  u8;
typedef int8_t   i8;
typedef int16_t  i16;
typedef uint16_t u16;
typedef int32_t  i32;
typedef uint32_t u32;

#define KRX_OP_START  0u
#define KRX_OP_EVENT  1u
#define KRX_OP_RENDER 2u
#define KRX_OP_EXIT   3u

#define COLOR_CLEAR   0u
#define COLOR_FILL    1u
#define COLOR_INVERT  2u

#define KRX_FONT_TOMTHUMB 0u
#define KRX_FONT_MUMATRIX 1u
#define KRX_ALIGN_LEFT    0u
#define KRX_ALIGN_CENTER  1u
#define KRX_ALIGN_RIGHT   2u

#define KRX_EV_NONE    0u
#define KRX_EV_KEY     1u
#define KRX_EV_ENCODER 2u
#define KRX_EV_TICK    3u
#define KRX_EV_MODAL   7u
#define KRX_EV_IPC     8u

enum {
    KEY_PTT = 0, KEY_SIDE1 = 1, KEY_SIDE2 = 2, KEY_UP = 3, KEY_DOWN = 4,
    KEY_MENU = 5, KEY_EXIT = 6, KEY_F = 7,
    KEY_SIDE3 = 20, KEY_AB = 21, KEY_VM = 22, KEY_BAND = 23
};

typedef u32 (*KernCallFn)(u32 op, uintptr_t a0, uintptr_t a1, uintptr_t a2);
typedef struct { u32 abi_version; u16 table_size; u16 _pad0; u32 granted_caps; KernCallFn call; } KrxApiTable;
typedef struct __attribute__((packed)) { u8 kind; u8 key; u8 flags; u8 reserved; u32 payload; } KrxEvent;
typedef struct { u32 rx_frequency_hz; u32 tx_frequency_hz; u8 rest[56]; } KrxChannel;
typedef struct { i16* out_rssi; u32 start_hz; u32 step_hz; u16 count; u16 _pad; } KrxSweepReq;
typedef struct { const u8* tx; u8* rx; u32 addr; u16 tx_len; u16 rx_len; } KrxBusReq;

static inline u32 krx_call(const KrxApiTable* api, u32 op, uintptr_t a0, uintptr_t a1, uintptr_t a2) { return api->call(op, a0, a1, a2); }
static inline u16 krx_strlen(const char* s) { u16 n = 0u; while (s[n]) n++; return n; }
static inline void krx_clear(const KrxApiTable* api) { krx_call(api, OP_GFX_DRAW, SUB_GFX_DRAW_CLEAR, 0, 0); }
static inline void krx_commit_frame(const KrxApiTable* api) { krx_call(api, OP_GFX_DRAW, SUB_GFX_DRAW_COMMIT, 0, 0); }
static inline void krx_draw_pixel(const KrxApiTable* api, i16 x, i16 y, u8 c) { krx_call(api, OP_GFX_DRAW, SUB_GFX_DRAW_FILL_RECT, (uintptr_t)x, (uintptr_t)((y << 8) | c)); }
static inline void krx_draw_str_align(const KrxApiTable* api, i16 x, i16 y, const u8* t, u16 l, u8 f, u8 c, u8 a) { (void)x;(void)y;(void)f;(void)c;(void)a; krx_call(api, OP_GFX_TEXT, (uintptr_t)t, l, 0); }
static inline void krx_ui_show_toast(const KrxApiTable* api, const u8* m, u8 l, u16 d) { krx_call(api, OP_UI_MODAL, SUB_UI_MODAL_TOAST, (uintptr_t)m, ((uintptr_t)l) | ((uintptr_t)d << 16)); }
static inline void krx_ui_draw_s_meter(const KrxApiTable* api, i16 x, i16 y, i16 r, u8 s) { (void)x;(void)y;(void)s; krx_call(api, OP_UI_WIDGET, 6, (uintptr_t)(u16)r, 0); }
static inline void krx_ui_draw_progress_bar(const KrxApiTable* api, i16 x, i16 y, u8 w, u8 h, u8 p, u8 s) { (void)x;(void)y;(void)w;(void)h;(void)s; krx_call(api, OP_UI_WIDGET, 5, p, 0); }
static inline u8 krx_draw_rounded_box(const KrxApiTable* api, u8 x, u8 y, u8 w, u8 h) { (void)x;(void)y;(void)w;(void)h; return (u8)krx_call(api, OP_UI_WIDGET, 2, 0, 0); }
static inline void krx_ui_draw_battery(const KrxApiTable* api, i16 x, i16 y, u8 p, u8 c) { (void)x;(void)y; krx_call(api, OP_UI_WIDGET, 14, p, c); }
static inline void krx_play_beep(const KrxApiTable* api, u8 id) { krx_call(api, OP_AUD, SUB_AUD_BEEP, id, 0); }
static inline void krx_play_tone(const KrxApiTable* api, u16 f, u16 d) { krx_call(api, OP_AUD, SUB_AUD_TONE, f, d); }
static inline void krx_play_dac_tone(const KrxApiTable* api, u16 f, u16 d) { krx_call(api, OP_AUD, SUB_AUD_DAC_TONE, f, d); }
static inline u8 krx_rf_tune(const KrxApiTable* api, u32 f, u8 bw, u32 st) { return (u8)krx_call(api, OP_RF_TUNE, f, bw, st); }
static inline i32 krx_vfo_get(const KrxApiTable* api, u8 s, KrxChannel* o) { return (i32)krx_call(api, OP_RF_VFO, SUB_RF_VFO_GET_CHANNEL, s, (uintptr_t)o); }
static inline u8 krx_vfo_set(const KrxApiTable* api, u8 s, u16 m, const KrxChannel* c) { (void)m; return (u8)krx_call(api, OP_RF_VFO, SUB_RF_VFO_SET_CHANNEL, s, (uintptr_t)c); }
static inline u8 krx_fs_exists(const KrxApiTable* api, const u8* p, u8 n) { return (u8)krx_call(api, OP_FS_META, SUB_FS_META_EXISTS, (uintptr_t)p, n); }
static inline u32 krx_fs_size(const KrxApiTable* api, const u8* p, u8 n) { return krx_call(api, OP_FS_META, SUB_FS_META_SIZE, (uintptr_t)p, n); }
static inline u8 krx_fs_remove(const KrxApiTable* api, const u8* p, u8 n) { return (u8)krx_call(api, OP_FS_META, SUB_FS_META_REMOVE, (uintptr_t)p, n); }
static inline u8 krx_fs_mkdir(const KrxApiTable* api, const u8* p, u8 n) { return (u8)krx_call(api, OP_FS_META, SUB_FS_META_MKDIR, (uintptr_t)p, n); }
static inline u8 krx_fs_write(const KrxApiTable* api, const u8* p, u8 pn, const u8* d, u16 dn) { (void)pn; return (u8)krx_call(api, OP_FS_WRITE, (uintptr_t)p, (uintptr_t)d, dn); }
static inline u8 krx_fs_append(const KrxApiTable* api, const u8* p, u8 pn, const u8* d, u16 dn) { (void)p;(void)pn; return (u8)krx_call(api, OP_FS_WRITE, SUB_FS_WRITE_APPEND, (uintptr_t)d, dn); }
static inline u16 krx_fs_read(const KrxApiTable* api, const u8* p, u8 pn, u8* b, u16 bn) { (void)p;(void)pn; return (u16)krx_call(api, OP_FS_READ, (uintptr_t)b, bn, 0); }
static inline u8 krx_poll_key(const KrxApiTable* api) { return (u8)krx_call(api, OP_IO_KEY, SUB_IO_KEY_POLL, 0, 0); }
static inline u32 krx_key_matrix(const KrxApiTable* api) { return krx_call(api, OP_IO_KEY, SUB_IO_KEY_MATRIX, 0, 0); }
static inline u16 krx_serial_write(const KrxApiTable* api, const u8* d, u16 l) { return (u16)krx_call(api, OP_IO_SERIAL, SUB_IO_SERIAL_WRITE, (uintptr_t)d, l); }
static inline u32 krx_ticks_ms(const KrxApiTable* api) { return krx_call(api, OP_SYS_PROP, KRX_PROP_TICKS_MS, 0, 0); }
static inline u32 krx_udivmod(const KrxApiTable* api, u32 n, u32 d, u32* r) { (void)api; if (!d) return 0xFFFFFFFFu; if (r) *r = n % d; return n / d; }
static inline u32 krx_uptime_secs(const KrxApiTable* api) { return krx_udivmod(api, krx_ticks_ms(api), 1000u, (u32*)0); }
static inline u8 krx_prop_get(const KrxApiTable* api, u8 id) { return (u8)krx_call(api, OP_SYS_PROP, id, 0, 0); }
static inline u8 krx_prop_set(const KrxApiTable* api, u8 id, u8 v) { return (u8)krx_call(api, OP_SYS_PROP, (1u << 16) | id, v, 0); }
static inline u32 krx_prop_get32(const KrxApiTable* api, u8 id) { return krx_call(api, OP_SYS_PROP, id, 0, 0); }
static inline u8 krx_sys_flush_config(const KrxApiTable* api) { return (u8)krx_call(api, OP_SYS_QUERY, SUB_SYS_QUERY_FLUSH, 0, 0); }
static inline u8 krx_ipc_send_str(const KrxApiTable* api, u8 p, const char* s) { return (u8)krx_call(api, OP_IPC, SUB_IPC_SEND, p, (uintptr_t)s); }
#endif
"""

FULL_APP = """--!strict
local freq_a: u32 = 145500000
local freq_b: u32 = 433500000
local peak_rssi: i32 = -120
local scan_count: number = 0
local bins: i16[8]
local scratch: u8[16]

local function compute_step(base: number, mult: number): number
    local s: number = math.clamp(base * mult, 2500, 25000)
    return math.abs(s)
end

local function sum_bins(n: number): number
    local acc: number = 0
    local i: number = 0
    while i < n do
        if i == 3 then
            i += 1
            continue
        end
        acc += bins[i]
        i += 1
    end
    return acc
end

function on_start()
    krx.rf.vfo_set_freq_hz(0, freq_a)
    krx.rf.vfo_set_freq_hz(1, freq_b)
    krx.rf.tune_hz(freq_a, 1, compute_step(6250, 2))
    krx.rf.set_squelch(3)
    krx.audio.beep(1)
    krx.audio.tone(1000, 40)
    krx.audio.dac_tone(800, 25)
    krx.audio.rx_dma_start(12000)
    krx.audio.rx_dma_stop()
    krx.fs.mkdir("/user/luau")
    krx.fs.write_str("/user/luau/state.txt", "FARAD")
    krx.sys.ipc_send_str(1, "READY")
    krx.sys.print("LUAU_BOOT_OK")
end

function on_event(ev: KrxEvent): number
    if ev.kind == krx.sys.EV_KEY then
        if ev.key == krx.sys.KEY_UP then
            freq_a += compute_step(6250, 2)
            krx.rf.tune_hz(freq_a)
            krx.ui.toast("UP", 300)
            return 1
        elseif ev.key == krx.sys.KEY_BAND then
            local n: number = krx.rf.sweep(144000000, 25000, bins, 8)
            scan_count += n
            local idx: number = 0
            repeat
                if bins[idx] > peak_rssi then peak_rssi = bins[idx] end
                idx += 1
            until idx >= 8
            local mask: number = bit32.bor(bit32.lshift(1, 3), bit32.band(0xFF, 0x05))
            scratch[0] = bit32.bxor(mask, 0x0F)
            return sum_bins(8)
        elseif ev.key == krx.sys.KEY_EXIT then
            return 2
        end
    end
    return 0
end

function on_render()
    krx.gfx.clear()
    krx.ui.rounded_box(0, 0, 128, 64)
    krx.gfx.text(4, 4, "FARAD LUAU", krx.gfx.FONT_MUMATRIX, krx.gfx.COLOR_FILL, krx.gfx.ALIGN_LEFT)
    krx.gfx.text_num(124, 4, peak_rssi, krx.gfx.FONT_TOMTHUMB, krx.gfx.COLOR_FILL, krx.gfx.ALIGN_RIGHT)
    krx.ui.s_meter(4, 20, krx.rf.rssi_dbm())
    krx.ui.progress(4, 34, 120, 8, math.min(100, scan_count * 10))
    krx.ui.battery(104, 52, krx.sys.prop_get(krx.sys.PROP_BAT_PCT), 0)
    for x = 4, 20, 4 do
        krx.gfx.pixel(x, 54, krx.gfx.COLOR_FILL)
    end
    krx.gfx.commit()
end

function on_exit()
    krx.sys.flush_config()
end
"""

FULL_HARNESS_C = r"""
#include <assert.h>
#include <stdio.h>
#include <string.h>

extern u32 krx_entry(u32 op, const KrxApiTable* api, void* param);
static u32 g_vfo[2] = { 145000000u, 430000000u };
static u32 g_tune = 0, g_sql = 0, g_beep = 0, g_tone = 0, g_dac = 0, g_dma_s = 0, g_dma_e = 0;
static u32 g_mkdir = 0, g_write = 0, g_ipc = 0, g_ser = 0, g_toast = 0, g_commit = 0, g_txt = 0, g_flush = 0;
static char g_last_text[32];

static u32 mock_call(u32 op, uintptr_t a0, uintptr_t a1, uintptr_t a2) {
    if (op == OP_RF_TUNE) { g_tune = (u32)a0; return 0u; }
    if (op == OP_RF_VFO && a0 == SUB_RF_VFO_GET_CHANNEL) {
        KrxChannel* ch = (KrxChannel*)a2; memset(ch, 0, sizeof(*ch)); ch->rx_frequency_hz = g_vfo[a1 & 1u]; return 0u;
    }
    if (op == OP_RF_VFO && a0 == SUB_RF_VFO_SET_CHANNEL) { g_vfo[a1 & 1u] = ((const KrxChannel*)a2)->rx_frequency_hz; return 0u; }
    if (op == OP_RF_BULK && a0 == SUB_RF_BULK_SWEEP) {
        KrxSweepReq* r = (KrxSweepReq*)a1;
        for (u16 i = 0; i < r->count; i++) r->out_rssi[i] = (i16)(-100 + (i16)(i * 5));
        return r->count;
    }
    if (op == OP_AUD) {
        if (a0 == SUB_AUD_BEEP) g_beep++; else if (a0 == SUB_AUD_TONE) g_tone++;
        else if (a0 == SUB_AUD_DAC_TONE) g_dac++; else if (a0 == SUB_AUD_RX_DMA_START) g_dma_s++;
        else if (a0 == SUB_AUD_RX_DMA_STOP) g_dma_e++;
        return 0u;
    }
    if (op == OP_FS_META && a0 == SUB_FS_META_MKDIR) { g_mkdir++; return 1u; }
    if (op == OP_FS_WRITE) { g_write++; return 1u; }
    if (op == OP_IPC && a0 == SUB_IPC_SEND) { g_ipc++; return 1u; }
    if (op == OP_IO_SERIAL && a0 == SUB_IO_SERIAL_WRITE) { g_ser++; return (u32)a2; }
    if (op == OP_UI_MODAL && a0 == SUB_UI_MODAL_TOAST) { g_toast++; return 0u; }
    if (op == OP_GFX_DRAW && a0 == SUB_GFX_DRAW_COMMIT) { g_commit++; return 0u; }
    if (op == OP_GFX_TEXT) {
        g_txt++; size_t n = a1 < sizeof(g_last_text) - 1 ? a1 : sizeof(g_last_text) - 1;
        memcpy(g_last_text, (const void*)a0, n); g_last_text[n] = '\0'; return 0u;
    }
    if (op == OP_SYS_PROP) {
        if ((a0 >> 16) == 1u && (a0 & 0xFFu) == KRX_PROP_RF_SQUELCH) { g_sql = (u32)a1; return 0u; }
        if (a0 == KRX_PROP_RF_RSSI) return (u32)(i32)(-75);
        if (a0 == KRX_PROP_BATT_PCT) return 88u;
    }
    if (op == OP_SYS_QUERY && a0 == SUB_SYS_QUERY_FLUSH) { g_flush++; return 1u; }
    return 0u;
}

int main(void) {
    KrxApiTable api = { 5u << 16, sizeof(KrxApiTable), 0u, 0xFFFFFFFFu, mock_call };
    krx_entry(KRX_OP_START, &api, NULL);
    assert(g_vfo[0] == 145500000u && g_vfo[1] == 433500000u && g_tune == 145500000u && g_sql == 3u);
    assert(g_beep == 1u && g_tone == 1u && g_dac == 1u && g_dma_s == 1u && g_dma_e == 1u);
    assert(g_mkdir == 1u && g_write == 1u && g_ipc == 1u && g_ser == 1u);

    KrxEvent ev_up = { KRX_EV_KEY, KEY_UP, 0u, 0u, 0u };
    assert(krx_entry(KRX_OP_EVENT, &api, &ev_up) == 1u && g_tune == 145512500u && g_toast == 1u);

    KrxEvent ev_band = { KRX_EV_KEY, KEY_BAND, 0u, 0u, 0u };
    assert((i32)krx_entry(KRX_OP_EVENT, &api, &ev_band) == -575);

    krx_entry(KRX_OP_RENDER, &api, NULL);
    assert(g_commit == 1u && g_txt == 2u && strcmp(g_last_text, "-65") == 0);

    krx_entry(KRX_OP_EXIT, &api, NULL);
    assert(g_flush == 1u);
    return 0;
}
"""


class TestLuauSdk(unittest.TestCase):
    def test_transpiler_edge_cases(self) -> None:
        src = 'function on_render()\n    krx.gfx.text(0, 0, "not true and false ~= or")\nend\n'
        c_code = luau_krx.transpile_luau_to_c(src)
        self.assertIn('"not true and false ~= or"', c_code)

        with self.assertRaisesRegex(ValueError, "Unknown or unsupported KRX API"):
            luau_krx.transpile_luau_to_c("function on_start()\n    krx.rf.nonexistent(1)\nend\n")
        with self.assertRaisesRegex(ValueError, "out of bounds"):
            luau_krx.transpile_luau_to_c("local bad: u8[0]\n")
        with self.assertRaisesRegex(ValueError, "out of bounds"):
            luau_krx.transpile_luau_to_c("local huge: u32[2048]\n")
        with self.assertRaisesRegex(ValueError, "Unclosed Luau block"):
            luau_krx.transpile_luau_to_c("function on_start()\n    if true then\n        krx.gfx.clear()\nend\n")
        with self.assertRaisesRegex(ValueError, "Unexpected `end`"):
            luau_krx.transpile_luau_to_c("end\n")

    @unittest.skipUnless(shutil.which("arm-none-eabi-gcc") and shutil.which("gcc"), "ARM/host GCC required")
    def test_multi_arch_compile_host_exec_and_pkg_pack(self) -> None:
        c_code = luau_krx.transpile_luau_to_c(FULL_APP)
        with tempfile.TemporaryDirectory() as tmp:
            sz_v6m = luau_krx.compile_c_to_thumb_bin(c_code, os.path.join(tmp, "v6m.bin"), arch="thumbv6m")
            sz_v7m = luau_krx.compile_c_to_thumb_bin(c_code, os.path.join(tmp, "v7m.bin"), arch="thumbv7m")
            self.assertTrue(100 < sz_v6m < 4096)
            self.assertTrue(100 < sz_v7m < 4096)

            Path(tmp, "krx_host_shim.h").write_text(HOST_SHIM_H, encoding="utf-8")
            host_c = os.path.join(tmp, "host.c")
            Path(host_c).write_text(c_code + "\n" + FULL_HARNESS_C, encoding="utf-8")
            exe = os.path.join(tmp, "luau_host")
            subprocess.run(
                ["gcc", "-DKRX_HOST_TEST", "-Wall", "-Wextra", "-Werror", "-Wno-unused-function",
                 "-I", tmp, "-I", str(SDK_C_DIR), host_c, "-o", exe],
                check=True,
            )
            subprocess.run([exe], check=True)

            # One-step Luau -> verified, signed, ISA-tagged .pkg -> audited
            for arch in ("thumbv6m", "thumbv7m"):
                pkg = os.path.join(tmp, f"app_{arch}.pkg")
                rep = luau_krx.compile_and_pack_pkg(
                    FULL_APP, pkg, name=f"Luau_{arch}", arch=arch, caps="DISPLAY_DIRECT|KEYPAD", sign=True
                )
                self.assertEqual(rep["arch_name"], arch)
                self.assertTrue(rep["seal_valid"])
                aud = audit_krx.audit_file(pkg)
                self.assertTrue(aud.valid and aud.signed)
                self.assertEqual(aud.arch, arch)


if __name__ == "__main__":
    unittest.main()
