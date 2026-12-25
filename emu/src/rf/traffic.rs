//! Simulated on-air radio traffic scheduler for lively testing & benching.
//!
//! Generates realistic repeater CW IDs, APRS/FSK telemetry bursts, DTMF autopatch tones,
//! and multi-band carrier activity without requiring external RF hardware.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrafficPreset {
    Off,
    Default,
    Repeater,
    Aprs,
    Cw,
    Pileup,
}

impl TrafficPreset {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "0" => Some(Self::Off),
            "default" | "all" | "mix" => Some(Self::Default),
            "repeater" | "rpt" => Some(Self::Repeater),
            "aprs" | "fsk" | "packet" => Some(Self::Aprs),
            "cw" | "morse" => Some(Self::Cw),
            "pileup" | "contest" | "busy" => Some(Self::Pileup),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Default => "default",
            Self::Repeater => "repeater",
            Self::Aprs => "aprs",
            Self::Cw => "cw",
            Self::Pileup => "pileup",
        }
    }
}

#[derive(Clone, Debug)]
pub enum TrafficEvent {
    CwBurst {
        freq_hz: u32,
        text: String,
        wpm: u16,
        tone_hz: u16,
    },
    AfskPacket {
        freq_hz: u32,
        payload: Vec<u8>,
        baud: u16,
    },
    DtmfBurst {
        #[allow(dead_code)]
        freq_hz: u32,
        code: String,
    },
    StationPulse {
        freq_hz: u32,
        rssi_dbm: i16,
        ctcss_deci_hz: u16,
        label: String,
    },
}

pub struct TrafficScheduler {
    pub preset: TrafficPreset,
    next_event_ms: u64,
    step_idx: u32,
}

impl TrafficScheduler {
    pub fn new(preset: TrafficPreset) -> Self {
        Self {
            preset,
            next_event_ms: 0,
            step_idx: 0,
        }
    }

    pub fn set_preset(&mut self, preset: TrafficPreset) {
        self.preset = preset;
        self.next_event_ms = 0;
        self.step_idx = 0;
    }

    pub fn tick(&mut self, now_ms: u64) -> Vec<TrafficEvent> {
        if self.preset == TrafficPreset::Off {
            return Vec::new();
        }
        if now_ms < self.next_event_ms {
            return Vec::new();
        }
        let idx = self.step_idx;
        self.step_idx = self.step_idx.wrapping_add(1);
        let mut out = Vec::new();

        match self.preset {
            TrafficPreset::Off => {}
            TrafficPreset::Cw => {
                let msgs = ["CQ DE K1EMU K", "VVV DE W1AW/B", "R K1EMU 599"];
                out.push(TrafficEvent::CwBurst {
                    freq_hz: 145_500_000,
                    text: msgs[(idx as usize) % msgs.len()].to_string(),
                    wpm: 18,
                    tone_hz: 700,
                });
                self.next_event_ms = now_ms + 8_000;
            }
            TrafficPreset::Aprs => {
                let pkt = format!("K1EMU>APRS,WIDE1-1:>Farad EMU seq={idx}");
                out.push(TrafficEvent::AfskPacket {
                    freq_hz: 144_390_000,
                    payload: pkt.into_bytes(),
                    baud: 1200,
                });
                self.next_event_ms = now_ms + 6_000;
            }
            TrafficPreset::Repeater => {
                match idx % 3 {
                    0 => out.push(TrafficEvent::CwBurst {
                        freq_hz: 433_500_000,
                        text: "DE K1RPT/R".to_string(),
                        wpm: 20,
                        tone_hz: 800,
                    }),
                    1 => out.push(TrafficEvent::DtmfBurst {
                        freq_hz: 433_500_000,
                        code: "123#".to_string(),
                    }),
                    _ => out.push(TrafficEvent::StationPulse {
                        freq_hz: 433_500_000,
                        rssi_dbm: -66,
                        ctcss_deci_hz: 885,
                        label: "70cm RPT".to_string(),
                    }),
                }
                self.next_event_ms = now_ms + 7_000;
            }
            TrafficPreset::Pileup => {
                let freqs = [145_500_000u32, 145_525_000, 145_475_000, 433_500_000];
                let f = freqs[(idx as usize) % freqs.len()];
                out.push(TrafficEvent::StationPulse {
                    freq_hz: f,
                    rssi_dbm: -62 - ((idx % 18) as i16),
                    ctcss_deci_hz: if idx % 2 == 0 { 885 } else { 0 },
                    label: format!("DX{}", 100 + (idx % 900)),
                });
                if idx % 2 == 0 {
                    out.push(TrafficEvent::CwBurst {
                        freq_hz: f,
                        text: "TEST".to_string(),
                        wpm: 26,
                        tone_hz: 650 + ((idx % 5) as u16) * 45,
                    });
                } else {
                    out.push(TrafficEvent::AfskPacket {
                        freq_hz: f,
                        payload: format!("DX{}>CQ:599", idx % 99).into_bytes(),
                        baud: 1200,
                    });
                }
                self.next_event_ms = now_ms + 3_500;
            }
            TrafficPreset::Default => {
                match idx % 4 {
                    0 => out.push(TrafficEvent::CwBurst {
                        freq_hz: 145_500_000,
                        text: "DE FARAD EMU".to_string(),
                        wpm: 18,
                        tone_hz: 700,
                    }),
                    1 => out.push(TrafficEvent::AfskPacket {
                        freq_hz: 144_390_000,
                        payload: format!("FARAD>APRS:!EMU #{idx}").into_bytes(),
                        baud: 1200,
                    }),
                    2 => out.push(TrafficEvent::DtmfBurst {
                        freq_hz: 433_500_000,
                        code: "73#".to_string(),
                    }),
                    _ => out.push(TrafficEvent::StationPulse {
                        freq_hz: 145_500_000,
                        rssi_dbm: -70,
                        ctcss_deci_hz: 0,
                        label: "2m Calling".to_string(),
                    }),
                }
                self.next_event_ms = now_ms + 7_500;
            }
        }
        out
    }
}
