/* Quansheng TK11 (MVSilicon AP8048, Cortex-M3) Memory Map
 * - Bootloader (boot_6.00.01) occupies XIP SPI NOR 0x0000_0000..0x0000_7FFF (32 KiB).
 * - Application vector table begins at 0x0000_8000 with Ap8048BootHeader at +0x80..+0xFF.
 * - Factory calibration + channels + bandplan live at 0x0009_0000..0x000A_0FFF (68 KiB).
 */
MEMORY
{
  FLASH (rx) : ORIGIN = 0x00008000, LENGTH = 480K
  RAM (rwx)  : ORIGIN = 0x20000000, LENGTH = 64K
}
