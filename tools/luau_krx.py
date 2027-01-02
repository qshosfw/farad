#!/usr/bin/env python3
"""
luau_krx.py — Zero-GC Typed Luau (`--!strict`) to PIC C (`sdk/c/krx.h`) Multi-Arch AOT Compiler.

Lowers `--!strict` typed Luau directly against Farad's canonical `sdk/c/krx.h` (ABI v5),
supporting:
  - Lifecycle hooks: `on_start`, `on_event`, `on_render`, `on_exit`
  - User-defined typed helper functions (`local function f(a: number): number ... end`)
  - Control flow: `if`/`elseif`/`else`, `for i = a, b[, step] do`, `while cond do`,
    `repeat ... until cond`, `break`, `continue`
  - Fixed-size zero-heap typed arrays (`local buf: u8[64]`, `local bins: i16[32]`)
  - Intrinsics: `bit32.{band,bor,bxor,bnot,lshift,rshift,arshift,btest}` and
    `math.{abs,min,max,clamp,floor}`
  - Full 7-domain ABI v5 interfacing: `krx.{gfx,ui,rf,audio,fs,io,sys}.*`
  - Multi-arch compilation:
      * `--arch thumbv6m`  (default — Universal Cortex-M0+ Thumb-1 PIC; runs on M0+, M3, M4F)
      * `--arch thumbv7m`  (Cortex-M3 TK11 fast path: hardware UDIV/SDIV/SMULL/MLA)
      * `--arch thumbv7em` (Cortex-M4F DSP/FPU)

Usage:
  python3 tools/luau_krx.py input.luau -o output.c
  python3 tools/luau_krx.py input.luau --arch thumbv6m --compile-bin output.bin
  python3 tools/luau_krx.py input.luau --arch thumbv7m --compile-bin output_tk11.bin
"""

import argparse
import os
import re
import subprocess
import tempfile

REPO_ROOT = os.path.abspath(os.path.join(os.path.dirname(__file__), ".."))
SDK_DIR = os.path.join(REPO_ROOT, "sdk")

TYPE_MAP = {
    "number": "i32",
    "u32": "u32",
    "i32": "i32",
    "u16": "u16",
    "i16": "i16",
    "u8": "u8",
    "i8": "i8",
    "boolean": "u8",
    "void": "void",
}

ARCH_FLAGS = {
    "thumbv6m": ["-mthumb", "-mcpu=cortex-m0plus"],
    "thumbv7m": ["-mthumb", "-mcpu=cortex-m3"],
    "thumbv7em": ["-mthumb", "-mcpu=cortex-m4"],
}

CONST_MAP = {
    "krx.gfx.COLOR_CLEAR": "COLOR_CLEAR",
    "krx.gfx.COLOR_FILL": "COLOR_FILL",
    "krx.gfx.COLOR_INVERT": "COLOR_INVERT",
    "krx.gfx.FONT_TOMTHUMB": "KRX_FONT_TOMTHUMB",
    "krx.gfx.FONT_MUMATRIX": "KRX_FONT_MUMATRIX",
    "krx.gfx.ALIGN_LEFT": "KRX_ALIGN_LEFT",
    "krx.gfx.ALIGN_CENTER": "KRX_ALIGN_CENTER",
    "krx.gfx.ALIGN_RIGHT": "KRX_ALIGN_RIGHT",
    "krx.sys.EV_NONE": "KRX_EV_NONE",
    "krx.sys.EV_KEY": "KRX_EV_KEY",
    "krx.sys.EV_ENCODER": "KRX_EV_ENCODER",
    "krx.sys.EV_TICK": "KRX_EV_TICK",
    "krx.sys.EV_MODAL": "KRX_EV_MODAL",
    "krx.sys.EV_IPC": "KRX_EV_IPC",
    "krx.sys.KEY_PTT": "KEY_PTT",
    "krx.sys.KEY_SIDE1": "KEY_SIDE1",
    "krx.sys.KEY_SIDE2": "KEY_SIDE2",
    "krx.sys.KEY_UP": "KEY_UP",
    "krx.sys.KEY_DOWN": "KEY_DOWN",
    "krx.sys.KEY_MENU": "KEY_MENU",
    "krx.sys.KEY_EXIT": "KEY_EXIT",
    "krx.sys.KEY_F": "KEY_F",
    "krx.sys.KEY_SIDE3": "KEY_SIDE3",
    "krx.sys.KEY_AB": "KEY_AB",
    "krx.sys.KEY_VM": "KEY_VM",
    "krx.sys.KEY_BAND": "KEY_BAND",
    "krx.sys.PROP_TICKS_MS": "KRX_PROP_TICKS_MS",
    "krx.sys.PROP_RSSI_DBM": "KRX_PROP_RF_RSSI",
    "krx.sys.PROP_RF_RSSI": "KRX_PROP_RF_RSSI",
    "krx.sys.PROP_SQUELCH": "KRX_PROP_RF_SQUELCH",
    "krx.sys.PROP_RF_SQUELCH": "KRX_PROP_RF_SQUELCH",
    "krx.sys.PROP_SQUELCH_OPEN": "KRX_PROP_RF_CARRIER",
    "krx.sys.PROP_RF_CARRIER": "KRX_PROP_RF_CARRIER",
    "krx.sys.PROP_BAT_PCT": "KRX_PROP_BATT_PCT",
    "krx.sys.PROP_BATT_PCT": "KRX_PROP_BATT_PCT",
    "krx.sys.PROP_BAT_MV": "KRX_PROP_BATT_MV",
    "krx.sys.PROP_BATT_MV": "KRX_PROP_BATT_MV",
    "krx.sys.PROP_MCU_TEMP": "KRX_PROP_MCU_TEMP",
    "krx.sys.PROP_CPU_HZ": "KRX_PROP_CPU_HZ",
}


def split_args(arg_str: str) -> list[str]:
    args, cur, depth, in_str = [], [], 0, False
    i = 0
    while i < len(arg_str):
        ch = arg_str[i]
        if ch == '"' and (i == 0 or arg_str[i - 1] != "\\"):
            in_str = not in_str
            cur.append(ch)
        elif not in_str and ch in "([":
            depth += 1
            cur.append(ch)
        elif not in_str and ch in ")]":
            depth -= 1
            cur.append(ch)
        elif not in_str and depth == 0 and ch == ",":
            args.append("".join(cur).strip())
            cur = []
        else:
            cur.append(ch)
        i += 1
    tail = "".join(cur).strip()
    if tail:
        args.append(tail)
    return args


def c_str_and_len(expr: str) -> tuple[str, str]:
    expr = expr.strip()
    if expr.startswith('"') and expr.endswith('"'):
        raw = bytes(expr[1:-1], "utf-8").decode("unicode_escape")
        return f"(const u8*){expr}", f"{len(raw.encode('utf-8'))}u"
    return f"(const u8*)({expr})", f"krx_strlen((const char*)({expr}))"


def _replace_call(src: str, name: str, builder) -> str:
    """Balanced-parenthesis function-call rewriter (handles nested calls cleanly)."""
    pat = re.compile(rf"\b{re.escape(name)}\s*\(")
    out = []
    pos = 0
    while True:
        m = pat.search(src, pos)
        if not m:
            out.append(src[pos:])
            break
        out.append(src[pos:m.start()])
        i = m.end()
        depth = 1
        in_str = False
        while i < len(src) and depth > 0:
            ch = src[i]
            if ch == '"' and (i == 0 or src[i - 1] != "\\"):
                in_str = not in_str
            elif not in_str and ch == "(":
                depth += 1
            elif not in_str and ch == ")":
                depth -= 1
            i += 1
        if depth != 0:
            raise ValueError(f"Unbalanced parentheses in call to {name}")
        inner = src[m.end():i - 1]
        args = split_args(inner)
        out.append(builder(args))
        pos = i
    return "".join(out)


def _mask_strings(src: str) -> tuple[str, list[str]]:
    """Replace double-quoted string literals with placeholders so token rewrites never touch them."""
    lits: list[str] = []
    out: list[str] = []
    i = 0
    while i < len(src):
        if src[i] == '"':
            j = i + 1
            while j < len(src):
                if src[j] == "\\" and j + 1 < len(src):
                    j += 2
                    continue
                if src[j] == '"':
                    j += 1
                    break
                j += 1
            idx = len(lits)
            lits.append(src[i:j])
            out.append(f"__LUAU_STR_{idx}__")
            i = j
        else:
            out.append(src[i])
            i += 1
    return "".join(out), lits


def _unmask_strings(src: str, lits: list[str]) -> str:
    for idx, lit in enumerate(lits):
        src = src.replace(f"__LUAU_STR_{idx}__", lit)
    return src


def translate_expr(expr: str, ev_var: str | None, user_fns: set[str] | None = None) -> str:
    s, lits = _mask_strings(expr.strip())
    for k, v in CONST_MAP.items():
        s = s.replace(k, v)
    s = re.sub(r"\btrue\b", "1u", s)
    s = re.sub(r"\bfalse\b", "0u", s)
    s = s.replace("~=", "!=")
    s = re.sub(r"\band\b", "&&", s)
    s = re.sub(r"\bor\b", "||", s)
    s = re.sub(r"\bnot\s+", "!", s)

    if ev_var:
        s = re.sub(rf"\b{re.escape(ev_var)}\.(kind|key|flags|payload)\b", rf"{ev_var}->\1", s)
    s = _unmask_strings(s, lits)

    # Recursively lower nested intrinsics & krx.* expression calls (2 passes handles nesting).
    for _ in range(3):
        prev = s
        # bit32 intrinsics
        s = _replace_call(s, "bit32.band", lambda a: f"((i32)((u32)({a[0]}) & (u32)({a[1]})))")
        s = _replace_call(s, "bit32.bor", lambda a: f"((i32)((u32)({a[0]}) | (u32)({a[1]})))")
        s = _replace_call(s, "bit32.bxor", lambda a: f"((i32)((u32)({a[0]}) ^ (u32)({a[1]})))")
        s = _replace_call(s, "bit32.bnot", lambda a: f"((i32)(~(u32)({a[0]})))")
        s = _replace_call(s, "bit32.lshift", lambda a: f"((i32)((u32)({a[0]}) << (u32)({a[1]})))")
        s = _replace_call(s, "bit32.rshift", lambda a: f"((i32)((u32)({a[0]}) >> (u32)({a[1]})))")
        s = _replace_call(s, "bit32.arshift", lambda a: f"((i32)(((i32)({a[0]})) >> (u32)({a[1]})))")
        s = _replace_call(s, "bit32.btest", lambda a: f"((u8)(((u32)({a[0]}) & (u32)({a[1]})) != 0u))")

        # math intrinsics
        s = _replace_call(s, "math.abs", lambda a: f"luau_abs((i32)({a[0]}))")
        s = _replace_call(s, "math.min", lambda a: f"luau_min((i32)({a[0]}), (i32)({a[1]}))")
        s = _replace_call(s, "math.max", lambda a: f"luau_max((i32)({a[0]}), (i32)({a[1]}))")
        s = _replace_call(s, "math.clamp", lambda a: f"luau_clamp((i32)({a[0]}), (i32)({a[1]}), (i32)({a[2]}))")
        s = _replace_call(s, "math.floor", lambda a: f"((i32)({a[0]}))")

        # krx.sys expressions
        s = _replace_call(s, "krx.sys.ticks_ms", lambda _: "((i32)krx_ticks_ms(api))")
        s = _replace_call(s, "krx.sys.uptime_secs", lambda _: "((i32)krx_uptime_secs(api))")
        s = _replace_call(s, "krx.sys.prop_get", lambda a: f"((i32)krx_prop_get(api, (u8)({a[0]})))")
        s = _replace_call(s, "krx.sys.prop_set", lambda a: f"((i32)krx_prop_set(api, (u8)({a[0]}), (u8)({a[1]})))")
        s = _replace_call(s, "krx.sys.prop_get32", lambda a: f"((i32)krx_prop_get32(api, (u8)({a[0]})))")
        s = _replace_call(s, "krx.sys.prop_set32", lambda a: f"((i32)krx_prop_set32(api, (u8)({a[0]}), (u32)({a[1]})))")
        s = _replace_call(s, "krx.sys.pref_set", lambda a: f"((i32)krx_pref_set(api, (u8)({a[0]}), (u8)({a[1]})))")
        s = _replace_call(s, "krx.sys.udiv", lambda a: f"((i32)krx_udivmod(api, (u32)({a[0]}), (u32)({a[1]}), (u32*)0))")
        s = _replace_call(s, "krx.sys.umod", lambda a: f"luau_umod(api, (u32)({a[0]}), (u32)({a[1]}))")
        s = _replace_call(s, "krx.sys.rand32", lambda _: "((i32)krx_sys_rand32(api))")
        s = _replace_call(s, "krx.sys.cpu_freq_hz", lambda _: "((i32)krx_sys_cpu_freq_hz(api))")
        s = _replace_call(s, "krx.sys.stack_free", lambda _: "((i32)krx_sys_stack_free(api))")
        s = _replace_call(s, "krx.sys.os_version", lambda _: "((i32)krx_sys_os_version(api))")
        s = _replace_call(s, "krx.sys.has_cap", lambda a: f"((u8)((api->granted_caps & (1u << (u32)({a[0]}))) != 0u))")
        s = _replace_call(s, "krx.sys.flush_config", lambda _: "((u8)krx_sys_flush_config(api))")
        s = _replace_call(s, "krx.sys.ipc_send_str", lambda a: f"((u8)krx_ipc_send_str(api, (u8)({a[0]}), (const char*)({a[1]})))")

        # krx.rf expressions
        s = _replace_call(
            s, "krx.rf.tune_hz",
            lambda a: f"((i32)krx_rf_tune(api, (u32)({a[0]}), (u8)({a[1] if len(a) > 1 else '0u'}), (u32)({a[2] if len(a) > 2 else '12500u'})))",
        )
        s = _replace_call(s, "krx.rf.get_freq_hz", lambda _: "((i32)krx_rf_get_freq(api))")
        s = _replace_call(s, "krx.rf.rssi_dbm", lambda _: "((i32)(i16)krx_prop_get32(api, KRX_PROP_RF_RSSI))")
        s = _replace_call(s, "krx.rf.set_squelch", lambda a: f"((i32)krx_prop_set(api, KRX_PROP_RF_SQUELCH, (u8)({a[0]})))")
        s = _replace_call(s, "krx.rf.is_carrier_open", lambda _: "((u8)(krx_prop_get(api, KRX_PROP_RF_CARRIER) != 0u))")
        s = _replace_call(s, "krx.rf.vfo_freq_hz", lambda a: f"luau_vfo_freq_hz(api, (u8)({a[0]}))")
        s = _replace_call(s, "krx.rf.vfo_set_freq_hz", lambda a: f"luau_vfo_set_freq_hz(api, (u8)({a[0]}), (u32)({a[1]}))")
        s = _replace_call(s, "krx.rf.vfo_lock", lambda a: f"((i32)krx_call(api, OP_RF_VFO, SUB_RF_VFO_LOCK, (u32)({a[0]}), 1u))")
        s = _replace_call(s, "krx.rf.vfo_unlock", lambda a: f"((i32)krx_call(api, OP_RF_VFO, SUB_RF_VFO_LOCK, (u32)({a[0]}), 0u))")
        s = _replace_call(s, "krx.rf.burst_1750", lambda _: "((i32)krx_call(api, OP_RF_TUNE, SUB_RF_TUNE_BURST, 1750u, 500u))")
        s = _replace_call(
            s, "krx.rf.sweep",
            lambda a: f"luau_rf_sweep(api, (u32)({a[0]}), (u32)({a[1]}), (i16*)({a[2]}), (u16)({a[3]}))",
        )
        s = _replace_call(s, "krx.rf.reg_read", lambda a: f"((i32)krx_call(api, OP_IO_BUS, SUB_IO_BUS_RF_RD, (u32)({a[0]}), 0u))")
        s = _replace_call(s, "krx.rf.reg_write", lambda a: f"((i32)krx_call(api, OP_IO_BUS, SUB_IO_BUS_RF_WR, (u32)({a[0]}), (u32)({a[1]})))")

        # krx.audio expressions
        s = _replace_call(s, "krx.audio.rx_dma_start", lambda a: f"((i32)krx_call(api, OP_AUD, SUB_AUD_RX_DMA_START, (u32)({a[0]}), 0u))")
        s = _replace_call(s, "krx.audio.rx_dma_stop", lambda _: "((i32)krx_call(api, OP_AUD, SUB_AUD_RX_DMA_STOP, 0u, 0u))")
        s = _replace_call(s, "krx.audio.tx_dma_start", lambda a: f"((i32)krx_call(api, OP_AUD, SUB_AUD_TX_DMA_START, (u32)({a[0]}), 0u))")
        s = _replace_call(s, "krx.audio.tx_dma_stop", lambda _: "((i32)krx_call(api, OP_AUD, SUB_AUD_TX_DMA_STOP, 0u, 0u))")

        # krx.fs expressions
        def _fs1(fn_c):
            def _b(a):
                p, n = c_str_and_len(a[0])
                return f"((i32){fn_c}(api, {p}, (u8){n}))"
            return _b
        s = _replace_call(s, "krx.fs.exists", lambda a: f"((u8)(krx_fs_exists(api, {c_str_and_len(a[0])[0]}, (u8){c_str_and_len(a[0])[1]}) != 0u))")
        s = _replace_call(s, "krx.fs.size", _fs1("krx_fs_size"))
        s = _replace_call(s, "krx.fs.remove", lambda a: f"((u8)(krx_fs_remove(api, {c_str_and_len(a[0])[0]}, (u8){c_str_and_len(a[0])[1]}) != 0u))")
        s = _replace_call(s, "krx.fs.mkdir", lambda a: f"((u8)(krx_fs_mkdir(api, {c_str_and_len(a[0])[0]}, (u8){c_str_and_len(a[0])[1]}) != 0u))")
        s = _replace_call(
            s, "krx.fs.write_str",
            lambda a: f"((u8)(krx_fs_write(api, {c_str_and_len(a[0])[0]}, (u8){c_str_and_len(a[0])[1]}, {c_str_and_len(a[1])[0]}, (u16){c_str_and_len(a[1])[1]}) != 0u))",
        )
        s = _replace_call(
            s, "krx.fs.append_str",
            lambda a: f"((u8)(krx_fs_append(api, {c_str_and_len(a[0])[0]}, (u8){c_str_and_len(a[0])[1]}, {c_str_and_len(a[1])[0]}, (u16){c_str_and_len(a[1])[1]}) != 0u))",
        )
        s = _replace_call(
            s, "krx.fs.read_into",
            lambda a: f"((i32)krx_fs_read(api, {c_str_and_len(a[0])[0]}, (u8){c_str_and_len(a[0])[1]}, (u8*)({a[1]}), (u16)({a[2]})))",
        )

        # krx.io expressions
        s = _replace_call(s, "krx.io.key_poll", lambda _: "((i32)krx_poll_key(api))")
        s = _replace_call(s, "krx.io.key_matrix", lambda _: "((i32)krx_key_matrix(api))")
        s = _replace_call(s, "krx.io.key_pressed", lambda a: f"((u8)(krx_call(api, OP_IO_KEY, SUB_IO_KEY_IS_PRESSED, (u32)({a[0]}), 0u) != 0u))")
        s = _replace_call(
            s, "krx.io.serial_write",
            lambda a: f"((i32)krx_serial_write(api, {c_str_and_len(a[0])[0]}, (u16){c_str_and_len(a[0])[1]}))",
        )
        s = _replace_call(
            s, "krx.io.i2c_write",
            lambda a: f"luau_i2c_write_reg(api, (u8)({a[0]}), (u8)({a[1]}), (u8)({a[2]}))",
        )

        # krx.gfx char expression
        s = _replace_call(
            s, "krx.gfx.char",
            lambda a: f"((i32)krx_draw_char(api, (i16)({a[0]}), (i16)({a[1]}), (u8)({a[2]}), (u8)({a[3] if len(a) > 3 else 'KRX_FONT_MUMATRIX'}), (u8)({a[4] if len(a) > 4 else 'COLOR_FILL'})))",
        )

        if s == prev:
            break

    # Thread hidden `api` argument into calls to user-defined helper functions
    if user_fns:
        for fn in sorted(user_fns, key=len, reverse=True):
            s = _replace_call(
                s, fn,
                lambda a, f=fn: f"luau_fn_{f}(api" + (", " + ", ".join(a) if a else "") + ")",
            )

    # Reject any unlowered `krx.*` identifier outside string literals immediately.
    masked_check, _ = _mask_strings(s)
    m_bad = re.search(r"\bkrx\.[a-zA-Z0-9_.]+\b", masked_check)
    if m_bad:
        raise ValueError(f"Unknown or unsupported KRX API symbol: `{m_bad.group(0)}`")
    return s


def translate_call_stmt(line: str, ev_var: str | None, user_fns: set[str]) -> str | None:
    m = re.match(r"^([a-zA-Z0-9_.]+)\((.*)\)$", line)
    if not m:
        return None
    fn, raw_args = m.group(1), split_args(m.group(2))
    args = [translate_expr(a, ev_var, user_fns) for a in raw_args]

    # GFX
    if fn == "krx.gfx.clear":
        return "krx_clear(api);"
    if fn == "krx.gfx.commit":
        return "krx_commit_frame(api);"
    if fn == "krx.gfx.pixel":
        return f"krx_draw_pixel(api, (i16)({args[0]}), (i16)({args[1]}), (u8)({args[2]}));"
    if fn == "krx.gfx.line":
        return f"krx_draw_line(api, (i16)({args[0]}), (i16)({args[1]}), (i16)({args[2]}), (i16)({args[3]}), (u8)({args[4]}));"
    if fn == "krx.gfx.hline":
        return f"krx_draw_line_h(api, (i16)({args[0]}), (i16)({args[1]}), (i16)({args[2]}), (u8)({args[3]}));"
    if fn == "krx.gfx.vline":
        return f"krx_draw_line_v(api, (i16)({args[0]}), (i16)({args[1]}), (i16)({args[2]}), (u8)({args[3]}));"
    if fn == "krx.gfx.rect":
        return f"krx_draw_rect(api, (i16)({args[0]}), (i16)({args[1]}), (i16)({args[2]}), (i16)({args[3]}), (u8)({args[4]}));"
    if fn == "krx.gfx.fill_rect":
        return f"krx_fill_rect(api, (i16)({args[0]}), (i16)({args[1]}), (i16)({args[2]}), (i16)({args[3]}), (u8)({args[4]}));"
    if fn == "krx.gfx.invert_rect":
        return f"krx_invert_rect(api, (i16)({args[0]}), (i16)({args[1]}), (i16)({args[2]}), (i16)({args[3]}));"
    if fn == "krx.gfx.clear_corners":
        return f"krx_clear_corners(api, (i16)({args[0]}), (i16)({args[1]}), (i16)({args[2]}), (i16)({args[3]}));"
    if fn == "krx.gfx.icon":
        col = args[3] if len(args) > 3 else "COLOR_FILL"
        return f"krx_draw_icon(api, (i16)({args[0]}), (i16)({args[1]}), (u8)({args[2]}), (u8)({col}));"
    if fn == "krx.gfx.scroll":
        fill = args[2] if len(args) > 2 else "COLOR_CLEAR"
        return f"krx_scroll(api, (i8)({args[0]}), (i8)({args[1]}), (u8)({fill}));"
    if fn == "krx.gfx.text":
        c_ptr, c_len = c_str_and_len(raw_args[2])
        font = args[3] if len(args) > 3 else "KRX_FONT_MUMATRIX"
        col = args[4] if len(args) > 4 else "COLOR_FILL"
        align = args[5] if len(args) > 5 else "KRX_ALIGN_LEFT"
        return f"krx_draw_str_align(api, (i16)({args[0]}), (i16)({args[1]}), {c_ptr}, {c_len}, (u8)({font}), (u8)({col}), (u8)({align}));"
    if fn == "krx.gfx.text_num":
        font = args[3] if len(args) > 3 else "KRX_FONT_MUMATRIX"
        col = args[4] if len(args) > 4 else "COLOR_FILL"
        align = args[5] if len(args) > 5 else "KRX_ALIGN_LEFT"
        return f"luau_draw_i32(api, (i16)({args[0]}), (i16)({args[1]}), (i32)({args[2]}), (u8)({font}), (u8)({col}), (u8)({align}));"

    # UI
    if fn == "krx.ui.toast":
        c_ptr, c_len = c_str_and_len(raw_args[0])
        return f"krx_ui_show_toast(api, {c_ptr}, (u8){c_len}, (u16)({args[1]}));"
    if fn == "krx.ui.s_meter":
        style = args[3] if len(args) > 3 else "0u"
        return f"krx_ui_draw_s_meter(api, (i16)({args[0]}), (i16)({args[1]}), (i16)({args[2]}), (u8)({style}));"
    if fn == "krx.ui.progress":
        style = args[5] if len(args) > 5 else "0u"
        return f"krx_ui_draw_progress_bar(api, (i16)({args[0]}), (i16)({args[1]}), (u8)({args[2]}), (u8)({args[3]}), (u8)({args[4]}), (u8)({style}));"
    if fn == "krx.ui.rounded_box":
        return f"krx_draw_rounded_box(api, (u8)({args[0]}), (u8)({args[1]}), (u8)({args[2]}), (u8)({args[3]}));"
    if fn == "krx.ui.battery":
        chg = args[3] if len(args) > 3 else "0u"
        return f"krx_ui_draw_battery(api, (i16)({args[0]}), (i16)({args[1]}), (u8)({args[2]}), (u8)({chg}));"
    if fn == "krx.ui.signal":
        col = args[3] if len(args) > 3 else "COLOR_FILL"
        return f"krx_ui_draw_signal(api, (i16)({args[0]}), (i16)({args[1]}), (u8)({args[2]}), (u8)({col}));"
    if fn == "krx.ui.scrollbar":
        return f"krx_ui_draw_scrollbar(api, (u8)({args[0]}), (u8)({args[1]}), (u8)({args[2]}), (u16)({args[3]}), (u16)({args[4]}), (u16)({args[5]}));"
    if fn == "krx.ui.big_digit":
        col = args[3] if len(args) > 3 else "COLOR_FILL"
        return f"krx_ui_draw_big_digit(api, (i16)({args[0]}), (i16)({args[1]}), (u8)({args[2]}), (u8)({col}));"
    if fn == "krx.ui.small_digit":
        col = args[3] if len(args) > 3 else "COLOR_FILL"
        return f"krx_ui_draw_small_digit(api, (i16)({args[0]}), (i16)({args[1]}), (u8)({args[2]}), (u8)({col}));"
    if fn == "krx.ui.close_modal":
        return "krx_ui_close_modal(api);"
    if fn == "krx.ui.wake_backlight":
        return "krx_wake_backlight(api);"

    # AUDIO
    if fn == "krx.audio.beep":
        return f"krx_play_beep(api, (u8)({args[0]}));"
    if fn == "krx.audio.tone":
        return f"krx_play_tone(api, (u16)({args[0]}), (u16)({args[1]}));"
    if fn == "krx.audio.dac_tone":
        return f"krx_play_dac_tone(api, (u16)({args[0]}), (u16)({args[1]}));"

    # SYS
    if fn == "krx.sys.delay_ms":
        return f"krx_delay_ms(api, (u32)({args[0]}));"
    if fn == "krx.sys.reboot":
        return f"krx_sys_reboot(api, (u8)({args[0]}));"
    if fn == "krx.sys.print":
        c_ptr, c_len = c_str_and_len(raw_args[0])
        return f"krx_serial_write(api, {c_ptr}, (u16){c_len});"

    # Expression-form krx.* calls used as statements
    if fn.startswith("krx."):
        return f"(void){translate_expr(line, ev_var, user_fns)};"

    if fn in user_fns:
        return f"luau_fn_{fn}(api" + (", " + ", ".join(args) if args else "") + ");"
    return f"{fn}({', '.join(args)});"


LUAU_C_PREAMBLE = """/* AUTO-GENERATED by tools/luau_krx.py from --!strict Luau source */
#ifdef KRX_HOST_TEST
#include <krx_host_shim.h>
#define KRX_PTR_ARG(p) ((uintptr_t)(p))
#else
#include <krx.h>
#define KRX_PTR_ARG(p) ((u32)(p))
#endif

static inline i32 luau_abs(i32 x) { return x < 0 ? -x : x; }
static inline i32 luau_min(i32 a, i32 b) { return a < b ? a : b; }
static inline i32 luau_max(i32 a, i32 b) { return a > b ? a : b; }
static inline i32 luau_clamp(i32 x, i32 lo, i32 hi) { return x < lo ? lo : (x > hi ? hi : x); }

static inline i32 luau_umod(const KrxApiTable* api, u32 n, u32 d) {
    u32 rem = 0u;
    (void)krx_udivmod(api, n, d, &rem);
    return (i32)rem;
}

static inline void luau_draw_i32(const KrxApiTable* api, i16 x, i16 y, i32 val, u8 font, u8 col, u8 align) {
    u8 buf[12];
    u16 idx = 12u;
    u8 neg = 0u;
    u32 v;
    if (val < 0) { neg = 1u; v = (u32)(-(val + 1)) + 1u; } else { v = (u32)val; }
    if (v == 0u) {
        buf[--idx] = (u8)'0';
    } else {
        while (v > 0u && idx > 1u) {
            u32 rem = 0u;
            v = krx_udivmod(api, v, 10u, &rem);
            buf[--idx] = (u8)('0' + (u8)rem);
        }
    }
    if (neg && idx > 0u) { buf[--idx] = (u8)'-'; }
    krx_draw_str_align(api, x, y, &buf[idx], (u16)(12u - idx), font, col, align);
}

static inline i32 luau_vfo_freq_hz(const KrxApiTable* api, u8 slot) {
    KrxChannel ch;
    if (krx_vfo_get(api, slot, &ch) < 0) return 0;
    return (i32)ch.rx_frequency_hz;
}

static inline i32 luau_vfo_set_freq_hz(const KrxApiTable* api, u8 slot, u32 freq_hz) {
    KrxChannel ch;
    if (krx_vfo_get(api, slot, &ch) < 0) return -1;
    ch.rx_frequency_hz = freq_hz;
    return (i32)krx_vfo_set(api, slot, 0xFFFFu, &ch);
}

static inline i32 luau_rf_sweep(const KrxApiTable* api, u32 start_hz, u32 step_hz, i16* out_rssi, u16 count) {
    KrxSweepReq req;
    req.out_rssi = out_rssi;
    req.start_hz = start_hz;
    req.step_hz = step_hz;
    req.count = count;
    req._pad = 0u;
    return (i32)krx_call(api, OP_RF_BULK, SUB_RF_BULK_SWEEP, KRX_PTR_ARG(&req), 0u);
}

static inline i32 luau_i2c_write_reg(const KrxApiTable* api, u8 addr, u8 reg, u8 val) {
    u8 tx[2];
    KrxBusReq req;
    tx[0] = reg;
    tx[1] = val;
    req.tx = tx;
    req.rx = (u8*)0;
    req.addr = (u32)addr;
    req.tx_len = 2u;
    req.rx_len = 0u;
    return (i32)krx_call(api, OP_IO_BUS, SUB_IO_BUS_I2C, KRX_PTR_ARG(&req), 0u);
}
"""


def _strip_comment(raw_line: str) -> str:
    in_str = False
    i = 0
    while i < len(raw_line):
        ch = raw_line[i]
        if ch == '"' and (i == 0 or raw_line[i - 1] != "\\"):
            in_str = not in_str
        elif not in_str and ch == "-" and i + 1 < len(raw_line) and raw_line[i + 1] == "-":
            return raw_line[:i].strip()
        i += 1
    return raw_line.strip()


def transpile_luau_to_c(src: str) -> str:
    raw_lines = [_strip_comment(l) for l in src.splitlines()]
    lines: list[str] = []
    for l in raw_lines:
        if not l:
            continue
        m_one = re.match(r"^if\s+(.+?)\s+then\s+(.+?)\s+end$", l)
        if m_one:
            lines.append(f"if {m_one.group(1)} then")
            lines.append(m_one.group(2))
            lines.append("end")
        else:
            lines.append(l)

    # Pass 1: discover user-defined helper functions so forward/recursive calls resolve cleanly.
    user_fns: set[str] = set()
    lifecycle = {"on_start", "on_event", "on_render", "on_exit"}
    for line in lines:
        m = re.match(r"^(?:local\s+)?function\s+([a-zA-Z_]\w*)\s*\(", line)
        if m and m.group(1) not in lifecycle:
            user_fns.add(m.group(1))

    out = [LUAU_C_PREAMBLE]
    in_fn: str | None = None
    in_fn_ret: str = "void"
    ev_var: str | None = None
    has_start = has_event = has_render = has_exit = False
    indent = 0
    block_stack: list[str] = []

    for line in lines:
        # Function declarations (lifecycle + user helpers)
        m_fn = re.match(
            r"^(?:local\s+)?function\s+([a-zA-Z_]\w*)\s*\(([^)]*)\)(?:\s*:\s*(\w+|\(\)))?$",
            line,
        )
        if m_fn:
            fname, params_str, ret_ann = m_fn.group(1), m_fn.group(2).strip(), m_fn.group(3)
            ev_var = None
            in_fn = fname
            if fname == "on_start":
                has_start = True
                in_fn_ret = "void"
                out.append("static void luau_on_start(const KrxApiTable* api) { (void)api;")
            elif fname == "on_event":
                has_event = True
                in_fn_ret = "u32"
                ev_var = params_str.split(":")[0].strip() if params_str else "ev"
                out.append(f"static u32 luau_on_event(const KrxApiTable* api, const KrxEvent* {ev_var}) {{ (void)api; (void){ev_var};")
            elif fname == "on_render":
                has_render = True
                in_fn_ret = "void"
                out.append("static void luau_on_render(const KrxApiTable* api) { (void)api;")
            elif fname == "on_exit":
                has_exit = True
                in_fn_ret = "void"
                out.append("static void luau_on_exit(const KrxApiTable* api) { (void)api;")
            else:
                in_fn_ret = "void" if (not ret_ann or ret_ann == "()") else TYPE_MAP.get(ret_ann, "i32")
                c_params = ["const KrxApiTable* api"]
                if params_str:
                    for p in split_args(params_str):
                        pm = re.match(r"^([a-zA-Z_]\w*)(?:\s*:\s*(\w+))?$", p)
                        if not pm:
                            raise ValueError(f"Unsupported parameter syntax: {p}")
                        pname, ptype = pm.group(1), pm.group(2) or "number"
                        c_params.append(f"{TYPE_MAP.get(ptype, 'i32')} {pname}")
                out.append(f"static {in_fn_ret} luau_fn_{fname}({', '.join(c_params)}) {{ (void)api;")
            indent = 1
            block_stack = ["fn"]
            continue

        if line == "end":
            if not block_stack and in_fn is None:
                raise ValueError("Unexpected `end` outside function or control block")
            kind = block_stack.pop() if block_stack else "fn"
            indent -= 1
            if kind == "fn":
                if in_fn == "on_event":
                    out.append("    return 0u;")
                in_fn = None
                ev_var = None
            out.append("    " * indent + "}")
            continue

        pad = "    " * indent

        # Fixed-size typed array declaration: `local buf: u8[64]` or `local bins: i16[32]`
        m_arr = re.match(r"^local\s+([a-zA-Z_]\w*)\s*:\s*(\w+)\[(\d+)\]$", line)
        if m_arr:
            name, tname, count = m_arr.group(1), m_arr.group(2), int(m_arr.group(3))
            if tname not in TYPE_MAP or tname == "void":
                raise ValueError(f"Invalid array element type `{tname}` for `{name}`")
            ctype = TYPE_MAP[tname]
            elem_sz = {"u8": 1, "i8": 1, "u16": 2, "i16": 2, "u32": 4, "i32": 4}.get(ctype, 4)
            if count < 1 or count * elem_sz > 4096:
                raise ValueError(
                    f"Array `{name}: {tname}[{count}]` size ({count * elem_sz} B) out of bounds [1..4096 B]"
                )
            prefix = "static " if in_fn is None else ""
            out.append(f"{pad}{prefix}{ctype} {name}[{count}];")
            continue

        # Scalar variable declaration: `local x: number = 0`
        m_local = re.match(r"^local\s+([a-zA-Z_]\w*)\s*(?::\s*(\w+))?\s*=\s*(.+)$", line)
        if m_local:
            name, tname, rhs = m_local.group(1), m_local.group(2) or "number", m_local.group(3)
            ctype = TYPE_MAP.get(tname, "i32")
            prefix = "static " if in_fn is None else ""
            out.append(f"{pad}{prefix}{ctype} {name} = ({ctype})({translate_expr(rhs, ev_var, user_fns)});")
            continue

        if line.startswith("if ") and line.endswith(" then"):
            cond = translate_expr(line[3:-5], ev_var, user_fns)
            out.append(f"{pad}if ({cond}) {{")
            indent += 1
            block_stack.append("if")
            continue

        if line.startswith("elseif ") and line.endswith(" then"):
            cond = translate_expr(line[7:-5], ev_var, user_fns)
            out.append("    " * (indent - 1) + f"}} else if ({cond}) {{")
            continue

        if line == "else":
            out.append("    " * (indent - 1) + "} else {")
            continue

        if line.startswith("while ") and line.endswith(" do"):
            cond = translate_expr(line[6:-3], ev_var, user_fns)
            out.append(f"{pad}while ({cond}) {{")
            indent += 1
            block_stack.append("while")
            continue

        if line == "repeat":
            out.append(f"{pad}do {{")
            indent += 1
            block_stack.append("repeat")
            continue

        if line.startswith("until "):
            if not block_stack or block_stack.pop() != "repeat":
                raise ValueError(f"Unexpected `until` without matching `repeat`: {line}")
            indent -= 1
            cond = translate_expr(line[6:], ev_var, user_fns)
            out.append("    " * indent + f"}} while (!({cond}));")
            continue

        if line == "break":
            out.append(f"{pad}break;")
            continue

        if line == "continue":
            out.append(f"{pad}continue;")
            continue

        m_for = re.match(r"^for\s+([a-zA-Z_]\w*)\s*=\s*([^,]+),\s*([^,]+)(?:,\s*(.+))?\s+do$", line)
        if m_for:
            v, start, stop, step = m_for.group(1), m_for.group(2), m_for.group(3), m_for.group(4) or "1"
            step_c = translate_expr(step, ev_var, user_fns)
            cmp_op = ">=" if step_c.strip().startswith("-") else "<="
            out.append(
                f"{pad}for (i32 {v} = ({translate_expr(start, ev_var, user_fns)}); "
                f"{v} {cmp_op} ({translate_expr(stop, ev_var, user_fns)}); "
                f"{v} += ({step_c})) {{"
            )
            indent += 1
            block_stack.append("for")
            continue

        if line.startswith("return"):
            ret_val = line[6:].strip()
            if not ret_val or in_fn_ret == "void":
                out.append(f"{pad}return;")
            else:
                out.append(f"{pad}return ({in_fn_ret})({translate_expr(ret_val, ev_var, user_fns)});")
            continue

        call_c = translate_call_stmt(line, ev_var, user_fns)
        if call_c:
            out.append(f"{pad}{call_c}")
            continue

        # Array element assignment: `buf[i] = val` or `buf[i] += val`
        m_arr_set = re.match(r"^([a-zA-Z_]\w*)\[(.+)\]\s*([+\-*/]?=)\s*(.+)$", line)
        if m_arr_set:
            arr, idx_e, op_tok, rhs = m_arr_set.group(1), m_arr_set.group(2), m_arr_set.group(3), m_arr_set.group(4)
            out.append(
                f"{pad}{arr}[{translate_expr(idx_e, ev_var, user_fns)}] {op_tok} "
                f"({translate_expr(rhs, ev_var, user_fns)});"
            )
            continue

        # Scalar assignment: `x = val`, `x += val`
        m_assign = re.match(r"^([a-zA-Z_]\w*)\s*([+\-*/]?=)\s*(.+)$", line)
        if m_assign:
            lhs, op_tok, rhs = m_assign.group(1), m_assign.group(2), m_assign.group(3)
            out.append(f"{pad}{lhs} {op_tok} ({translate_expr(rhs, ev_var, user_fns)});")
            continue

        raise ValueError(f"Unsupported Luau AOT construct: {line}")

    if block_stack or in_fn is not None:
        raise ValueError(f"Unclosed Luau block(s) at EOF: fn={in_fn}, stack={block_stack}")

    out.extend([
        "",
        "#ifndef KRX_HOST_TEST",
        '__attribute__((section(".text.entry")))',
        "#endif",
        "u32 krx_entry(u32 op, const KrxApiTable* api, void* param) {",
        "    if (!api) return 0u;",
        "    if (op == KRX_OP_START) {" + (" luau_on_start(api);" if has_start else "") + " return 0u; }",
        "    if (op == KRX_OP_EVENT) {"
        + (" return param ? luau_on_event(api, (const KrxEvent*)param) : 0u;" if has_event else " (void)param; return 0u;")
        + " }",
        "    if (op == KRX_OP_RENDER) {" + (" luau_on_render(api);" if has_render else "") + " return 0u; }",
        "    if (op == KRX_OP_EXIT) {" + (" luau_on_exit(api);" if has_exit else "") + " return 0u; }",
        "    return 0u;",
        "}",
        "",
    ])
    return "\n".join(out)


def compile_c_to_thumb_bin(c_source: str, out_bin: str, arch: str = "thumbv6m") -> int:
    if arch not in ARCH_FLAGS:
        raise ValueError(f"Unsupported arch `{arch}` (expected one of {sorted(ARCH_FLAGS)})")
    cflags = [
        "arm-none-eabi-gcc", *ARCH_FLAGS[arch], "-nostdlib",
        "-Os", "-fPIC", "-fPIE", "-fvisibility=hidden", "-fno-builtin", "-fno-jump-tables",
        "-ffunction-sections", "-fdata-sections", "-Wl,--gc-sections", "-Wl,--no-dynamic-linker",
        "-Wl,--build-id=none", "-Wl,-e,0", "-Wall", "-Wextra", "-Werror",
        "-Wno-unused-function",
        "-T", os.path.join(SDK_DIR, "krx.ld"),
        "-I", os.path.join(SDK_DIR, "c"),
    ]
    with tempfile.TemporaryDirectory() as tmp:
        c_path = os.path.join(tmp, "app.c")
        elf_path = os.path.join(tmp, "app.elf")
        with open(c_path, "w", encoding="utf-8") as fp:
            fp.write("#include <stdint.h>\n" + c_source)
        subprocess.run(cflags + [c_path, "-o", elf_path], check=True)
        subprocess.run(["arm-none-eabi-objcopy", "-O", "binary", elf_path, out_bin], check=True)
    return os.path.getsize(out_bin)


def compile_and_pack_pkg(
    luau_src: str,
    out_pkg: str,
    name: str = "LuauApp",
    author: str = "FARAD-LUAU",
    arch: str = "thumbv6m",
    caps: str = "DISPLAY_DIRECT|KEYPAD",
    sign: bool = False,
) -> dict:
    """Compile `--!strict` Luau directly to a CRC32-verified, ISA-tagged KRX `.pkg`."""
    import pack_krx  # local sibling in tools/

    c_code = transpile_luau_to_c(luau_src)
    with tempfile.TemporaryDirectory() as tmp:
        bin_path = os.path.join(tmp, "app.bin")
        compile_c_to_thumb_bin(c_code, bin_path, arch=arch)
        payload = open(bin_path, "rb").read()

    app_class, prof = pack_krx.resolve_runtime_mode("resident")
    b = pack_krx.KrxPackageBuilder(name, app_class, prof)
    b.set_identity(name, author, (1, 0, 0), 1)
    b.target_arch = pack_krx.ARCH_BY_NAME[arch]
    b.caps = pack_krx.resolve_mask("KRX_CAP", caps)
    b.sign = sign
    b.set_payload(payload)
    pkg_bytes = b.build()
    report = pack_krx.verify_package(pkg_bytes, seal_key=b.seal_key if sign else None)
    with open(out_pkg, "wb") as fp:
        fp.write(pkg_bytes)
    return report


def main():
    ap = argparse.ArgumentParser(description="Transpile --!strict Luau to PIC C / ARM Thumb .pkg binary.")
    ap.add_argument("input", help="Input .luau source file")
    ap.add_argument("-o", "--output", help="Output .c file path")
    ap.add_argument("--arch", default="thumbv6m", choices=sorted(ARCH_FLAGS), help="Target ARM ISA")
    ap.add_argument("--compile-bin", help="Compile directly to raw PIC binary for --arch")
    ap.add_argument("--pack-pkg", help="Compile and pack directly to a verified KRX .pkg container")
    ap.add_argument("--name", default="LuauApp", help="Package display name (with --pack-pkg)")
    ap.add_argument("--caps", default="DISPLAY_DIRECT|KEYPAD", help="KRX_CAP_* mask (with --pack-pkg)")
    ap.add_argument("--sign", action="store_true", help="Emit Ascon-128 SEC_SEAL (with --pack-pkg)")
    args = ap.parse_args()

    with open(args.input, encoding="utf-8") as fp:
        src = fp.read()
    c_code = transpile_luau_to_c(src)

    if args.output:
        with open(args.output, "w", encoding="utf-8") as fp:
            fp.write(c_code)
    if args.compile_bin:
        sz = compile_c_to_thumb_bin(c_code, args.compile_bin, arch=args.arch)
        print(f"[OK] Compiled {args.input} -> {args.compile_bin} ({sz} B {args.arch} PIC code)")
    if args.pack_pkg:
        rep = compile_and_pack_pkg(src, args.pack_pkg, name=args.name, arch=args.arch, caps=args.caps, sign=args.sign)
        print(
            f"[OK] Packed {args.input} -> {args.pack_pkg} "
            f"({rep['header_len'] + rep['payload_len']} B | {rep['arch_name']} | payload {rep['payload_len']} B)"
        )
    elif not args.output and not args.compile_bin:
        print(c_code)


if __name__ == "__main__":
    main()
