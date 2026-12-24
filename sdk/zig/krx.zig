//! Farad OS Freestanding Zig `.pkg` SDK (`abi::VERSION = 5`).
//!
//! Zero-overhead, `#![no_std]`-equivalent Zig bindings over the single-entry
//! `KrxApiTable` (`kern_call`). Compiles directly with:
//!   `zig build-obj -target thumb-freestanding-eabi -mcpu cortex_m0plus -OReleaseSmall`

pub const ABI_VERSION: u32 = 5;

pub const OpLifecycle = enum(u32) {
    start  = 0,
    event  = 1,
    render = 2,
    exit   = 3,
};

pub const Color = enum(u8) {
    clear      = 0,
    fill       = 1,
    invert     = 2,
    dark_gray  = 3,
    light_gray = 4,
};

pub const EventKind = enum(u8) {
    none    = 0,
    key     = 1,
    encoder = 2,
    tick    = 3,
    bus     = 4,
    usb     = 5,
    power   = 6,
    modal   = 7,
    ipc     = 8,
};

pub const Key = enum(u8) {
    ptt   = 0,
    side1 = 1,
    side2 = 2,
    up    = 3,
    down  = 4,
    menu  = 5,
    exit  = 6,
    f     = 7,
    d0    = 8,
    d1    = 9,
    d2    = 10,
    d3    = 11,
    d4    = 12,
    d5    = 13,
    d6    = 14,
    d7    = 15,
    d8    = 16,
    d9    = 17,
    star  = 18,
    hash  = 19,
};

/// ABI v5 operation identifiers (`src/abi/src/ops.rs`, mirrored by `sdk/c/krx_ops.h`).
pub const Op = struct {
    pub const SYS_PROP: u32 = 0x00;
    pub const SYS_QUERY: u32 = 0x01;
    pub const SYS_CTL: u32 = 0x02;
    pub const SYS_DIV: u32 = 0x03;
    pub const SYS_SEC: u32 = 0x04;
    pub const PROC_CTL: u32 = 0x10;
    pub const PROC_EXEC: u32 = 0x11;
    pub const IPC: u32       = 0x20;
    pub const FS_READ: u32   = 0x30;
    pub const FS_WRITE: u32  = 0x31;
    pub const FS_META: u32   = 0x32;
    pub const RF_TUNE: u32   = 0x40;
    pub const RF_VFO: u32    = 0x41;
    pub const RF_BULK: u32   = 0x42;
    pub const AUD: u32       = 0x50;
    pub const ADC: u32       = 0x51;
    pub const DAC: u32       = 0x52;
    pub const GFX_DRAW: u32  = 0x60;
    pub const GFX_TEXT: u32  = 0x61;
    pub const UI_MODAL: u32  = 0x70;
    pub const UI_WIDGET: u32 = 0x71;
    pub const IO_KEY: u32    = 0x80;
    pub const IO_SERIAL: u32 = 0x81;
    pub const IO_BUS: u32    = 0x82;
};

pub const SubSysProp = struct {
    pub const GET: u32 = 0;
    pub const SET: u32 = 1;
};

pub const Prop = struct {
    pub const TICKS_MS: u32 = 193;
};

pub const SubAud = struct {
    pub const TONE: u32      = 0;
    pub const CAP_START: u32 = 1;
    pub const CAP_READ: u32  = 2;
    pub const CAP_STOP: u32  = 3;
    pub const DAC_TONE: u32  = 4;
    pub const BEEP: u32      = 5;
};

pub const SubAdc = struct {
    pub const START: u32    = 0;
    pub const READ: u32     = 1;
    pub const STOP: u32     = 2;
    pub const SAMPLE: u32   = 3;
    pub const STATUS: u32   = 4;
    pub const WATCHDOG: u32 = 5;
    pub const COMP: u32     = 6;
    pub const CAPS: u32     = 7;
};

pub const SubDac = struct {
    pub const PLAY: u32   = 0;
    pub const WRITE: u32  = 1;
    pub const RETUNE: u32 = 2;
    pub const PARK: u32   = 3;
    pub const STOP: u32   = 4;
    pub const STATUS: u32 = 5;
    pub const CAPS: u32   = 6;
};

pub const DacWave = enum(u8) {
    dc = 0,
    triangle = 1,
    noise = 2,
    sine = 3,
    square = 4,
    sawtooth = 5,
    dual_tone = 6,
    wavetable = 7,
    pcm_stream = 8,
};

pub const DacMode = enum(u8) {
    idle = 0,
    tone = 1,
    bias = 2,
    wave_dma = 3,
    tx_dma = 4,
    synth = 5,
};

pub const AdcChannel = enum(u8) {
    voice = 0,
    vbat = 1,
    temp = 2,
    vrefint = 3,
    ext = 4,
};

pub const AdcSampleTime = enum(u8) {
    auto = 0,
    fast_1_5 = 1,
    fast_7_5 = 2,
    balanced_13_5 = 3,
    medium_28_5 = 4,
    medium_55_5 = 5,
    slow_239_5 = 6,
};

pub const AdcEncoding = enum(u8) {
    pcm16 = 0,
    raw12 = 1,
    pcm8 = 2,
};

pub const DacConfig = extern struct {
    size: u16 = @sizeOf(DacConfig),
    duration_ms: u16 = 0,
    wave: u8,
    duty_pct: u8 = 50,
    flags: u8 = 1,
    channel: u8 = 0,
    freq_hz: u32,
    freq2_hz: u32 = 0,
    amplitude: u16,
    dc_offset: u16 = 2048,
    samples_ptr: u32 = 0,
    samples_len: u16 = 0,
    repeat: u16 = 0,
    reserved: u32 = 0,
};

pub const DacStatus = extern struct {
    size: u16 = @sizeOf(DacStatus),
    mode: u8 = 0,
    wave: u8 = 0,
    freq_hz: u32 = 0,
    rate_hz: u32 = 0,
    owner_pid: u8 = 0,
    duty_pct: u8 = 0,
    flags: u8 = 0,
    pending_conflict: u8 = 0,
    dc_offset: u16 = 0,
    amplitude: u16 = 0,
    hw_caps: u32 = 0,
    underruns: u16 = 0,
    last_dor: u16 = 0,
    reserved: u32 = 0,
};

pub const AdcConfig = extern struct {
    size: u16 = @sizeOf(AdcConfig),
    flags: u16 = 0x06,
    rate_hz: u32,
    channel: u8,
    sample_time: u8 = 0,
    encoding: u8 = 0,
    oversample: u8 = 1,
    raw_channel: u8 = 0,
    hpf_shift: u8 = 6,
    thr_low: u16 = 0,
    thr_high: u16 = 4095,
    target_blocks: u16 = 0,
    reserved: [12]u8 = .{ 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0 },
};

pub const AdcStatus = extern struct {
    size: u16 = @sizeOf(AdcStatus),
    active: u8 = 0,
    channel: u8 = 0,
    rate_hz: u32 = 0,
    blocks_done: u32 = 0,
    overruns: u16 = 0,
    last_raw: u16 = 0,
    peak: u16 = 0,
    mean_mv: u16 = 0,
    owner_pid: u8 = 0,
    owner_mode: u8 = 0,
    flags: u8 = 0,
    last_err: u8 = 0,
    vdda_mv: u16 = 0,
    temp_deci_c: i16 = 0,
    reserved: u32 = 0,
};

pub const SubGfxDraw = struct {
    pub const RECT: u32      = 1;
    pub const FILL_RECT: u32 = 2;
    pub const CLEAR: u32     = 9;
    pub const COMMIT: u32    = 12;
};

pub const SubProcCtl = struct {
    pub const SVC_REG: u32 = 6;
    pub const SVC_RES: u32 = 7;
    pub const SVC_REL: u32 = 8;
};

/// Canonical 16-bit FNV-1a Farad kernel hook ID (matches `abi::hook_id`).
pub fn hookId(point: []const u8) u16 {
    var h: u32 = 2_166_136_261;
    for (point) |b| {
        h ^= b;
        h *%= 16_777_619;
    }
    const folded: u16 = @truncate(h ^ (h >> 16));
    return if (folded == 0) 1 else folded;
}

/// Canonical system kernel hook points (`abi::hook::*`, `hook_id("sys.*")`).
pub const Hook = struct {
    pub const WIRE_STREAM: u16  = hookId("sys.wire.stream");
    pub const WIRE_CONTROL: u16 = hookId("sys.wire.control");
    pub const WIRE_CHANNEL: u16 = hookId("sys.wire.channel");
    pub const AUDIO_CODEC: u16  = hookId("sys.audio.codec");
    pub const RF_EXT_TUNER: u16 = hookId("sys.rf.tuner");
    pub const POWER_POLICY: u16 = hookId("sys.power.policy");
    pub const INPUT_FILTER: u16 = hookId("sys.input.filter");
    pub const BOOT_SPLASH: u16  = hookId("sys.boot.splash");
    pub const USB_CLASS: u16    = hookId("sys.usb.class");
};

pub const WireHookArgs = extern struct {
    domain: u8,
    instance: u8,
    facet: u16,
    op: u8,
    channel: u8,
    out_cap: u16,
    inp_ptr: [*]const u8,
    inp_len: u16,
    out_len: u16,
    out_ptr: [*]u8,
};

pub const HookFn = *const fn (op: u32, api: *const ApiTable, param: ?*const anyopaque) callconv(.c) u32;

pub const KernCallFn = *const fn (op: u32, a0: u32, a1: u32, a2: u32) callconv(.c) u32;

pub const ApiTable = extern struct {
    abi_version: u32,
    table_size: u16,
    _pad0: u16,
    granted_caps: u32,
    call_fn: KernCallFn,

    pub inline fn call(self: *const ApiTable, op: u32, a0: u32, a1: u32, a2: u32) u32 {
        return self.call_fn(op, a0, a1, a2);
    }

    pub inline fn clear(self: *const ApiTable) void {
        _ = self.call(Op.GFX_DRAW, SubGfxDraw.CLEAR, 0, 0);
    }

    pub inline fn commitFrame(self: *const ApiTable) void {
        _ = self.call(Op.GFX_DRAW, SubGfxDraw.COMMIT, 0, 0);
    }

    pub inline fn drawRect(self: *const ApiTable, x: i16, y: i16, w: i16, h: i16, color: Color) void {
        _ = self.call(
            Op.GFX_DRAW,
            SubGfxDraw.RECT | (@as(u32, @intFromEnum(color)) << 8),
            packXy(x, y),
            packXy(w, h),
        );
    }

    pub inline fn fillRect(self: *const ApiTable, x: i16, y: i16, w: i16, h: i16, color: Color) void {
        _ = self.call(
            Op.GFX_DRAW,
            SubGfxDraw.FILL_RECT | (@as(u32, @intFromEnum(color)) << 8),
            packXy(x, y),
            packXy(w, h),
        );
    }

    pub inline fn drawStrAlign(
        self: *const ApiTable,
        x: i16,
        y: i16,
        text: []const u8,
        font: u8,
        color: Color,
        @"align": u8,
    ) void {
        var req = TextReq{
            .text = text.ptr,
            .x = x,
            .y = y,
            .len = @intCast(text.len),
            .arg = @"align",
            .font = font,
            .color = @intFromEnum(color),
            .flags = 0,
            ._pad = 0,
        };
        _ = self.call(Op.GFX_TEXT, @intFromPtr(&req), 0, 0);
    }

    pub inline fn ticksMs(self: *const ApiTable) u32 {
        return self.call(Op.SYS_PROP, Prop.TICKS_MS | (SubSysProp.GET << 8), 0, 0);
    }

    pub inline fn tuneHz(self: *const ApiTable, freq_hz: u32) u32 {
        return self.call(Op.RF_TUNE, freq_hz, 0, 12_500);
    }

    pub inline fn playTone(self: *const ApiTable, freq_hz: u16, duration_ms: u16) void {
        _ = self.call(Op.AUD, SubAud.TONE | (@as(u32, freq_hz) << 8), duration_ms, 0);
    }

    pub inline fn playDacTone(self: *const ApiTable, freq_hz: u16, duration_ms: u16) void {
        _ = self.call(Op.AUD, SubAud.DAC_TONE | (@as(u32, freq_hz) << 8), duration_ms, 0);
    }

    pub inline fn dacPlay(self: *const ApiTable, cfg: *const DacConfig) u8 {
        return @truncate(self.call(Op.DAC, SubDac.PLAY, 0, @intFromPtr(cfg)));
    }

    pub inline fn dacWrite(self: *const ApiTable, samples: []const u16, rate_hz: u32) u32 {
        const n: u32 = @intCast(@min(samples.len, 64));
        return self.call(Op.DAC, SubDac.WRITE | (n << 8), @intFromPtr(samples.ptr), rate_hz);
    }

    pub inline fn dacRetune(self: *const ApiTable, freq_hz: u32, amplitude: u16, dc_offset: u16) u8 {
        const amp_dc: u32 = @as(u32, amplitude) | (@as(u32, dc_offset & 0x0FFF) << 16);
        return @truncate(self.call(Op.DAC, SubDac.RETUNE, freq_hz, amp_dc));
    }

    pub inline fn dacPark(self: *const ApiTable) u8 {
        return @truncate(self.call(Op.DAC, SubDac.PARK, 0, 0));
    }

    pub inline fn dacStop(self: *const ApiTable) u8 {
        return @truncate(self.call(Op.DAC, SubDac.STOP, 0, 0));
    }

    pub inline fn dacStatus(self: *const ApiTable, out: *DacStatus) u8 {
        out.size = @sizeOf(DacStatus);
        return @truncate(self.call(Op.DAC, SubDac.STATUS, @intFromPtr(out), 0));
    }

    pub inline fn dacCaps(self: *const ApiTable) u32 {
        return self.call(Op.DAC, SubDac.CAPS, 0, 0);
    }

    pub inline fn adcStart(self: *const ApiTable, cfg: *const AdcConfig) u8 {
        return @truncate(self.call(Op.ADC, SubAdc.START, @intFromPtr(cfg), 0));
    }

    pub inline fn adcRead(self: *const ApiTable, dst: []u8) u16 {
        return @truncate(self.call(Op.ADC, SubAdc.READ, @intFromPtr(dst.ptr), @intCast(dst.len)));
    }

    pub inline fn adcStop(self: *const ApiTable, force: bool) u8 {
        return @truncate(self.call(Op.ADC, SubAdc.STOP, @intFromBool(force), 0));
    }

    pub inline fn adcSample(self: *const ApiTable, ch: AdcChannel, raw_ch: u8, sample_time: AdcSampleTime, oversample: u8) i32 {
        const a0 = SubAdc.SAMPLE | (@as(u32, @intFromEnum(ch)) << 8) | (@as(u32, raw_ch) << 16);
        const a1 = @as(u32, @intFromEnum(sample_time)) | (@as(u32, oversample) << 8);
        const r = self.call(Op.ADC, a0, a1, 0);
        return if (r == 0xFFFF_FFFF) -1 else @intCast(r & 0xFFFF);
    }

    pub inline fn adcStatus(self: *const ApiTable, out: *AdcStatus, clear_wd: bool) u8 {
        out.size = @sizeOf(AdcStatus);
        return @truncate(self.call(Op.ADC, SubAdc.STATUS | (@as(u32, @intFromBool(clear_wd)) << 8), @intFromPtr(out), 0));
    }

    pub inline fn adcWatchdog(self: *const ApiTable, ch: u8, low: u16, high: u16, enable: bool) u8 {
        const a0 = SubAdc.WATCHDOG | (@as(u32, ch & 0x1F) << 8);
        const a1 = @as(u32, low & 0x0FFF) | (@as(u32, high & 0x0FFF) << 16) | (@as(u32, @intFromBool(enable)) << 31);
        return @truncate(self.call(Op.ADC, a0, a1, 0));
    }

    pub inline fn adcComp(self: *const ApiTable, comp_id: u8, enable: bool, hyst: u8, vref: u8) i32 {
        const a0 = SubAdc.COMP | (@as(u32, comp_id) << 8);
        const a1 = @as(u32, @intFromBool(enable)) | (@as(u32, hyst & 0x03) << 8) | (@as(u32, vref & 0x03) << 16);
        const r = self.call(Op.ADC, a0, a1, 0);
        return if (r == 0xFFFF_FFFF) -1 else @intCast(r & 1);
    }

    pub inline fn adcCaps(self: *const ApiTable) u32 {
        return self.call(Op.ADC, SubAdc.CAPS, 0, 0);
    }

    pub inline fn registerHook(self: *const ApiTable, hook_id: u16, version: u16, handler: HookFn) bool {
        const a0 = SubProcCtl.SVC_REG | (@as(u32, hook_id) << 8);
        return self.call(Op.PROC_CTL, a0, version, @intFromPtr(handler)) == 0;
    }

    /// Call service `iface` with `(op, param)`; `null` when no provider is installed.
    pub inline fn callService(self: *const ApiTable, iface: u16, op: u32, param: ?*const anyopaque) ?u32 {
        const a0 = SubProcCtl.SVC_RES | (@as(u32, iface) << 8);
        const r = self.call(Op.PROC_CTL, a0, op, @intFromPtr(param));
        return if (r == 0xFFFF_FFFF) null else r;
    }

    pub inline fn releaseHook(self: *const ApiTable, hook_id: u16) bool {
        const a0 = SubProcCtl.SVC_REL | (@as(u32, hook_id) << 8);
        return self.call(Op.PROC_CTL, a0, 0, 0) == 0;
    }
};

pub const Event = extern struct {
    kind: u8,
    key: u8,
    flags: u8,
    reserved: u8,
    payload: u32,
};

pub const TextReq = extern struct {
    text: [*]const u8,
    x: i16,
    y: i16,
    len: u16,
    arg: i16,
    font: u8,
    color: u8,
    flags: u8,
    _pad: u8,
};

pub inline fn packXy(x: i16, y: i16) u32 {
    const ux: u32 = @as(u16, @bitCast(x));
    const uy: u32 = @as(u16, @bitCast(y));
    return ux | (uy << 16);
}

/// Divisionless `/ 10` and `% 10` for `0..=65535` on Cortex-M0+ (zero `__aeabi_uidiv`).
pub inline fn divRem10U16(val: u16) struct { q: u16, r: u8 } {
    const q: u16 = @intCast((@as(u32, val) * 52_429) >> 19);
    const r: u8 = @intCast(val - q * 10);
    return .{ .q = q, .r = r };
}
