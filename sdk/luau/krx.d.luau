--!strict
-- Farad Luau `.pkg` SDK Type Definitions (`abi::VERSION = 5`)
-- Used by `luau-lsp` (VS Code / Neovim) and `tools/luau_krx.py`
-- (Zero-GC Typed Luau -> PIC C89/C99 -> ARMv6-M / ARMv7-M `.pkg` AOT compiler).

export type Color = number
export type Font = number
export type Align = number
export type KeyCode = number
export type EventKind = number
export type PropId = number

export type KrxEvent = {
    kind: EventKind,
    key: KeyCode,
    flags: number,
    payload: number,
}

export type KrxGfx = {
    COLOR_CLEAR: Color,
    COLOR_FILL: Color,
    COLOR_INVERT: Color,
    FONT_TOMTHUMB: Font,
    FONT_MUMATRIX: Font,
    ALIGN_LEFT: Align,
    ALIGN_CENTER: Align,
    ALIGN_RIGHT: Align,

    clear: () -> (),
    commit: () -> (),
    pixel: (x: number, y: number, color: Color) -> (),
    line: (x0: number, y0: number, x1: number, y1: number, color: Color) -> (),
    hline: (x: number, y: number, len: number, color: Color) -> (),
    vline: (x: number, y: number, len: number, color: Color) -> (),
    rect: (x: number, y: number, w: number, h: number, color: Color) -> (),
    fill_rect: (x: number, y: number, w: number, h: number, color: Color) -> (),
    invert_rect: (x: number, y: number, w: number, h: number) -> (),
    clear_corners: (x: number, y: number, w: number, h: number) -> (),
    char: (x: number, y: number, ch: number, font: Font?, color: Color?) -> number,
    icon: (x: number, y: number, icon_id: number, color: Color?) -> (),
    scroll: (dx: number, dy: number, fill: Color?) -> (),
    text: (x: number, y: number, s: string, font: Font?, color: Color?, align: Align?) -> (),
    text_num: (x: number, y: number, val: number, font: Font?, color: Color?, align: Align?) -> (),
}

export type KrxRadio = {
    tune_hz: (freq_hz: number, bw: number?, step_hz: number?) -> number,
    get_freq_hz: () -> number,
    rssi_dbm: () -> number,
    set_squelch: (level: number) -> number,
    is_carrier_open: () -> boolean,
    vfo_freq_hz: (slot: number) -> number,
    vfo_set_freq_hz: (slot: number, freq_hz: number) -> number,
    vfo_lock: (slot: number) -> number,
    vfo_unlock: (slot: number) -> number,
    burst_1750: () -> number,
    sweep: (start_hz: number, step_hz: number, out_rssi: { number }, count: number) -> number,
    reg_read: (reg: number) -> number,
    reg_write: (reg: number, val: number) -> number,
}

export type KrxUi = {
    toast: (msg: string, duration_ms: number) -> (),
    s_meter: (x: number, y: number, rssi_dbm: number, style: number?) -> (),
    progress: (x: number, y: number, w: number, h: number, pct: number, style: number?) -> (),
    rounded_box: (x: number, y: number, w: number, h: number) -> (),
    battery: (x: number, y: number, pct: number, charging: number?) -> (),
    signal: (x: number, y: number, level: number, color: Color?) -> (),
    scrollbar: (x: number, y: number, h: number, pos: number, total: number, visible: number) -> (),
    big_digit: (x: number, y: number, digit: number, color: Color?) -> (),
    small_digit: (x: number, y: number, digit: number, color: Color?) -> (),
    close_modal: () -> (),
    wake_backlight: () -> (),
}

export type KrxAudio = {
    beep: (beep_id: number) -> (),
    tone: (freq_hz: number, duration_ms: number) -> (),
    dac_tone: (freq_hz: number, duration_ms: number) -> (),
    rx_dma_start: (rate_hz: number) -> number,
    rx_dma_stop: () -> number,
    tx_dma_start: (rate_hz: number) -> number,
    tx_dma_stop: () -> number,
}

export type KrxFs = {
    exists: (path: string) -> boolean,
    size: (path: string) -> number,
    remove: (path: string) -> boolean,
    mkdir: (path: string) -> boolean,
    write_str: (path: string, data: string) -> boolean,
    append_str: (path: string, data: string) -> boolean,
    read_into: (path: string, buf: { number }, len: number) -> number,
}

export type KrxIo = {
    key_poll: () -> KeyCode,
    key_matrix: () -> number,
    key_pressed: (key: KeyCode) -> boolean,
    serial_write: (data: string) -> number,
    i2c_write: (addr: number, reg: number, val: number) -> number,
}

export type KrxSys = {
    EV_NONE: EventKind,
    EV_KEY: EventKind,
    EV_ENCODER: EventKind,
    EV_TICK: EventKind,
    EV_MODAL: EventKind,
    EV_IPC: EventKind,

    KEY_PTT: KeyCode,
    KEY_SIDE1: KeyCode,
    KEY_SIDE2: KeyCode,
    KEY_UP: KeyCode,
    KEY_DOWN: KeyCode,
    KEY_MENU: KeyCode,
    KEY_EXIT: KeyCode,
    KEY_F: KeyCode,
    KEY_SIDE3: KeyCode,
    KEY_AB: KeyCode,
    KEY_VM: KeyCode,
    KEY_BAND: KeyCode,

    PROP_TICKS_MS: PropId,
    PROP_RSSI_DBM: PropId,
    PROP_SQUELCH: PropId,
    PROP_SQUELCH_OPEN: PropId,
    PROP_BAT_PCT: PropId,
    PROP_BAT_MV: PropId,
    PROP_CPU_HZ: PropId,

    ticks_ms: () -> number,
    uptime_secs: () -> number,
    delay_ms: (ms: number) -> (),
    prop_get: (prop_id: PropId) -> number,
    prop_set: (prop_id: PropId, val: number) -> number,
    prop_get32: (prop_id: PropId) -> number,
    prop_set32: (prop_id: PropId, val: number) -> number,
    pref_set: (prop_id: PropId, val: number) -> number,
    udiv: (n: number, d: number) -> number,
    umod: (n: number, d: number) -> number,
    rand32: () -> number,
    cpu_freq_hz: () -> number,
    stack_free: () -> number,
    os_version: () -> number,
    has_cap: (cap_bit: number) -> boolean,
    flush_config: () -> boolean,
    reboot: (mode: number) -> (),
    ipc_send_str: (target_pid: number, msg: string) -> boolean,
    print: (msg: string) -> (),
}

declare krx: {
    gfx: KrxGfx,
    rf: KrxRadio,
    ui: KrxUi,
    audio: KrxAudio,
    fs: KrxFs,
    io: KrxIo,
    sys: KrxSys,
}
