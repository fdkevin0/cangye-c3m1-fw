MEMORY
{
  /* STM32F103ZET6: 512 KiB Flash total.
   * Reserve the top 64 KiB (32 x 2 KiB high-density pages) for wear-leveled
   * non-volatile settings and shutter-counter journaling.
   */
  FLASH    : ORIGIN = 0x08000000, LENGTH = 448K
  FLASH_NV : ORIGIN = 0x08070000, LENGTH = 64K
  RAM      : ORIGIN = 0x20000000, LENGTH = 64K
}
