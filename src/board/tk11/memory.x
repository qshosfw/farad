/* Quansheng TK11 (MVSilicon AP8048CNF2, Cortex-M3) Memory Map
 * - Bootloader (boot_4.x/5.x encrypted XIP or boot_6.x-8.x plaintext XIP) owns 0x0000_0000..0x0000_7FFF (32 KiB).
 * - Application vector table begins at 0x0000_8000 with Ap8048BootHeader at +0x80..+0xFF.
 * - Protected stock regions: 0x080000..0x0A0FFF (channels + factory cal) and 0x1FF000..0x1FFFFF (chip sig).
 * - Verified 128 KiB SRAM: 64 KiB XMEM (0x2000_0000) + 32 KiB VMEM (0x2001_0000) + 32 KiB PMEM (0x2001_8000).
 */
MEMORY
{
  FLASH (rx) : ORIGIN = 0x00008000, LENGTH = 480K
  RAM (rwx)  : ORIGIN = 0x20000000, LENGTH = 128K
}
