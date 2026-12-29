//! Line-delimited JSON-RPC hardware control server (`--ctl-port`).

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::mpsc::{self, Sender};
use std::time::Duration;

pub(crate) enum CtlReq {
    Status,
    Timing,
    Framebuffer,
    PressKey { key: String, hold_ms: u64 },
    PressChord { keys: String, hold_ms: u64 },
    SetKey { key: String, down: bool },
    ReleaseAll,
    Reset { warm: bool, chord: Option<String>, chord_ms: u64 },
    SetBootMode { mode: String },
    SetBlProfile { profile: String },
    LoadFirmware { path: String },
    Halt,
    Resume,
    Step { count: u32 },
    Regs,
    BpAdd { addr: u32 },
    BpDel { addr: u32 },
    BpClear,
    BpList,
    WpAdd { addr: u32, len: u32, mode: u8 },
    WpDel { addr: u32 },
    WpClear,
    WpList,
    Peripherals,
    StudioState,
    Trace,
    SnapshotSave { name: String },
    SnapshotRestore { name: String },
    SnapshotDel { name: String },
    SnapshotList,
    SetBatteryMv { mv: u16 },
    SetTemp { deci_c: i16 },
    SetBrownout { active: bool },
    SetPowerCut { writes: i32 },
    SetFlashlight { on: bool },
    SetPowerKnob { powered: bool, volume_pct: u8 },
    SetUsb { connected: bool, charging: bool },
    SetRf { rssi_dbm: i16, carrier: bool, ctcss: bool, dcs: bool },
    SetQsb { enabled: bool },
    SetSimLevel { level: String },
    SetModel { model: String },
    SetTraffic { preset: String },
    TxCw { text: String, wpm: u16, tone_hz: u16, freq_hz: Option<u32> },
    TxAfsk { payload: Vec<u8>, baud: u16, freq_hz: Option<u32> },
    TxDtmfAir { code: String },
    RxAudioCapture { samples: usize },
    AudioStats,
    Bk4829Reg { reg: u8, val: Option<u16> },
    RfStationAdd { freq_hz: u32, rssi_dbm: i16, ctcss_deci_hz: u16, dcs: bool, label: String },
    RfStationDel { freq_hz: u32 },
    RfStationClear,
    RfStationList,
    InjectDtmf { code: String },
    InjectFsk { data: Vec<u8> },
    FskTxDrain,
    BleState,
    BleConnect { connected: bool },
    BleMode { mode: String, reboot: bool },
    BleGattWrite { uuid: u16, data: Vec<u8> },
    BleInjectRaw { data: Vec<u8> },
    BleRssiSweep,
    BleCentralScan { uuid: Option<u16> },
    BleCentralGatt { mac: [u8; 6], op: String, handle: u16, data: Vec<u8> },
    BleRawRf { freq_khz: u32, bitrate_bps: u32, deviation_hz: u32, modulation: u8, tx: Vec<u8>, rx: Vec<u8> },
    SetTurbo { turbo: bool },
    Peek { addr: u32, len: usize },
    Poke { addr: u32, data: Vec<u8> },
    ResetFaults,
    SerialLog,
    Quit,
}

pub(crate) fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 4);
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    const LUT: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        s.push(LUT[(b >> 4) as usize] as char);
        s.push(LUT[(b & 0xF) as usize] as char);
    }
    s
}

pub(crate) fn hex_decode(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    let mut i = 0;
    while i + 1 < bytes.len() {
        let hi = (bytes[i] as char).to_digit(16);
        let lo = (bytes[i + 1] as char).to_digit(16);
        if let (Some(h), Some(l)) = (hi, lo) {
            out.push(((h << 4) | l) as u8);
            i += 2;
        } else {
            i += 1;
        }
    }
    out
}

fn json_addr(line: &str, key: &str) -> Option<u32> {
    if let Some(s) = json_str(line, key) {
        let trimmed = s.trim();
        if let Some(h) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X")) {
            return u32::from_str_radix(h, 16).ok();
        }
        return trimmed.parse::<u32>().ok();
    }
    json_i64(line, key).map(|v| v as u32)
}

/// Minimal zero-dependency extractor for flat JSON string/int/bool fields.
/// Returns the text after `"key":`, skipping occurrences of `"key"` used as a value
/// (e.g. `{"cmd":"key","key":"exit"}`).
fn json_field<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let pat = format!("\"{key}\"");
    let mut from = 0;
    while let Some(off) = line[from..].find(&pat) {
        let end = from + off + pat.len();
        if let Some(rest) = line[end..].trim_start().strip_prefix(':') {
            return Some(rest.trim_start());
        }
        from = end;
    }
    None
}

fn json_str<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let rest = json_field(line, key)?;
    let inner = rest.strip_prefix('"')?;
    let end = inner.find('"')?;
    Some(&inner[..end])
}

fn json_i64(line: &str, key: &str) -> Option<i64> {
    let rest = json_field(line, key)?;
    let end = rest
        .find(|c: char| !c.is_ascii_digit() && c != '-')
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

fn json_bool(line: &str, key: &str) -> Option<bool> {
    let rest = json_field(line, key)?;
    if rest.starts_with("true") {
        Some(true)
    } else if rest.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

pub(crate) fn handle_ctl_client(stream: TcpStream, tx: Sender<(CtlReq, Sender<String>)>) {
    let mut writer = match stream.try_clone() {
        Ok(s) => s,
        Err(_) => return,
    };
    let reader = BufReader::new(stream);
    for line in reader.lines() {
        let Ok(raw) = line else { break };
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cmd = json_str(trimmed, "cmd").unwrap_or("status");
        let req = match cmd {
            "status" => CtlReq::Status,
            "timing" => CtlReq::Timing,
            "framebuffer" | "fb" => CtlReq::Framebuffer,
            "press_key" | "key" => CtlReq::PressKey {
                key: json_str(trimmed, "key").unwrap_or("menu").to_string(),
                hold_ms: json_i64(trimmed, "hold_ms").unwrap_or(120).max(20) as u64,
            },
            "press_chord" | "chord" => CtlReq::PressChord {
                keys: json_str(trimmed, "keys").unwrap_or("ptt+side2").to_string(),
                hold_ms: json_i64(trimmed, "hold_ms").unwrap_or(1200).max(45) as u64,
            },
            "set_key" => CtlReq::SetKey {
                key: json_str(trimmed, "key").unwrap_or("menu").to_string(),
                down: json_bool(trimmed, "down").unwrap_or(false),
            },
            "release_all" => CtlReq::ReleaseAll,
            "reset" => CtlReq::Reset {
                warm: json_bool(trimmed, "warm").unwrap_or(false),
                chord: json_str(trimmed, "chord").map(|s| s.to_string()),
                chord_ms: json_i64(trimmed, "hold_ms").unwrap_or(1500).max(100) as u64,
            },
            "set_boot_mode" | "boot_mode" => CtlReq::SetBootMode {
                mode: json_str(trimmed, "mode").unwrap_or("firmware").to_string(),
            },
            "set_bl_profile" | "bl_profile" => CtlReq::SetBlProfile {
                profile: json_str(trimmed, "profile").unwrap_or("uv-k1-7.02").to_string(),
            },
            "load_firmware" => CtlReq::LoadFirmware {
                path: json_str(trimmed, "path").unwrap_or("").to_string(),
            },
            "halt" | "pause" => CtlReq::Halt,
            "resume" | "continue" => CtlReq::Resume,
            "step" => CtlReq::Step {
                count: json_i64(trimmed, "count").unwrap_or(1).clamp(1, 1000) as u32,
            },
            "regs" | "registers" => CtlReq::Regs,
            "bp_add" => CtlReq::BpAdd {
                addr: json_addr(trimmed, "addr").unwrap_or(0) & !1,
            },
            "bp_del" => CtlReq::BpDel {
                addr: json_addr(trimmed, "addr").unwrap_or(0) & !1,
            },
            "bp_clear" => CtlReq::BpClear,
            "bp_list" => CtlReq::BpList,
            "wp_add" => {
                let m = match json_str(trimmed, "mode").unwrap_or("w") {
                    "r" | "read" => 1,
                    "rw" => 3,
                    _ => 2,
                };
                CtlReq::WpAdd {
                    addr: json_addr(trimmed, "addr").unwrap_or(0x2000_0000),
                    len: json_i64(trimmed, "len").unwrap_or(4).clamp(1, 256) as u32,
                    mode: m,
                }
            }
            "wp_del" => CtlReq::WpDel {
                addr: json_addr(trimmed, "addr").unwrap_or(0),
            },
            "wp_clear" => CtlReq::WpClear,
            "wp_list" => CtlReq::WpList,
            "peripherals" | "periph" => CtlReq::Peripherals,
            "studio_state" | "studio" => CtlReq::StudioState,
            "trace" => CtlReq::Trace,
            "snapshot_save" | "snap_save" => CtlReq::SnapshotSave {
                name: json_str(trimmed, "name").unwrap_or("quick").to_string(),
            },
            "snapshot_restore" | "snap_restore" => CtlReq::SnapshotRestore {
                name: json_str(trimmed, "name").unwrap_or("quick").to_string(),
            },
            "snapshot_del" | "snap_del" => CtlReq::SnapshotDel {
                name: json_str(trimmed, "name").unwrap_or("").to_string(),
            },
            "snapshot_list" | "snap_list" => CtlReq::SnapshotList,
            "set_battery_mv" => CtlReq::SetBatteryMv {
                mv: json_i64(trimmed, "mv").unwrap_or(7600).clamp(5800, 8500) as u16,
            },
            "set_temp" => CtlReq::SetTemp {
                deci_c: json_i64(trimmed, "deci_c").unwrap_or(250).clamp(-400, 1300) as i16,
            },
            "set_brownout" => CtlReq::SetBrownout {
                active: json_bool(trimmed, "active").unwrap_or(false),
            },
            "set_power_cut" => CtlReq::SetPowerCut {
                writes: json_i64(trimmed, "writes").unwrap_or(-1) as i32,
            },
            "set_flashlight" => CtlReq::SetFlashlight {
                on: json_bool(trimmed, "on").unwrap_or(true),
            },
            "set_power_knob" => CtlReq::SetPowerKnob {
                powered: json_bool(trimmed, "powered").unwrap_or(true),
                volume_pct: json_i64(trimmed, "volume_pct").unwrap_or(35).clamp(0, 100) as u8,
            },
            "set_usb" => CtlReq::SetUsb {
                connected: json_bool(trimmed, "connected").unwrap_or(true),
                charging: json_bool(trimmed, "charging").unwrap_or(false),
            },
            "set_rf" => CtlReq::SetRf {
                rssi_dbm: json_i64(trimmed, "rssi_dbm").unwrap_or(-120) as i16,
                carrier: json_bool(trimmed, "carrier").unwrap_or(false),
                ctcss: json_bool(trimmed, "ctcss").unwrap_or(false),
                dcs: json_bool(trimmed, "dcs").unwrap_or(false),
            },
            "set_qsb" => CtlReq::SetQsb {
                enabled: json_bool(trimmed, "enabled").unwrap_or(false),
            },
            "set_sim_level" | "sim_level" => CtlReq::SetSimLevel {
                level: json_str(trimmed, "level").unwrap_or("functional").to_string(),
            },
            "set_model" | "model" => CtlReq::SetModel {
                model: json_str(trimmed, "model").unwrap_or("uv-k1").to_string(),
            },
            "set_traffic" | "traffic" => CtlReq::SetTraffic {
                preset: json_str(trimmed, "preset").unwrap_or("off").to_string(),
            },
            "tx_cw" => CtlReq::TxCw {
                text: json_str(trimmed, "text").unwrap_or("CQ DE K1EMU").to_string(),
                wpm: json_i64(trimmed, "wpm").unwrap_or(18).clamp(5, 50) as u16,
                tone_hz: json_i64(trimmed, "tone_hz").unwrap_or(700).clamp(300, 2200) as u16,
                freq_hz: json_i64(trimmed, "freq_hz").map(|v| v.max(18_000_000) as u32),
            },
            "tx_afsk" | "tx_fsk_air" => {
                let payload = if let Some(h) = json_str(trimmed, "hex") {
                    hex_decode(h)
                } else {
                    json_str(trimmed, "text").unwrap_or("K1EMU>APRS:TEST").as_bytes().to_vec()
                };
                CtlReq::TxAfsk {
                    payload,
                    baud: json_i64(trimmed, "baud").unwrap_or(1200).clamp(300, 4800) as u16,
                    freq_hz: json_i64(trimmed, "freq_hz").map(|v| v.max(18_000_000) as u32),
                }
            }
            "tx_dtmf_air" => CtlReq::TxDtmfAir {
                code: json_str(trimmed, "code").unwrap_or("123#").to_string(),
            },
            "rx_audio_capture" | "audio_capture" => CtlReq::RxAudioCapture {
                samples: json_i64(trimmed, "samples").unwrap_or(256).clamp(16, 4096) as usize,
            },
            "audio_stats" => CtlReq::AudioStats,
            "bk4829_reg" => CtlReq::Bk4829Reg {
                reg: (json_addr(trimmed, "reg").unwrap_or(0) & 0x7F) as u8,
                val: json_addr(trimmed, "val").map(|v| (v & 0xFFFF) as u16),
            },
            "rf_station_add" => {
                let ctcss_deci = json_i64(trimmed, "ctcss_deci_hz")
                    .map(|v| v.clamp(0, 3000) as u16)
                    .unwrap_or_else(|| if json_bool(trimmed, "ctcss").unwrap_or(false) { 885 } else { 0 });
                CtlReq::RfStationAdd {
                    freq_hz: json_i64(trimmed, "freq_hz").unwrap_or(145_500_000).max(18_000_000) as u32,
                    rssi_dbm: json_i64(trimmed, "rssi_dbm").unwrap_or(-70) as i16,
                    ctcss_deci_hz: ctcss_deci,
                    dcs: json_bool(trimmed, "dcs").unwrap_or(false),
                    label: json_str(trimmed, "label").unwrap_or("Station").to_string(),
                }
            }
            "rf_station_del" => CtlReq::RfStationDel {
                freq_hz: json_i64(trimmed, "freq_hz").unwrap_or(0).max(0) as u32,
            },
            "rf_station_clear" => CtlReq::RfStationClear,
            "rf_station_list" => CtlReq::RfStationList,
            "inject_dtmf" => CtlReq::InjectDtmf {
                code: json_str(trimmed, "code").unwrap_or("5").to_string(),
            },
            "inject_fsk" => CtlReq::InjectFsk {
                data: hex_decode(json_str(trimmed, "hex").unwrap_or("")),
            },
            "fsk_tx_drain" => CtlReq::FskTxDrain,
            "ble_state" => CtlReq::BleState,
            "ble_connect" => CtlReq::BleConnect {
                connected: json_bool(trimmed, "connected").unwrap_or(true),
            },
            "ble_disconnect" => CtlReq::BleConnect { connected: false },
            "ble_mode" => CtlReq::BleMode {
                mode: json_str(trimmed, "mode").unwrap_or("native").to_string(),
                reboot: json_bool(trimmed, "reboot").unwrap_or(false),
            },
            "ble_gatt_write" => CtlReq::BleGattWrite {
                uuid: json_addr(trimmed, "uuid").unwrap_or(0xFFF2) as u16,
                data: if let Some(h) = json_str(trimmed, "hex") {
                    hex_decode(h)
                } else {
                    json_str(trimmed, "text").unwrap_or("").as_bytes().to_vec()
                },
            },
            "ble_inject_raw" => CtlReq::BleInjectRaw {
                data: hex_decode(json_str(trimmed, "hex").unwrap_or("")),
            },
            "ble_rssi_sweep" => CtlReq::BleRssiSweep,
            "ble_central_scan" => CtlReq::BleCentralScan {
                uuid: json_addr(trimmed, "uuid").map(|v| v as u16),
            },
            "ble_central_gatt" => {
                let raw_mac = hex_decode(json_str(trimmed, "mac").unwrap_or(""));
                let mut mac = [0u8; 6];
                if raw_mac.len() >= 6 {
                    mac.copy_from_slice(&raw_mac[..6]);
                }
                CtlReq::BleCentralGatt {
                    mac,
                    op: json_str(trimmed, "op").unwrap_or("read").to_string(),
                    handle: json_addr(trimmed, "handle").unwrap_or(0) as u16,
                    data: if let Some(h) = json_str(trimmed, "hex") {
                        hex_decode(h)
                    } else {
                        json_str(trimmed, "text").unwrap_or("").as_bytes().to_vec()
                    },
                }
            }
            "ble_raw_rf" => CtlReq::BleRawRf {
                freq_khz: json_i64(trimmed, "freq_khz").unwrap_or(2_402_000).max(0) as u32,
                bitrate_bps: json_i64(trimmed, "bitrate_bps").unwrap_or(31_250).max(0) as u32,
                deviation_hz: json_i64(trimmed, "deviation_hz").unwrap_or(15_625).max(0) as u32,
                modulation: json_i64(trimmed, "modulation").unwrap_or(1).clamp(0, 6) as u8,
                tx: hex_decode(json_str(trimmed, "tx_hex").unwrap_or("")),
                rx: hex_decode(json_str(trimmed, "rx_hex").unwrap_or("")),
            },
            "set_turbo" => CtlReq::SetTurbo {
                turbo: json_bool(trimmed, "turbo").unwrap_or(false),
            },
            "peek" | "read_mem" => CtlReq::Peek {
                addr: json_addr(trimmed, "addr").unwrap_or(0x2000_0000),
                len: json_i64(trimmed, "len").unwrap_or(64).clamp(1, 4096) as usize,
            },
            "poke" => CtlReq::Poke {
                addr: json_addr(trimmed, "addr").unwrap_or(0x2000_0000),
                data: hex_decode(json_str(trimmed, "hex").unwrap_or("")),
            },
            "reset_faults" => CtlReq::ResetFaults,
            "serial_log" | "logs" => CtlReq::SerialLog,
            "quit" | "stop" => CtlReq::Quit,
            other => {
                let _ = writeln!(writer, "{{\"ok\":false,\"error\":\"unknown cmd {other}\"}}");
                continue;
            }
        };

        let (rtx, rrx) = mpsc::channel();
        if tx.send((req, rtx)).is_err() {
            break;
        }
        if let Ok(resp) = rrx.recv_timeout(Duration::from_secs(3))
            && writeln!(writer, "{resp}").is_err()
        {
            break;
        }
    }
}

