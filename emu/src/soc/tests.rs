    use super::*;
    use super::boot::QS_BL_OBFUS;

    fn dummy_fw() -> Vec<u8> {
        let mut fw = vec![0xFFu8; 512];
        fw[0..4].copy_from_slice(&0x2000_4000u32.to_le_bytes());
        fw[4..8].copy_from_slice(&0x0800_2841u32.to_le_bytes());
        fw
    }

    #[test]
    fn stock_bootloader_chord_and_dfu_protocol() {
        let mut soc = Py32Soc::new(&dummy_fw(), None, true, FlashInitMode::BlankWithCalib).unwrap();
        // PTT + Side2 must NOT enter stock bootloader (reserved for Farad hooked DFU)
        soc.keypad.set_held(18, true); // PTT
        soc.keypad.set_held(1, true); // Side2
        soc.evaluate_boot_mode();
        assert!(!soc.stock_dfu_active);
        assert_eq!(soc.boot_mode_str(), "firmware");

        // PTT ONLY enters Stock Bootloader DFU mode, turns on flashlight, emits 0x0518 beacon
        soc.keypad.release_all();
        soc.keypad.set_held(18, true);
        soc.evaluate_boot_mode();
        assert!(soc.stock_dfu_active);
        assert_eq!(soc.boot_mode_str(), "bootloader_dfu");
        assert!(soc.flashlight_on());
        assert!(!soc.step_stock_bootloader(1000));
        assert!(soc.uart_tx_fifo.len() >= 44);
        assert_eq!(soc.uart_tx_fifo[0], 0xAB);
        assert_eq!(soc.uart_tx_fifo[1], 0xCD);
        // Body is XOR-obfuscated with QS_BL_OBFUS (0x18 ^ 0x16 = 0x0E, 0x05 ^ 0x6C = 0x69)
        assert_eq!(soc.uart_tx_fifo[4] ^ QS_BL_OBFUS[0], 0x18);
        assert_eq!(soc.uart_tx_fifo[5] ^ QS_BL_OBFUS[1], 0x05);
        soc.uart_tx_fifo.clear();

        // Send authentic obfuscated 0x0519 page write for page 1 and verify 0x051A ACK + flash write
        let mut body = vec![0u8; 4 + 12 + 256];
        body[0..2].copy_from_slice(&0x0519u16.to_le_bytes());
        body[2..4].copy_from_slice(&268u16.to_le_bytes());
        body[4..8].copy_from_slice(&0x1122_3344u32.to_le_bytes()); // timestamp
        body[8..10].copy_from_slice(&1u16.to_le_bytes()); // page 1
        body[10..12].copy_from_slice(&2u16.to_le_bytes()); // total 2
        body[16] = 0xA5;
        body[17] = 0x5A;
        let crc = qs_bl_crc16_xmodem(&body).to_le_bytes();
        let mut enc = body.clone();
        enc.extend_from_slice(&crc);
        qs_bl_obfuscate(&mut enc);
        let mut wire = vec![0xAB, 0xCD];
        wire.extend_from_slice(&(body.len() as u16).to_le_bytes());
        wire.extend_from_slice(&enc);
        wire.extend_from_slice(&[0xDC, 0xBA]);
        soc.uart_rx_fifo.extend(wire);
        assert!(!soc.step_stock_bootloader(1000));
        assert_eq!(soc.flash[APP_FLASH_OFFSET + 256], 0xA5);
        assert_eq!(soc.flash[APP_FLASH_OFFSET + 257], 0x5A);
        // Decode 0x051A ACK and check page index at payload[4..6] (= body[8..10])
        let ack: Vec<u8> = soc.uart_tx_fifo.drain(..).collect();
        assert_eq!(&ack[0..2], &[0xAB, 0xCD]);
        let mut ack_body = ack[4..ack.len() - 4].to_vec();
        qs_bl_obfuscate(&mut ack_body);
        assert_eq!(u16::from_le_bytes([ack_body[0], ack_body[1]]), 0x051A);
        assert_eq!(u16::from_le_bytes([ack_body[8], ack_body[9]]), 1);
        assert_eq!(u16::from_le_bytes([ack_body[10], ack_body[11]]), 0);

        // Send 0x05DD reboot command -> exits stock DFU cleanly
        let reboot_pkt: [u8; 12] = [
            0xAB, 0xCD, 0x04, 0x00, 0xDD, 0x05, 0x00, 0x00, 0xFF, 0xFF, 0xDC, 0xBA,
        ];
        soc.uart_rx_fifo.extend(reboot_pkt);
        assert!(soc.step_stock_bootloader(1000));
        assert!(!soc.stock_dfu_active);
        assert!(!soc.flashlight_on());
    }

    #[test]
    fn internal_flash_controller_unlock_erase_program_and_bl_protect() {
        let mut soc = Py32Soc::new(&dummy_fw(), None, true, FlashInitMode::BlankWithCalib).unwrap();
        // Locked by default -> write sets WRPERR
        soc.write_u32(0x0800_3000, 0x1234_5678);
        assert_ne!(soc.flash_sr & (1 << 4), 0);
        soc.write_u32(0x4002_2010, 1 << 4); // W1C

        // Unlock FLASH_CR via KEYR
        soc.write_u32(0x4002_2008, 0x4567_0123);
        soc.write_u32(0x4002_2008, 0xCDEF_89AB);
        assert_eq!(soc.flash_cr & (1 << 31), 0);

        // Bootloader region (< 0x0800_2800) remains write-protected even when unlocked
        soc.write_u32(0x4002_2014, 1 << 0); // PG
        soc.write_u32(0x0800_1000, 0xDEAD_BEEF);
        assert_ne!(soc.flash_sr & (1 << 4), 0);

        // Program + 128 B page erase in app region (>= 0x0800_2800)
        soc.write_u32(0x0800_3000, 0xCAFE_BABE);
        assert_eq!(soc.read_u32(0x0800_3000), 0xCAFE_BABE);
        soc.write_u32(0x4002_2014, 1 << 1); // PER
        soc.write_u32(0x0800_3000, 0);
        assert_eq!(soc.read_u32(0x0800_3000), 0xFFFF_FFFF);
    }

    #[test]
    fn stock_bootloader_flashlight_blink_temp_and_brownout_injection() {
        let mut soc = Py32Soc::new(&dummy_fw(), None, true, FlashInitMode::BlankWithCalib).unwrap();
        // Enter Stock Bootloader via PTT hold -> PC13 solid ON
        soc.keypad.set_held(18, true);
        soc.evaluate_boot_mode();
        assert!(soc.stock_dfu_active);
        assert!(soc.flashlight_on());

        // Direct flashlight toggle works even while in stock bootloader
        soc.set_flashlight_pin(false);
        assert!(!soc.flashlight_on());
        soc.set_flashlight_pin(true);
        assert!(soc.flashlight_on());

        // 4 x 0x0519 page writes toggle PC13 (activity blink), then >300ms idle restores solid ON
        let mut page_pkt = [0u8; 24];
        page_pkt[0..4].copy_from_slice(&[0xAB, 0xCD, 0x10, 0x00]); // plen=16
        page_pkt[4..6].copy_from_slice(&[0x19, 0x05]); // cmd=0x0519
        page_pkt[20..24].copy_from_slice(&[0xFF, 0xFF, 0xDC, 0xBA]);
        for i in 0u16..4 {
            page_pkt[12..14].copy_from_slice(&i.to_le_bytes());
            soc.uart_rx_fifo.extend(page_pkt);
            assert!(!soc.step_stock_bootloader(10_000));
        }
        assert!(
            !soc.flashlight_on(),
            "PC13 should blink OFF on 4th DFU page write"
        );
        assert!(!soc.step_stock_bootloader(350_000));
        assert!(
            soc.flashlight_on(),
            "PC13 should restore solid ON after idle"
        );

        // Die temperature injection aligns to TS_CAL1 (895 @ 25C) and TS_CAL2 (1135 @ 85C)
        soc.set_temp_deci_c(250);
        assert_eq!(soc.temp_adc_raw, 895);
        soc.set_temp_deci_c(850);
        assert_eq!(soc.temp_adc_raw, 1135);

        // PVD brownout injection sets PWR_CSR.PVDO (bit 2)
        assert_eq!(soc.read_u32(0x4000_7004) & (1 << 2), 0);
        soc.inject_vdd_brownout(true);
        assert_ne!(soc.read_u32(0x4000_7004) & (1 << 2), 0);
        soc.inject_vdd_brownout(false);
        assert_eq!(soc.read_u32(0x4000_7004) & (1 << 2), 0);

        // Physical power/volume potentiometer: click OFF blanks hardware, click ON triggers cold boot
        assert!(!soc.set_power_knob(false, 0));
        assert!(!soc.powered);
        assert_eq!(soc.volume_pct, 0);
        assert!(!soc.flashlight_on());
        assert!(!soc.stock_dfu_active);
        assert!(soc.set_power_knob(true, 62));
        assert!(soc.powered);
        assert_eq!(soc.volume_pct, 62);
    }

    #[test]
    fn stock_bootloader_xor_packed_flash_and_no_boot_loop() {
        let mut init_img = vec![0u8; 256];
        init_img[0..4].copy_from_slice(&0x2000_4000u32.to_le_bytes());
        init_img[4..8].copy_from_slice(&0x0800_2809u32.to_le_bytes());
        let mut soc = Py32Soc::new(&init_img, None, true, FlashInitMode::BlankWithCalib).unwrap();

        // One-shot RTC bootloader tag must enter DFU once and NOT loop on subsequent warm reset
        soc.rtc_bkp[10] = 0x4B52_0001;
        soc.evaluate_boot_mode();
        assert!(soc.stock_dfu_active);
        assert_eq!(soc.rtc_bkp[10], 0);
        soc.warm_reset_peripherals();
        assert!(
            !soc.stock_dfu_active,
            "must not stay stuck in bootloader after one-shot RTC tag"
        );

        // Force bootloader mode and flash an XOR-packed (`pack.py`) firmware page 0
        soc.force_boot_mode("bootloader");
        assert!(soc.stock_dfu_active);
        let mut raw_page = vec![0xA5u8; 256];
        raw_page[0..4].copy_from_slice(&0x2000_3F00u32.to_le_bytes());
        raw_page[4..8].copy_from_slice(&0x0800_2901u32.to_le_bytes());
        let mut packed_page = raw_page.clone();
        qs_bl_obfuscate(&mut packed_page);

        let mut pkt = vec![0xAB, 0xCD, 0x10, 0x01]; // plen = 272 (4 + 12 + 256)
        pkt.extend_from_slice(&[0x19, 0x05, 0x0C, 0x01]);
        pkt.extend_from_slice(&[0u8; 12]); // ts=0, page=0, total=0, pad=0
        pkt.extend_from_slice(&packed_page);
        pkt.extend_from_slice(&[0x00, 0x00, 0xDC, 0xBA]);
        soc.uart_rx_fifo.extend(pkt);
        assert!(!soc.step_stock_bootloader(1000));
        assert!(
            soc.stock_dfu_packed_xor,
            "must auto-detect pack.py XOR-obfuscated image"
        );
        assert_eq!(
            &soc.flash[APP_FLASH_OFFSET..APP_FLASH_OFFSET + 8],
            &raw_page[0..8],
            "unpacked ARMv6-M vectors must be written cleanly to app flash"
        );

        // Reboot command cleanly exits bootloader and wipes stale UART/SRAM
        soc.sram[0] = 0xEE;
        soc.uart_rx_fifo.extend([
            0xAB, 0xCD, 0x04, 0x00, 0xDD, 0x05, 0x00, 0x00, 0x00, 0x00, 0xDC, 0xBA,
        ]);
        assert!(soc.step_stock_bootloader(1000));
        assert!(!soc.stock_dfu_active);
        assert_eq!(soc.sram[0], 0);
        assert!(soc.uart_tx_fifo.is_empty());

        // Hot-load helper + SRAM poke
        assert!(soc.poke_sram_u8(0x2000_0010, 0x5A));
        assert_eq!(soc.read_u8(0x2000_0010), 0x5A);
        let vtor = soc.load_firmware_bytes(&packed_page).unwrap();
        assert_eq!(vtor, FLASH_BASE + APP_FLASH_OFFSET as u32);
        assert!(!soc.stock_dfu_active);
    }

    #[test]
    fn k10pro_board_autodetect_lcd_a0_rgb_and_power_sense() {
        // Raw UV-K10 Pro firmware image with vector table at 0x0800_2000 (8 KiB 8.0x bootloader)
        let mut k10_img = vec![0xFFu8; 256];
        k10_img[0..4].copy_from_slice(&0x2000_3F00u32.to_le_bytes());
        k10_img[4..8].copy_from_slice(&0x0800_2101u32.to_le_bytes());
        let mut soc = Py32Soc::new(&k10_img, None, true, FlashInitMode::Normal).unwrap();
        let vtor = soc.load_firmware_bytes(&k10_img).unwrap();
        assert_eq!(
            vtor, 0x0800_2000,
            "K10 Pro raw binary must load at 0x0800_2000"
        );
        assert!(
            soc.is_k10pro,
            "K10 Pro board profile must auto-detect from 0x0800_2000 VTOR"
        );

        // PF2 drives LCD_A0 on K10 Pro (not PA6)
        soc.gpio[5].odr &= !(1 << 2);
        assert!(!soc.lcd_dc_high());
        soc.gpio[5].odr |= 1 << 2;
        assert!(soc.lcd_dc_high());

        // RGB backlight (PB6 / PA15 / PB5)
        soc.gpio[1].odr &= !((1 << 6) | (1 << 5));
        soc.gpio[0].odr &= !(1 << 15);
        assert!(!soc.backlight_on());
        soc.gpio[1].odr |= 1 << 6;
        assert!(soc.backlight_on());

        // PB7 POWER_SENSE reflects powered state
        soc.powered = true;
        let idr_on = soc.read_u32(0x5000_0410);
        assert_ne!(idr_on & (1 << 7), 0, "PB7 must read HIGH when powered");
        soc.powered = false;
        let idr_off = soc.read_u32(0x5000_0410);
        assert_eq!(
            idr_off & (1 << 7),
            0,
            "PB7 must read LOW when power knob is OFF"
        );

        // PC13 active-low PTT (bit 18) and PF8/PB15 K10 Pro matrix column 0 (Menu = bit 2)
        soc.keypad.set_held(18, true);
        assert_eq!(
            soc.read_u32(0x5000_0810) & (1 << 13),
            0,
            "PC13 must read LOW when PTT held"
        );
        soc.keypad.set_held(18, false);
        assert_ne!(
            soc.read_u32(0x5000_0810) & (1 << 13),
            0,
            "PC13 must read HIGH when PTT released"
        );

        // Drive PF8 LOW (col 0 output) and hold Menu (bit 2 -> row 0 = PB15)
        soc.gpio[5].moder = (soc.gpio[5].moder & !(0b11 << 16)) | (0b01 << 16);
        soc.gpio[5].odr &= !(1 << 8);
        soc.keypad.set_held(2, true);
        assert_eq!(
            soc.read_u32(0x5000_0410) & (1 << 15),
            0,
            "PB15 must read LOW when PF8=0 and Menu held"
        );
        soc.keypad.set_held(2, false);
        assert_ne!(
            soc.read_u32(0x5000_0410) & (1 << 15),
            0,
            "PB15 must read HIGH when Menu released"
        );

        // K10 Pro extra row PA8: A/B (PF8=0 + bit 20), V/M (PB4=0 + bit 21), Band (PA14=0 + bit 22), Side3 (PB13 + bit 19)
        soc.keypad.set_held(20, true);
        assert_eq!(
            soc.read_u32(0x5000_0010) & (1 << 8),
            0,
            "PA8 must read LOW when PF8=0 and A/B held"
        );
        soc.keypad.set_held(20, false);
        assert_ne!(
            soc.read_u32(0x5000_0010) & (1 << 8),
            0,
            "PA8 must read HIGH when A/B released"
        );
        soc.gpio[5].odr |= 1 << 8;

        soc.gpio[1].moder = (soc.gpio[1].moder & !(0b11 << 8)) | (0b01 << 8);
        soc.gpio[1].odr &= !(1 << 4);
        soc.keypad.set_held(21, true);
        assert_eq!(
            soc.read_u32(0x5000_0010) & (1 << 8),
            0,
            "PA8 must read LOW when PB4=0 and V/M held"
        );
        soc.keypad.set_held(21, false);
        soc.gpio[1].odr |= 1 << 4;

        soc.gpio[0].moder = (soc.gpio[0].moder & !(0b11 << 28)) | (0b01 << 28);
        soc.gpio[0].odr &= !(1 << 14);
        soc.keypad.set_held(22, true);
        assert_eq!(
            soc.read_u32(0x5000_0010) & (1 << 8),
            0,
            "PA8 must read LOW when PA14=0 and Band held"
        );
        soc.keypad.set_held(22, false);
        soc.gpio[0].odr |= 1 << 14;

        soc.keypad.set_held(19, true);
        assert_eq!(
            soc.read_u32(0x5000_0410) & (1 << 13),
            0,
            "PB13 must read LOW when Side3 held"
        );
        soc.keypad.set_held(19, false);

        // dfu_hook VTOR (0x2000_3400) reports bootloader_dfu mode
        soc.scb_vtor = 0x2000_3400;
        assert_eq!(soc.boot_mode_str(), "bootloader_dfu");
    }

    #[test]
    fn k10pro_stock_bootloader_02c0_protocol_lcd_bar_and_moto_profile() {
        let mut k10_img = vec![0xFFu8; 256];
        k10_img[0..4].copy_from_slice(&0x2000_3F00u32.to_le_bytes());
        k10_img[4..8].copy_from_slice(&0x0800_2101u32.to_le_bytes());
        let mut soc = Py32Soc::new(&k10_img, None, true, FlashInitMode::BlankWithCalib).unwrap();
        assert_eq!(soc.bl_profile, BootloaderProfile::UvK10ProStock802);

        // Force DFU -> authentic K10 Pro startup box on ST7565 & state=1 at 0x2000_0020
        soc.force_boot_mode("bootloader");
        assert!(soc.stock_dfu_active);
        assert_eq!(soc.sram[0x20], 1);
        assert_eq!(
            soc.lcd.gram[2 * 128 + 4],
            0x80,
            "stock K10Pro startup box top edge"
        );
        assert_eq!(
            soc.lcd.gram[4 * 128 + 4],
            0x01,
            "stock K10Pro startup box bottom edge"
        );

        // Beacon emits 0x02C0 with "8.02.05"
        assert!(!soc.step_stock_bootloader(1000));
        let beacon: Vec<u8> = soc.uart_tx_fifo.drain(..).collect();
        assert!(beacon.len() >= 44 && beacon[0] == 0xAB && beacon[1] == 0xCD);
        let mut body = beacon[4..40].to_vec();
        qs_bl_obfuscate(&mut body);
        assert_eq!(u16::from_le_bytes([body[0], body[1]]), 0x02C0);
        assert_eq!(&body[20..27], b"8.02.05");

        // 0x02D8 handshake sets 0x2000_0022 = 1
        let mut hs_pkt = vec![0xAB, 0xCD, 0x08, 0x00, 0xD8, 0x02, 0x04, 0x00];
        hs_pkt.extend_from_slice(b"8.02");
        hs_pkt.extend_from_slice(&[0x00, 0x00, 0xDC, 0xBA]);
        soc.uart_rx_fifo.extend(hs_pkt);
        assert!(!soc.step_stock_bootloader(1000));
        assert_eq!(
            soc.sram[0x22], 1,
            "K10Pro 0x02D8 handshake must set 0x2000_0022 = 1"
        );

        // 0x02C1 page 0 of 4 writes to 0x0800_2000, emits 0x02C2 ACK, and draws Page-3 progress stripe
        let mut pg0 = vec![0x5Au8; 256];
        pg0[0..4].copy_from_slice(&0x2000_3E00u32.to_le_bytes());
        pg0[4..8].copy_from_slice(&0x0800_20D5u32.to_le_bytes());
        let mut pkt = vec![0xAB, 0xCD, 0x10, 0x01, 0xC1, 0x02, 0x0C, 0x01];
        pkt.extend_from_slice(&0x1122_3344u32.to_le_bytes()); // ts
        pkt.extend_from_slice(&0u16.to_le_bytes()); // page 0
        pkt.extend_from_slice(&4u16.to_le_bytes()); // total 4
        pkt.extend_from_slice(&0u32.to_le_bytes()); // pad
        pkt.extend_from_slice(&pg0);
        pkt.extend_from_slice(&[0x00, 0x00, 0xDC, 0xBA]);
        soc.uart_rx_fifo.extend(pkt);
        assert!(!soc.step_stock_bootloader(1000));
        assert_eq!(soc.sram[0x20], 2, "state=2 while flashing");
        assert_eq!(u16::from_le_bytes([soc.sram[0x26], soc.sram[0x27]]), 4);
        assert_eq!(
            &soc.flash[K10PRO_APP_FLASH_OFFSET..K10PRO_APP_FLASH_OFFSET + 8],
            &pg0[0..8]
        );
        let bar_col = soc.sram[0x21] as usize;
        assert!((4..=123).contains(&bar_col));
        assert_eq!(
            soc.lcd.gram[3 * 128 + bar_col],
            0xFF,
            "stock BL drew Page-3 progress stripe"
        );

        // Verify Moto UF2 profile switches bootloader ROM cleanly
        soc.set_bl_profile(BootloaderProfile::MotoUf2);
        assert_eq!(soc.bl_profile, BootloaderProfile::MotoUf2);
        assert_eq!(&soc.flash[0x120..0x124], b"Moto");
    }

    #[test]
    fn real_compiled_dfu_hook_overwrites_k10pro_stock_lcd_and_tracks_progress() {
        let hook_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../target/packages/sys/dfu/dfu_hook.bin");
        let Ok(hook_bin) = std::fs::read(&hook_path) else {
            // Skip gracefully if `dfu.mod` has not been built yet in a clean checkout
            return;
        };
        assert!(
            hook_bin.len() <= 2560,
            "dfu_hook.bin must fit in 2560 B window"
        );

        let mut k10_img = vec![0xFFu8; 256];
        k10_img[0..4].copy_from_slice(&0x2000_3F00u32.to_le_bytes());
        k10_img[4..8].copy_from_slice(&0x0800_2101u32.to_le_bytes());
        let mut soc = Py32Soc::new(&k10_img, None, true, FlashInitMode::BlankWithCalib).unwrap();
        soc.force_boot_mode("bootloader");
        // Verify stock K10Pro startup box is currently on LCD
        assert_eq!(soc.lcd.gram[2 * 128 + 4], 0x80);

        // Stage DFU hook runtime in Upper SRAM exactly as `dfu.c::handoff_to_bootloader` does:
        // - DFU_SRAM_SPLASH (0x2000_2E00): PackBits RLE for 1024 B of 0x55 (8 x (0x81, 0x55))
        for p in 0..8 {
            soc.sram[0x2E00 + p * 2] = 129; // 257 - 129 = 128 copies
            soc.sram[0x2E00 + p * 2 + 1] = 0x55;
        }
        // - DFU_SRAM_VTOR (0x2000_3400): vector[15] = 0x2000_3601 (dfu_systick_isr)
        soc.sram[0x3400..0x3404].copy_from_slice(&0x2000_2D80u32.to_le_bytes());
        soc.sram[0x3404..0x3408].copy_from_slice(&0x0800_0105u32.to_le_bytes()); // __main wfi loop
        soc.sram[0x343C..0x3440].copy_from_slice(&0x2000_3601u32.to_le_bytes()); // SysTick
        // - KBHP_SRAM_ADDR (0x2000_35C0): valid KBHP envelope for UV-K10 Pro
        soc.sram[0x35C0..0x35C4].copy_from_slice(&0x5048_424Bu32.to_le_bytes()); // "KBHP"
        soc.sram[0x35CC..0x35D0].copy_from_slice(&0x5153_0102u32.to_le_bytes()); // UV-K10 Pro
        soc.sram[0x35E8..0x35EC].copy_from_slice(&0x0800_2000u32.to_le_bytes()); // app_flash_base
        // - DFU_SRAM_STATE (0x2000_34C0): FLAG_STOCK_K1(1) | FLAG_ARROW_VIS(0x10) | FLAG_KBHP_VALID(0x80) | FLAG_K10PRO(0x200)
        let flags: u32 = 0x01 | 0x10 | 0x80 | 0x200;
        soc.sram[0x34C0..0x34C4].copy_from_slice(&flags.to_le_bytes());
        soc.sram[0x34CC..0x34D0].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // last_capsule
        soc.sram[0x34D4..0x34D8].copy_from_slice(&0x2000_35C0u32.to_le_bytes()); // kbhp_addr
        soc.sram[0x34DC..0x34E0].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes()); // last_banner/led
        soc.sram[0x34E4..0x34E8].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes()); // elapsed/cutout
        // - DFU_SRAM_CODE (0x2000_3600): actual compiled dfu_hook.bin
        soc.sram[0x3600..0x3600 + hook_bin.len()].copy_from_slice(&hook_bin);

        // Configure hardware state as after `SystemInit()` + `SCB->VTOR = DFU_SRAM_VTOR`
        soc.scb_vtor = 0x2000_3400;
        soc.rcc_apb2enr |= 1 << 12; // SPI1EN
        soc.gpio[1].odr = (1 << 2) | (1 << 6) | (1 << 8) | (1 << 9); // PB2 CS=HI, PB6 RLED, PB8/PB9 I2C1
        soc.gpio[1].moder = (1 << 12) | (2 << 16) | (2 << 18); // sentinel MODER for PB6/PB8/PB9
        let saved_pb_moder = soc.gpio[1].moder;
        let saved_pb_i2c_rled = soc.gpio[1].odr & ((1 << 6) | (1 << 8) | (1 << 9));

        let mut cpu = crate::cpu::CortexM0Plus::new(&mut soc);
        // Simulate `handoff_to_bootloader()` jumping into __main with VTOR relocated to DFU_SRAM_VTOR
        soc.scb_vtor = 0x2000_3400;
        cpu.msp = 0x2000_2D80;
        cpu.pc = 0x0800_0104; // __main wfi loop
        cpu.primask = 0;

        let fire_systick = |cpu: &mut crate::cpu::CortexM0Plus, soc: &mut Py32Soc| {
            soc.systick_pending = true;
            cpu.halted_wfi = false;
            for _ in 0..80_000 {
                cpu.step(soc, true);
                if (cpu.xpsr & 0x3F) == 0 && cpu.halted_wfi {
                    break;
                }
            }
            assert_eq!(
                cpu.hardfault_count, 0,
                "dfu_hook.bin must execute with zero HardFaults"
            );
        };

        // Fire 16 SysTick ticks -> at tick 15, hook overwrites stock K10Pro startup box with Farad RLE screen!
        let feeds_before = soc.iwdg_feeds;
        for _ in 0..16 {
            fire_systick(&mut cpu, &mut soc);
        }
        assert!(
            soc.iwdg_feeds >= feeds_before + 16,
            "dfu_hook.bin must feed IWDG on every 30 Hz tick"
        );
        let latched_flags = u32::from_le_bytes(soc.sram[0x34C0..0x34C4].try_into().unwrap());
        assert_ne!(
            latched_flags & 0x400,
            0,
            "FLAG_K10_SPLASH must latch once stock box is overwritten"
        );
        assert_eq!(
            soc.lcd.gram[2 * 128 + 4],
            0x55,
            "stock startup box must be completely overwritten"
        );
        assert_eq!(
            soc.lcd.gram[7 * 128 + 120],
            0x55,
            "full 8-page Farad DFU screen restored via PF2 A0"
        );

        // Now simulate stock K10Pro BL flashing page 1 of 4 via 0x02C1 -> draws stock 0xFF stripe on Page 3!
        let mut pkt = vec![0xAB, 0xCD, 0x10, 0x01, 0xC1, 0x02, 0x0C, 0x01];
        pkt.extend_from_slice(&0x0102_0304u32.to_le_bytes());
        pkt.extend_from_slice(&1u16.to_le_bytes()); // page 1 (2nd page, 50%)
        pkt.extend_from_slice(&4u16.to_le_bytes()); // total 4
        pkt.extend_from_slice(&0u32.to_le_bytes());
        pkt.extend_from_slice(&[0xCCu8; 256]);
        pkt.extend_from_slice(&[0x00, 0x00, 0xDC, 0xBA]);
        soc.uart_rx_fifo.extend(pkt);
        assert!(!soc.step_stock_bootloader(1000));
        let bar_col = soc.sram[0x21] as usize;
        assert_eq!(
            soc.lcd.gram[3 * 128 + bar_col],
            0xFF,
            "stock BL wrote Page-3 stripe"
        );

        // Fire 1 more SysTick -> hook immediately scrubs stock Page-3 stripe, draws Farad Page-4 bar, and mirrors KBHP!
        fire_systick(&mut cpu, &mut soc);
        assert_eq!(
            soc.lcd.gram[3 * 128 + bar_col],
            0x55,
            "dfu_hook.bin must immediately scrub stock BL Page-3 progress stripe"
        );
        assert_eq!(
            soc.lcd.gram[4 * 128 + 12],
            0x78,
            "dfu_hook.bin must render Farad Page-4 rounded progress bar cap at col 12"
        );
        assert_eq!(
            soc.sram[0x35F0], 4,
            "KBHP live status must report 4 (Flashing)"
        );
        assert_eq!(soc.sram[0x35F1], 0, "KBHP live_err must be 0 when healthy");
        assert_ne!(
            soc.sram[0x35F3] & 0x04,
            0,
            "KBHP live_flags must set FLASH_DIRTY (0x04)"
        );
        assert_eq!(
            u16::from_le_bytes([soc.sram[0x35F4], soc.sram[0x35F5]]),
            2,
            "KBHP flashed_pages = 2"
        );
        assert_eq!(
            u16::from_le_bytes([soc.sram[0x35F6], soc.sram[0x35F7]]),
            4,
            "KBHP total_pages = 4"
        );
        assert_eq!(
            soc.gpio[1].moder, saved_pb_moder,
            "K10Pro PB6/PB8/PB9 MODER must never be clobbered"
        );
        assert_eq!(
            soc.gpio[1].odr & ((1 << 6) | (1 << 8) | (1 << 9)),
            saved_pb_i2c_rled,
            "K10Pro PB6 RLED & PB8/PB9 I2C1 must never be clobbered"
        );

        // Flash final page (page 3 of 4) -> state=3 (Done) -> KBHP live_flags sets VERIFY_OK (0x08)
        let mut pkt_done = vec![0xAB, 0xCD, 0x10, 0x01, 0xC1, 0x02, 0x0C, 0x01];
        pkt_done.extend_from_slice(&0x0102_0304u32.to_le_bytes());
        pkt_done.extend_from_slice(&3u16.to_le_bytes()); // page 3 (4th of 4)
        pkt_done.extend_from_slice(&4u16.to_le_bytes()); // total 4
        pkt_done.extend_from_slice(&0u32.to_le_bytes());
        pkt_done.extend_from_slice(&[0xDDu8; 256]);
        pkt_done.extend_from_slice(&[0x00, 0x00, 0xDC, 0xBA]);
        soc.uart_rx_fifo.extend(pkt_done);
        let _ = soc.step_stock_bootloader(1000);
        fire_systick(&mut cpu, &mut soc);
        assert_eq!(soc.sram[0x35F0], 5, "KBHP live status must report 5 (Done)");
        assert_eq!(
            soc.sram[0x35F3] & 0x0C,
            0x08,
            "KBHP live_flags must set VERIFY_OK (0x08) and clear FLASH_DIRTY on Done"
        );
    }

    #[test]
    fn real_compiled_dfu_hook_tracks_uv_k1_0519_flashing_and_kbhp() {
        let hook_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../target/packages/sys/dfu/dfu_hook.bin");
        let Ok(hook_bin) = std::fs::read(&hook_path) else {
            return;
        };

        let mut soc = Py32Soc::new(&dummy_fw(), None, true, FlashInitMode::BlankWithCalib).unwrap();
        assert_eq!(soc.bl_profile, BootloaderProfile::UvK1Stock702);
        soc.force_boot_mode("bootloader");
        soc.lcd.display_on = true;

        // Stage DFU hook for UV-K1 (FLAG_K10PRO = 0, PA6 LCD_A0, 0x0800_2800 app base)
        soc.sram[0x3400..0x3404].copy_from_slice(&0x2000_2C00u32.to_le_bytes());
        soc.sram[0x3404..0x3408].copy_from_slice(&0x0800_0105u32.to_le_bytes());
        soc.sram[0x343C..0x3440].copy_from_slice(&0x2000_3601u32.to_le_bytes());
        soc.sram[0x35C0..0x35C4].copy_from_slice(&0x5048_424Bu32.to_le_bytes());
        soc.sram[0x35CC..0x35D0].copy_from_slice(&0x5153_0101u32.to_le_bytes()); // UV-K1
        soc.sram[0x35E8..0x35EC].copy_from_slice(&0x0800_2800u32.to_le_bytes());
        let flags: u32 = 0x01 | 0x10 | 0x80; // FLAG_STOCK_K1 | FLAG_ARROW_VIS | FLAG_KBHP_VALID
        soc.sram[0x34C0..0x34C4].copy_from_slice(&flags.to_le_bytes());
        soc.sram[0x34CC..0x34D0].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        soc.sram[0x34D4..0x34D8].copy_from_slice(&0x2000_35C0u32.to_le_bytes());
        soc.sram[0x34DC..0x34E0].copy_from_slice(&0x00FF_FFFFu32.to_le_bytes());
        soc.sram[0x34E4..0x34E8].copy_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        soc.sram[0x3600..0x3600 + hook_bin.len()].copy_from_slice(&hook_bin);

        soc.rcc_apb2enr |= 1 << 12; // SPI1EN
        soc.gpio[1].odr |= 1 << 2; // PB2 CS=HI
        let mut cpu = crate::cpu::CortexM0Plus::new(&mut soc);
        soc.scb_vtor = 0x2000_3400;
        cpu.msp = 0x2000_2C00;
        cpu.pc = 0x0800_0104;
        cpu.primask = 0;

        // Flash UV-K1 page 2 of 8 via 0x0519
        let mut pkt = vec![0xAB, 0xCD, 0x10, 0x01, 0x19, 0x05, 0x0C, 0x01];
        pkt.extend_from_slice(&0x5566_7788u32.to_le_bytes());
        pkt.extend_from_slice(&2u16.to_le_bytes()); // page 2 (3rd page)
        pkt.extend_from_slice(&8u16.to_le_bytes()); // total 8
        pkt.extend_from_slice(&0u32.to_le_bytes());
        pkt.extend_from_slice(&[0xBBu8; 256]);
        pkt.extend_from_slice(&[0x00, 0x00, 0xDC, 0xBA]);
        soc.uart_rx_fifo.extend(pkt);
        assert!(!soc.step_stock_bootloader(1000));

        // Fire SysTick -> UV-K1 hook renders Page-4 bar via PA6 A0 and updates KBHP telemetry
        soc.systick_pending = true;
        cpu.halted_wfi = false;
        for _ in 0..80_000 {
            cpu.step(&mut soc, true);
            if (cpu.xpsr & 0x3F) == 0 && cpu.halted_wfi {
                break;
            }
        }
        assert_eq!(cpu.hardfault_count, 0);
        assert_eq!(
            soc.lcd.gram[4 * 128 + 12],
            0x78,
            "UV-K1 hook must render Page-4 progress bar via PA6 A0"
        );
        assert_eq!(soc.sram[0x35F0], 4, "UV-K1 KBHP status = Flashing");
        assert_eq!(soc.sram[0x35F1], 0, "UV-K1 KBHP live_err = 0");
        assert_ne!(
            soc.sram[0x35F3] & 0x04,
            0,
            "UV-K1 KBHP live_flags must set FLASH_DIRTY (0x04)"
        );
        assert_eq!(
            u16::from_le_bytes([soc.sram[0x35F4], soc.sram[0x35F5]]),
            3,
            "UV-K1 KBHP flashed_pages = 3"
        );
        assert_eq!(
            u16::from_le_bytes([soc.sram[0x35F6], soc.sram[0x35F7]]),
            8,
            "UV-K1 KBHP total_pages = 8"
        );
        assert!(
            soc.dfu_telemetry_json()
                .contains("\"bl_profile\":\"uv-k1-7.02\"")
        );
    }

    #[test]
    fn gpio_lckr_enforces_pin_locks_and_ioprstr_unlocks_and_stub_bl_clears_sram() {
        let mut img = vec![0xFFu8; 512];
        img[0..4].copy_from_slice(&0x2000_4000u32.to_le_bytes());
        img[4..8].copy_from_slice(&0x0800_2881u32.to_le_bytes());
        let mut soc = Py32Soc::new(&img, None, true, FlashInitMode::Normal).unwrap();

        // Configure PB10 as output (01) and PB3 as input (00), then lock PB10 via 3-step LCKK sequence
        soc.write_u32(0x5000_0400, 1 << 20);
        let mask = 1u32 << 10;
        soc.write_u32(0x5000_041C, (1 << 16) | mask);
        soc.write_u32(0x5000_041C, mask);
        soc.write_u32(0x5000_041C, (1 << 16) | mask);
        assert_eq!(soc.read_u32(0x5000_041C), (1 << 16) | mask);

        // Writes to locked PB10 MODER are ignored, while unlocked PB3 MODER still updates
        soc.write_u32(0x5000_0400, 1 << 6);
        assert_eq!(
            soc.read_u32(0x5000_0400) & (3 << 20),
            1 << 20,
            "locked PB10 must stay output"
        );
        assert_eq!(
            soc.read_u32(0x5000_0400) & (3 << 6),
            1 << 6,
            "unlocked PB3 must remain writable"
        );

        // RCC_IOPRSTR bit 1 (GPIOB) unlocks PB10
        soc.write_u32(0x4002_1024, 1 << 1);
        assert_eq!(soc.read_u32(0x5000_041C), 0);
        soc.write_u32(0x5000_0400, 0);
        assert_eq!(soc.read_u32(0x5000_0400) & (3 << 20), 0);

        // on_stub_bl_entry clears stale OS SRAM at 0x2000_0020..0x2000_0028 and enters standby (state=1)
        soc.sram[0x20..0x28].copy_from_slice(&[173, 28, 0x52, 0x1C, 0xF7, 0xE7, 1, 2]);
        soc.on_stub_bl_entry();
        assert_eq!(&soc.sram[0x20..0x28], &[1, 0, 0, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn silicon_audio_dma_dac1_awd_and_k10pro_ble_usart3() {
        let mut fw = vec![0u8; 256];
        fw[0..4].copy_from_slice(&0x2000_3F00u32.to_le_bytes());
        fw[4..8].copy_from_slice(&0x0800_2801u32.to_le_bytes());
        let mut soc = Py32Soc::new(&fw, None, true, FlashInitMode::BlankWithCalib).unwrap();

        // TIM6 & DAC1 (PA4)
        soc.write_u32(0x4000_102C, 1999);
        assert_eq!(soc.read_u32(0x4000_102C), 1999);
        soc.write_u32(0x4000_7400, 1); // DAC1 EN
        soc.write_u32(0x4000_7408, 3000);
        assert_eq!(soc.read_u32(0x4000_742C), 3000);
        assert!(soc.dac_enabled());

        // ADC1 regular CH9 (PB1 APRS_AF) + AWD + DMA1_Ch1 circular ping-pong
        soc.write_u32(0x4001_0008, 0x00); // SYSCFG_CFGR3: Ch1 = ADC1 (0x00)
        soc.write_u32(0x4001_2428, 3500); // HTR
        soc.write_u32(0x4001_242C, 500); // LTR
        soc.write_u32(0x4001_2404, 1 << 23); // AWDEN
        soc.write_u32(0x4001_2408, 1 << 8); // DMA enable
        soc.write_u32(0x4001_2438, 9); // SQR3 = CH9
        soc.write_u32(0x4002_0014, 0x2000_0200); // CMAR
        soc.write_u32(0x4002_000C, 4); // CNDTR = 4 samples
        soc.write_u32(
            0x4002_0008,
            (1 << 0) | (1 << 1) | (1 << 2) | (1 << 5) | (1 << 7),
        ); // EN|TCIE|HTIE|CIRC|MINC
        soc.feed_audio_dma(&[1000, 2048, 3000, 3900]);
        assert_eq!(u16::from_le_bytes([soc.sram[0x200], soc.sram[0x201]]), 1000);
        assert_eq!(u16::from_le_bytes([soc.sram[0x206], soc.sram[0x207]]), 3900);
        assert_ne!(
            soc.adc_sr & 1,
            0,
            "AWD flag must latch when sample exceeds HTR"
        );
        assert_ne!(soc.dma_isr & (1 << 1), 0, "TCIF1 must latch at buffer wrap");
        assert_ne!(soc.dma_isr & (1 << 2), 0, "HTIF1 must latch at half buffer");

        // Regular software conversion on CH9 reads live AF sample
        soc.write_u32(0x4001_2408, 1 << 22);
        assert_eq!(soc.read_u32(0x4001_2450), 3900);

        // UV-K10 Pro PHY6235SC BLE AT command responder over USART3
        soc.set_model(ModelId::UvK10Pro);
        soc.ble.set_powered(true);
        let mut ready = String::new();
        while (soc.read_u32(0x4000_4800) & (1 << 5)) != 0 {
            ready.push(soc.read_u32(0x4000_4804) as u8 as char);
        }
        assert!(ready.contains("BLE CHIP RDY"), "got: {ready:?}");
        for &b in b"AT\r\n" {
            soc.write_u32(0x4000_4804, b as u32);
        }
        let mut reply = String::new();
        while (soc.read_u32(0x4000_4800) & (1 << 5)) != 0 {
            reply.push(soc.read_u32(0x4000_4804) as u8 as char);
        }
        assert!(reply.contains("OK"), "got: {reply:?}");

        // CTC (0x4000_6C00), COMP1..3 (0x4001_0200), OPA1..3 (0x4001_0300)
        soc.write_u32(0x4000_6C00, 0x0041);
        assert_eq!(soc.read_u32(0x4000_6C00), 0x0041);
        assert_eq!(soc.read_u32(0x4000_6C08) & 0x3, 0x3);
        soc.write_u32(0x4001_0200, 0x01);
        soc.write_u32(0x4001_0300, 0x03);
        assert_eq!(soc.read_u32(0x4001_0200), 0x01);
        assert_eq!(soc.read_u32(0x4001_0300), 0x03);
    }

    #[test]
    fn uvk10pro_gnss_bk4829_gpio6_mux_and_casic_roundtrip() {
        let mut soc = Py32Soc::new(&[], None, true, FlashInitMode::BlankWithCalib).unwrap();
        soc.set_model(ModelId::UvK10Pro);

        // BK4829 REG_33 bit 6 (GPIO0 = 5R_EN) and bit 5 (GPIO1 = 5T_EN) MUST NOT power GNSS/BLE
        soc.bk4829.regs[0x33] = (1 << 6) | (1 << 5);
        soc.sync_gpio_side_effects();
        assert!(!soc.gnss.powered, "GPIO0 (bit 6) must not power GNSS");
        assert!(!soc.ble.powered, "GPIO1 (bit 5) must not power BLE");

        // BK4829 REG_33 bit 0 (0x0001 = GPIO6 = GPS_EN) powers GNSS + flips BL1551B USART1 mux
        soc.bk4829.regs[0x33] = 0x0001;
        soc.sync_gpio_side_effects();
        assert!(soc.gnss.powered, "GPIO6 (bit 0) must power ATGM336H GNSS");
        assert!(!soc.ble.powered, "BLE must stay off when only bit 0 is set");

        // Writing CASIC commands to USART1_DR routes into ATGM336H (not K-plug uart_tx_fifo)
        soc.uart_tx_fifo.clear();
        for &b in b"$PCAS04,7*1E\r\n$PCAS15,4,7FFFF*06\r\n$PCAS06,1*1A\r\n" {
            soc.push_usart1_tx_byte(b);
        }
        assert!(
            soc.uart_tx_fifo.is_empty(),
            "BL1551B must isolate GNSS TX from K-plug"
        );

        soc.gnss.tick_ms(1000);
        let nmea: String = soc.gnss.rx_fifo.iter().map(|&b| b as char).collect();
        assert!(
            nmea.contains("IC=AT6558-5N-31-0C510800"),
            "missing chip id: {nmea}"
        );
        assert!(
            nmea.contains("$GLGSV,"),
            "GLONASS must be enabled via CASIC: {nmea}"
        );
        assert!(
            nmea.contains(",36,30,180,34*"),
            "SBAS PRN 36 must be enabled: {nmea}"
        );

        // BK4829 REG_33 bit 1 (0x0002 = GPIO5 = BT_EN) powers BLE independently
        soc.bk4829.regs[0x33] = 0x0003;
        soc.sync_gpio_side_effects();
        assert!(soc.gnss.powered && soc.ble.powered);

        // Clearing bit 0 returns USART1 TX to Kenwood K-plug
        soc.bk4829.regs[0x33] = 0x0002;
        soc.sync_gpio_side_effects();
        assert!(!soc.gnss.powered);
        soc.push_usart1_tx_byte(b'K');
        assert_eq!(soc.uart_tx_fifo.pop_front(), Some(b'K'));
    }

    #[test]
    fn uvk10pro_ble_power_cycle_coexistence_and_protocol_stress() {
        let mut soc = Py32Soc::new(&[], None, true, FlashInitMode::BlankWithCalib).unwrap();
        soc.set_model(ModelId::UvK10Pro);

        // Rapid 200x BLE power-cycling via BK4829 GPIO5 while GNSS (GPIO6) stays powered
        soc.bk4829.regs[0x33] = 0x0001; // GNSS ON, BLE OFF
        soc.sync_gpio_side_effects();
        assert!(soc.gnss.powered && !soc.ble.powered);

        for cycle in 0..200u32 {
            soc.bk4829.regs[0x33] = 0x0003; // GNSS ON + BLE ON
            soc.sync_gpio_side_effects();
            assert!(soc.gnss.powered && soc.ble.powered);

            // Drain USART3 RXNE startup banner + MSG_STARTUP_IND
            let mut rx = Vec::new();
            while (soc.read_u32(0x4000_4800) & (1 << 5)) != 0 {
                rx.push(soc.read_u32(0x4000_4804) as u8);
            }
            assert!(
                rx.len() >= 34,
                "cycle {cycle}: expected startup frame, got {} bytes",
                rx.len()
            );

            // Send MSG_CONN_REQ over USART3_DR
            let mut name = [0u8; 20];
            name[..10].copy_from_slice(b"StressTest");
            let req = crate::chips::phy6235::encode_frame(
                crate::chips::phy6235::MSG_CONN_REQ,
                &name,
            );
            for &b in &req {
                soc.write_u32(0x4000_4804, b as u32);
            }
            assert_eq!(soc.ble.adv_name, "StressTest");

            // Drain MSG_CONN_RSP
            let mut rsp = Vec::new();
            while (soc.read_u32(0x4000_4800) & (1 << 5)) != 0 {
                rsp.push(soc.read_u32(0x4000_4804) as u8);
            }
            assert_eq!(rsp.len(), 13, "cycle {cycle}: MSG_CONN_RSP must be 13 B");

            soc.bk4829.regs[0x33] = 0x0001; // GNSS stays ON, BLE OFF
            soc.sync_gpio_side_effects();
            assert!(soc.gnss.powered && !soc.ble.powered);
            assert_eq!(soc.read_u32(0x4000_4800) & (1 << 5), 0);
        }
        assert_eq!(soc.ble.power_cycles, 200);
        assert_eq!(soc.ble.crc_errors, 0);
        assert_eq!(soc.ble.framing_errors, 0);
    }
