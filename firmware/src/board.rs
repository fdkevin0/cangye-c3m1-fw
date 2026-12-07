//! C3M1 production PCB clocks, pin assignments, electrical invariants, and board peripherals.
//!
//! Electrical invariants: `PD3`/`PG13` strictly OD (2.8 V `DOVDD`), `PD10` strictly OD (`U7`),
//! `PF6..9` strictly pull-down (BCD dial), `PB7` strictly `IN_PU` (`SDOK`), `PD9` floating
//! High-Z when off (~6.19 V `VCC5.0`), `PA9`/`PA10` analog, `ADC1` `TSVREFE` + 239.5 cycles.

use cortex_m::peripheral::{DCB, DWT};
use stm32f1::stm32f103 as pac;

pub const HSE_HZ: u32 = 8_000_000;
pub const SYSCLK_HZ: u32 = 72_000_000;
pub const HCLK_HZ: u32 = 72_000_000;
pub const PCLK1_HZ: u32 = 36_000_000;
pub const PCLK2_HZ: u32 = 72_000_000;
pub const ADCCLK_HZ: u32 = 12_000_000;
pub const CYCLES_PER_US: u32 = SYSCLK_HZ / 1_000_000;

pub const FLASH_NV_BASE: u32 = 0x0807_0000;
pub const FLASH_NV_LEN: usize = 64 * 1024;
pub const FLASH_PAGE_SIZE: usize = 2048;

const _: () = {
    assert!(SYSCLK_HZ == HSE_HZ * 9 && HCLK_HZ == SYSCLK_HZ);
    assert!(PCLK1_HZ == SYSCLK_HZ / 2 && PCLK2_HZ == SYSCLK_HZ && ADCCLK_HZ == PCLK2_HZ / 6);
    assert!(FLASH_NV_BASE == 0x0807_0000 && FLASH_NV_LEN.is_multiple_of(FLASH_PAGE_SIZE));
};

pub const LCD_REG_ADDR: usize = 0x6000_0000;
pub const LCD_RAM_ADDR: usize = 0x6000_0400;

/// Verified C3M1 PCB pin bit positions shared with hardware drivers.
pub mod pins {
    pub const OV_WEN_PB: u8 = 3;
    pub const OV_RCLK_PB: u8 = 4;
    pub const SDOK_PB: u8 = 7;
    pub const OV_SCL_PD: u8 = 3;
    pub const OV_WRST_PD: u8 = 6;
    pub const LED1_PD: u8 = 9;
    pub const FIFO_WE_OVERRIDE_PD: u8 = 10;
    pub const FIFO_WE_BUF_OE_PD: u8 = 11;
    pub const LCDEN_PF: u8 = 4;
    pub const LCDRST_PF: u8 = 5;
    pub const OV_DATA_SHIFT_PG: u32 = 1;
    pub const OV_SDA_PG: u8 = 13;
    pub const OV_RRST_PG: u8 = 14;
    pub const OV_OE_PG: u8 = 15;
}

/// Low nibble = STM32F103 `CNF|MODE`; high nibble `0x10` = pull-up, `0x20` = pull-down.
#[derive(Clone, Copy)]
#[repr(u8)]
enum PinCfg {
    Analog = 0x00,
    Floating = 0x04,
    InPullUp = 0x18,
    InPullDown = 0x28,
    OutPp2M = 0x02,
    OutPp50M = 0x03,
    OutOd2M = 0x06,
    OutOd10M = 0x05,
    AltPp50M = 0x0B,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub enum ClockError {
    HseStart,
    PllLock,
    SysclkSwitch,
}

/// Configures 8 MHz HSE x 9 PLL = 72 MHz SYSCLK (APB1=36 MHz, ADC=12 MHz, 2 WS Flash).
pub fn init_clocks(rcc: &pac::RCC, flash: &pac::FLASH) -> Result<(), ClockError> {
    const TIMEOUT: u32 = 500_000;
    rcc.cr.modify(|_, w| w.hseon().on());
    wait_until(TIMEOUT, || rcc.cr.read().hserdy().is_ready()).ok_or(ClockError::HseStart)?;
    flash
        .acr
        .modify(|_, w| w.prftbe().set_bit().latency().ws2());
    rcc.cfgr.modify(|_, w| {
        w.hpre()
            .div1()
            .ppre2()
            .div1()
            .ppre1()
            .div2()
            .adcpre()
            .div6()
            .pllsrc()
            .hse_div_prediv()
            .pllxtpre()
            .div1()
            .pllmul()
            .mul9()
    });
    rcc.cr.modify(|_, w| w.pllon().on());
    wait_until(TIMEOUT, || rcc.cr.read().pllrdy().is_ready()).ok_or(ClockError::PllLock)?;
    rcc.cfgr.modify(|_, w| w.sw().pll());
    wait_until(TIMEOUT, || rcc.cfgr.read().sws().is_pll()).ok_or(ClockError::SysclkSwitch)
}

pub fn enable_cycle_counter(dcb: &mut DCB, dwt: &mut DWT) {
    dcb.enable_trace();
    dwt.set_cycle_count(0);
    dwt.enable_cycle_counter();
}

pub fn delay_us(mut us: u32) {
    while us > 0 {
        let chunk = us.min(10_000);
        let ticks = chunk * CYCLES_PER_US;
        let start = DWT::cycle_count();
        while DWT::cycle_count().wrapping_sub(start) < ticks {
            cortex_m::asm::nop();
        }
        us -= chunk;
    }
}

pub fn delay_ms(ms: u32) {
    for _ in 0..ms {
        delay_us(1_000);
    }
}

/// Enables peripheral clocks, applies NOJTAG (`SWJ_CFG = 0b010`), preloads idle outputs,
/// configures all verified C3M1 pins, and routes EXTI1..3 (Port F) + EXTI8 (Port A).
pub fn init_gpio(dp: &pac::Peripherals) {
    use PinCfg::{AltPp50M, Analog, Floating, InPullDown, InPullUp, OutOd10M, OutPp2M, OutPp50M};

    // APB2: AFIO (bit 0) | GPIOA..G (bits 2..=8) | ADC1 (bit 9) = 0x03FD (RM0008 §7.3.7).
    // SAFETY: Reserved bits preserved via RMW.
    dp.RCC
        .apb2enr
        .modify(|r, w| unsafe { w.bits(r.bits() | 0x03FD) });
    dp.RCC
        .ahbenr
        .modify(|_, w| w.fsmcen().enabled().sdioen().enabled().dma2en().enabled());
    // Disable JTAG-DP while keeping SWD on PA13/PA14 so PB3/PB4 are free for AL422B.
    // SAFETY: `swj_cfg = 0b010` is the documented NOJTAG remap (RM0008 §9.4.2).
    dp.AFIO
        .mapr
        .modify(|_, w| unsafe { w.swj_cfg().bits(0b010) });

    // Preload safe idle levels BEFORE switching pins to output mode.
    let preload: &[(&pac::gpioa::RegisterBlock, &[u8], bool)] = &[
        (&dp.GPIOB, &[3, 4], false),
        (&dp.GPIOD, &[3, 6, 10, 11], true),
        (&dp.GPIOF, &[4], false),
        (&dp.GPIOF, &[5], true),
        (&dp.GPIOG, &[13, 14, 15], true),
    ];
    for &(port, list, high) in preload {
        for &pin in list {
            set_pin(port, pin, high);
        }
    }

    // Table-driven pin modes preserving all C3M1 electrical invariants.
    let cfg: &[(&pac::gpioa::RegisterBlock, &[u8], PinCfg)] = &[
        (&dp.GPIOA, &[1, 9, 10], Analog), // PA1 BAT_ADC; PA9/PA10 unconnected -> analog
        (&dp.GPIOA, &[3], InPullUp),      // PA3 NUMRST
        (&dp.GPIOA, &[8], InPullDown),    // PA8 OV_VSYNC
        (&dp.GPIOB, &[3, 4], OutPp50M),   // PB3/PB4 AL422B WEN/RCLK
        (&dp.GPIOB, &[7], InPullUp),      // PB7 SDOK strictly IN_PU (shorted to GND)
        (&dp.GPIOC, &[8, 9, 10, 11, 12], AltPp50M), // SDIO D0..D3 + CK
        (&dp.GPIOD, &[0, 1, 2, 4, 5, 14, 15], AltPp50M), // FSMC + SDIO CMD
        (&dp.GPIOD, &[3, 10], OutOd10M),  // PD3 (2.8V DOVDD) & PD10 (U7) strictly OD
        (&dp.GPIOD, &[6, 11], OutPp50M),  // PD6 WRST, PD11 U7 OE#
        (&dp.GPIOD, &[9], Floating),      // PD9 LED1 High-Z off vs ~6.19V VCC5.0
        (&dp.GPIOE, &[7, 8, 9, 10], AltPp50M), // FSMC D4..D7
        (&dp.GPIOF, &[1, 2, 3, 10], InPullUp), // KEYISO/SHOT/4X + FILMKEY
        (&dp.GPIOF, &[4, 5], OutPp2M),    // LCDEN + LCDRST
        (&dp.GPIOF, &[6, 7, 8, 9], InPullDown), // TSR1..8 BCD dial strictly pull-down
        (&dp.GPIOG, &[0], AltPp50M),      // FSMC A10
        (&dp.GPIOG, &[1, 2, 3, 4, 5, 6, 7, 8], InPullUp), // AL422B D0..D7
        (&dp.GPIOG, &[13], OutOd10M),     // PG13 OV_SDA strictly OD (2.8V DOVDD)
        (&dp.GPIOG, &[14, 15], OutPp50M), // PG14 RRST, PG15 OE
    ];
    for &(port, list, mode) in cfg {
        for &pin in list {
            configure_pin(port, pin, mode);
        }
    }

    // Route EXTI1..3 -> Port F (5), EXTI8 -> Port A (0) per RM0008 §9.4.3.
    // SAFETY: Valid 4-bit EXTI port codes.
    dp.AFIO
        .exticr1
        .modify(|_, w| unsafe { w.exti1().bits(5).exti2().bits(5).exti3().bits(5) });
    // SAFETY: Port code 0 = Port A for EXTI8 (PA8 OV_VSYNC).
    dp.AFIO.exticr3.modify(|_, w| unsafe { w.exti8().bits(0) });
}

pub fn init_exti(exti: &pac::EXTI) {
    exti.ftsr
        .modify(|_, w| w.tr1().enabled().tr2().enabled().tr3().enabled());
    exti.rtsr.modify(|_, w| w.tr8().enabled());
    clear_exti_pending(exti);
    // Unmask EXTI1, EXTI2, EXTI3, EXTI8 (bits 1, 2, 3, 8 = 0x010E).
    // SAFETY: Preserves other EXTI mask bits via RMW.
    exti.imr.modify(|r, w| unsafe { w.bits(r.bits() | 0x010E) });
}

pub fn clear_exti_pending(exti: &pac::EXTI) {
    exti.pr
        .write(|w| w.pr1().clear().pr2().clear().pr3().clear().pr8().clear());
}

/// Top-board red status LED (`PD9`, High-Z floating input when off vs ~6.19 V `VCC5.0`).
#[derive(Debug, Default)]
pub struct StatusLed(());

#[expect(clippy::unused_self, reason = "enforces exclusive ownership of PD9")]
impl StatusLed {
    #[must_use]
    pub const fn new() -> Self {
        Self(())
    }

    pub fn turn_on(&mut self) {
        cortex_m::interrupt::free(|_| {
            // SAFETY: `StatusLed` exclusively owns PD9; CS prevents torn CRH RMW.
            let gpiod = unsafe { &*pac::GPIOD::ptr() };
            set_pin_low(gpiod, pins::LED1_PD);
            configure_pin(gpiod, pins::LED1_PD, PinCfg::OutOd2M);
        });
    }

    pub fn turn_off(&mut self) {
        cortex_m::interrupt::free(|_| {
            // SAFETY: `StatusLed` exclusively owns PD9; CS prevents torn CRH RMW.
            configure_pin(
                unsafe { &*pac::GPIOD::ptr() },
                pins::LED1_PD,
                PinCfg::Floating,
            );
        });
    }
}

/// Read-only view of C3M1 buttons, BCD shutter dial, film-advance lever, and SD detect.
#[derive(Debug, Default)]
pub struct UserInputs(());

#[expect(
    clippy::unused_self,
    reason = "requires initialized UserInputs witness"
)]
impl UserInputs {
    #[must_use]
    pub const fn new() -> Self {
        Self(())
    }
    pub fn is_iso_pressed(&self) -> bool {
        pin_is_low(pac::GPIOF::ptr(), 1)
    }
    pub fn is_shutter_pressed(&self) -> bool {
        pin_is_low(pac::GPIOF::ptr(), 2)
    }
    pub fn is_zoom4x_pressed(&self) -> bool {
        pin_is_low(pac::GPIOF::ptr(), 3)
    }
    pub fn is_film_lever_active(&self) -> bool {
        pin_is_low(pac::GPIOF::ptr(), 10)
    }
    pub fn is_counter_reset_pressed(&self) -> bool {
        pin_is_low(pac::GPIOA::ptr(), 3)
    }
    pub fn read_shutter_dial_bcd(&self) -> u8 {
        // SAFETY: Atomic 32-bit read of GPIOF->IDR; PF6..PF9 carry TSR1/2/4/8.
        ((unsafe { (*pac::GPIOF::ptr()).idr.read().bits() } >> 6) & 0x0F) as u8
    }
    pub fn is_sd_card_present(&self) -> bool {
        is_sd_card_present()
    }
}

#[must_use]
pub fn is_sd_card_present() -> bool {
    pin_is_low(pac::GPIOB::ptr(), pins::SDOK_PB)
}

/// ADC1 driver for `PA1` (`ADC1_IN1`, 1:2 divider) and internal `VREFINT` (`ADC1_IN17`).
pub struct BatteryAdc(pac::ADC1);

impl BatteryAdc {
    /// Powers on ADC1 + `TSVREFE`, waits 15 us, calibrates, and sets 239.5-cycle sampling.
    #[must_use]
    pub fn init(adc1: pac::ADC1) -> Self {
        adc1.cr2.write(|w| w.adon().enabled().tsvrefe().set_bit());
        delay_us(15);
        adc1.cr2.modify(|_, w| w.rstcal().set_bit());
        let _ = wait_until(100_000, || adc1.cr2.read().rstcal().bit_is_clear());
        adc1.cr2.modify(|_, w| w.cal().set_bit());
        let _ = wait_until(100_000, || adc1.cr2.read().cal().bit_is_clear());
        // 239.5 cycles (~20 us at 12 MHz ADCCLK) satisfies divider impedance & >= 17.1 us VREFINT.
        adc1.smpr2.modify(|_, w| w.smp1().cycles239_5());
        adc1.smpr1.modify(|_, w| w.smp17().cycles239_5());
        adc1.sqr1.write(|w| w.l().bits(0));
        // SAFETY: Channel 1 is a valid ADC1 input (`PA1`).
        adc1.sqr3.write(|w| unsafe { w.sq1().bits(1) });
        adc1.cr2
            .modify(|_, w| w.exttrig().enabled().extsel().swstart());
        Self(adc1)
    }

    /// Reads 5 raw `ADC1_IN1` samples and the 5-sample median of `ADC1_IN17` (`VREFINT`).
    #[must_use]
    pub fn read_raw_samples(&mut self) -> Option<([u16; 5], Option<u16>)> {
        let bat = self.read_samples5(1)?;
        let vref = self.read_samples5(17).map(c3m1_core::battery::median5);
        Some((bat, vref))
    }

    /// Returns ratiometric `VREFINT`-compensated mV for `self_test`.
    #[must_use]
    pub fn read_compensated_mv(&mut self) -> Option<u16> {
        let (bat, vref) = self.read_raw_samples()?;
        let med = c3m1_core::battery::median5(bat);
        Some(
            vref.and_then(|v| c3m1_core::battery::adc_to_mv_vrefint(med, v))
                .unwrap_or_else(|| c3m1_core::battery::adc_to_mv(med)),
        )
    }

    fn read_samples5(&mut self, channel: u8) -> Option<[u16; 5]> {
        // SAFETY: Only valid ADC1 channels (`1`, `17`) are passed.
        self.0.sqr3.write(|w| unsafe { w.sq1().bits(channel) });
        let mut samples = [0u16; 5];
        for slot in &mut samples {
            let _ = self.0.dr.read().bits();
            self.0.cr2.modify(|_, w| w.swstart().set_bit());
            wait_until(50_000, || self.0.sr.read().eoc().bit_is_set())?;
            *slot = self.0.dr.read().data().bits();
        }
        Some(samples)
    }
}

pub struct Watchdog(pac::IWDG);

impl Watchdog {
    /// Starts `IWDG` with `/64` prescaler (`timeout_ms` clamped to `100..=6000 ms` at ~40 kHz LSI).
    #[must_use]
    pub fn start(iwdg: pac::IWDG, timeout_ms: u16) -> Self {
        let reload = u16::try_from(
            ((u32::from(timeout_ms.clamp(100, 6_000)) * 625) / 1_000).clamp(1, 0x0FFF),
        )
        .unwrap_or(0x0FFF);
        // SAFETY: Magic keys per RM0008 §19.4.1 IWDG_KR register specification.
        iwdg.kr.write(|w| unsafe { w.key().bits(0x5555) });
        let _ = wait_until(100_000, || iwdg.sr.read().pvu().bit_is_clear());
        iwdg.pr.write(|w| w.pr().divide_by64());
        let _ = wait_until(100_000, || iwdg.sr.read().rvu().bit_is_clear());
        iwdg.rlr.write(|w| w.rl().bits(reload));
        let _ = wait_until(100_000, || iwdg.sr.read().rvu().bit_is_clear());
        iwdg.kr.write(|w| unsafe { w.key().bits(0xAAAA) });
        iwdg.kr.write(|w| unsafe { w.key().bits(0xCCCC) });
        Self(iwdg)
    }

    pub fn feed(&mut self) {
        // SAFETY: `0xAAAA` is the documented IWDG reload key (RM0008 §19.4.1).
        self.0.kr.write(|w| unsafe { w.key().bits(0xAAAA) });
    }
}

#[inline]
pub(crate) fn wait_until(max_iters: u32, mut pred: impl FnMut() -> bool) -> Option<()> {
    (0..max_iters).find(|_| pred()).map(|_| ())
}

fn configure_pin(port: &pac::gpioa::RegisterBlock, pin: u8, cfg: PinCfg) {
    let raw = cfg as u8;
    if (raw & 0x30) != 0 {
        set_pin(port, pin, (raw & 0x10) != 0);
    }
    let (bits, shift) = (u32::from(raw & 0x0F), u32::from(pin & 7) * 4);
    let mask = !(0xFu32 << shift);
    if pin < 8 {
        // SAFETY: Valid 4-bit CNF|MODE nibble for `pin` in CRL.
        port.crl
            .modify(|r, w| unsafe { w.bits((r.bits() & mask) | (bits << shift)) });
    } else {
        // SAFETY: Valid 4-bit CNF|MODE nibble for `pin` in CRH.
        port.crh
            .modify(|r, w| unsafe { w.bits((r.bits() & mask) | (bits << shift)) });
    }
}

#[inline]
fn pin_is_low(port: *const pac::gpioa::RegisterBlock, pin: u8) -> bool {
    // SAFETY: Atomic 32-bit read of GPIOx->IDR on a valid STM32F103 GPIO peripheral.
    (unsafe { (*port).idr.read().bits() } & (1 << pin)) == 0
}

#[inline]
pub(crate) fn set_pin(port: &pac::gpioa::RegisterBlock, pin: u8, high: bool) {
    // SAFETY: Single bit in BSRR atomically sets (low 16) or clears (high 16) `pin`.
    port.bsrr
        .write(|w| unsafe { w.bits(1u32 << (pin + if high { 0 } else { 16 })) });
}

#[inline]
pub(crate) fn set_pin_high(port: &pac::gpioa::RegisterBlock, pin: u8) {
    set_pin(port, pin, true);
}

#[inline]
pub(crate) fn set_pin_low(port: &pac::gpioa::RegisterBlock, pin: u8) {
    set_pin(port, pin, false);
}
