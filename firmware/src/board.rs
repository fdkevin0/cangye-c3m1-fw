//! Single source of truth for Cangye C3 Mark I (C3M1) production PCB clocks,
//! pin assignments, electrical invariants, and low-level board peripherals.
//!
//! All pin mappings and electrical constraints reflect the verified 3-board
//! C3M1 production hardware (Mainboard, Top Board, and OV7725 CMOS Board):
//! - MCU: STM32F103ZET6 (LQFP144, 512 KiB Flash, 64 KiB SRAM), 8 MHz HSE x 9 = 72 MHz.
//! - Debug: Micro-USB SWD-only (`PA13`/`PA14`, 3.3 V; JTAG disabled via `SWJ_CFG = 0b010`
//!   so `PB3`/`PB4` are free for AL422B FIFO control).
//! - LCD: 8-bit 8080 FSMC Bank 1 (`0x6000_0000` REG, `0x6000_0400` RAM via `A10 = PG0`),
//!   `CS` hardwired to GND, `LCDEN = PF4`, `LCDRST = PF5`.
//! - Camera + FIFO: OV7725 + AL422B (`D0..D7 = PG1..PG8`, `VSYNC = PA8`,
//!   `SCL = PD3` strictly open-drain into 2.8 V `DOVDD`, `SDA = PG13` open-drain,
//!   `WRST = PD6`, `WEN = PB3`, `RCLK = PB4`, `RRST = PG14`, `OE = PG15`,
//!   `FIFO_WE_OVERRIDE = PD10` open-drain, `FIFO_WE_BUF_OE = PD11` push-pull).
//! - SDIO: 4-bit (`PC8..PC11`, `PC12`, `PD2`) + `SDOK = PB7` input pull-up (active-low;
//!   never driven push-pull).
//! - Inputs & indicators: `KEYISO = PF1`, `KEYSHOT = PF2`, `KEY4X = PF3`,
//!   `TSR1..8 = PF6..PF9` strictly internal pull-down, `FILMKEY = PF10`,
//!   `NUMRST = PA3`, `BAT_ADC = PA1` analog, `LED1 = PD9` active-low (switched to
//!   floating input when off to stay safe against the ~6.19 V `VCC5.0` rail).

use core::fmt;

use cortex_m::peripheral::{DCB, DWT};
use stm32f1::stm32f103 as pac;

/// External high-speed crystal oscillator frequency on Mainboard `X1` (8 MHz).
pub const HSE_HZ: u32 = 8_000_000;
/// Core and AHB system clock after 9x PLL multiplication (72 MHz).
pub const SYSCLK_HZ: u32 = 72_000_000;
/// AHB bus clock feeding FSMC, SDIO, and DMA2 (72 MHz).
pub const HCLK_HZ: u32 = 72_000_000;
/// APB1 low-speed peripheral clock (36 MHz maximum on STM32F103).
pub const PCLK1_HZ: u32 = 36_000_000;
/// APB2 high-speed peripheral clock feeding GPIO, AFIO, and ADC1 (72 MHz).
pub const PCLK2_HZ: u32 = 72_000_000;
/// ADC1 clock (`PCLK2 / 6 = 12 MHz`, within the 14 MHz STM32F103 limit).
pub const ADCCLK_HZ: u32 = 12_000_000;
/// CPU clock cycles per microsecond at 72 MHz.
pub const CYCLES_PER_US: u32 = SYSCLK_HZ / 1_000_000;

/// Base address of the reserved top 64 KiB non-volatile Flash region (`FLASH_NV`).
pub const FLASH_NV_BASE: u32 = 0x0807_0000;
/// Length of the reserved non-volatile Flash region in bytes (64 KiB).
pub const FLASH_NV_LEN: usize = 64 * 1024;
/// High-density `STM32F103xE` Flash page erase granularity in bytes (2 KiB).
pub const FLASH_PAGE_SIZE: usize = 2048;

// Compile-time verification of C3M1 clock tree and reserved NV Flash geometry.
const _: () = {
    assert!(SYSCLK_HZ == HSE_HZ * 9, "SYSCLK must equal 8 MHz HSE * 9");
    assert!(HCLK_HZ == SYSCLK_HZ, "HCLK prescaler must be /1");
    assert!(
        PCLK1_HZ == SYSCLK_HZ / 2,
        "APB1 must be 36 MHz (<= 36 MHz max)"
    );
    assert!(PCLK2_HZ == SYSCLK_HZ, "APB2 must be 72 MHz");
    assert!(
        ADCCLK_HZ == PCLK2_HZ / 6,
        "ADCCLK must be 12 MHz (<= 14 MHz max)"
    );
    assert!(FLASH_NV_BASE == 0x0807_0000, "FLASH_NV must match memory.x");
    assert!(
        FLASH_NV_LEN.is_multiple_of(FLASH_PAGE_SIZE),
        "FLASH_NV must be page-aligned"
    );
};

/// FSMC Bank 1 NE1 command register address (`A10 = PG0 = 0`, 8-bit bus).
pub const LCD_REG_ADDR: usize = 0x6000_0000;
/// FSMC Bank 1 NE1 data/GRAM address (`A10 = PG0 = 1`, 8-bit bus, no `<< 1` shift).
pub const LCD_RAM_ADDR: usize = 0x6000_0400;

/// Authoritative pin bit positions on the verified C3M1 production PCB.
pub mod pins {
    // --- Port A ---
    /// Battery 1:2 voltage divider analog input (`ADC1_IN1`, `PA1`).
    pub const BAT_ADC_PA: u8 = 1;
    /// Mainboard shutter-counter reset switch (`NUMRST`, `PA3`, active-low).
    pub const NUMRST_PA: u8 = 3;
    /// OV7725 vertical sync input (`OV_VSYNC`, `PA8`, `EXTI8`).
    pub const OV_VSYNC_PA: u8 = 8;

    // --- Port B ---
    /// AL422B FIFO write enable input to `U4` NAND gate (`OV_WEN`, `PB3`, requires NOJTAG).
    pub const OV_WEN_PB: u8 = 3;
    /// AL422B FIFO read clock (`OV_RCLK`, `PB4`, requires NOJTAG).
    pub const OV_RCLK_PB: u8 = 4;
    /// Full-size SD socket card-detect switch (`SDOK`, `PB7`, active-low input pull-up).
    pub const SDOK_PB: u8 = 7;

    // --- Port C ---
    /// SDIO 4-bit data bus pins (`PC8..=PC11`).
    pub const SDIO_D0_PC: u8 = 8;
    pub const SDIO_D1_PC: u8 = 9;
    pub const SDIO_D2_PC: u8 = 10;
    pub const SDIO_D3_PC: u8 = 11;
    /// SDIO clock output (`PC12`, 100 ohm series resistor on Mainboard).
    pub const SDIO_CK_PC: u8 = 12;

    // --- Port D ---
    /// FSMC 8-bit data lines on Port D (`D2 = PD0`, `D3 = PD1`, `D0 = PD14`, `D1 = PD15`).
    pub const FSMC_D2_PD: u8 = 0;
    pub const FSMC_D3_PD: u8 = 1;
    pub const FSMC_D0_PD: u8 = 14;
    pub const FSMC_D1_PD: u8 = 15;
    /// SDIO command line (`PD2`).
    pub const SDIO_CMD_PD: u8 = 2;
    /// OV7725 SCCB clock (`OV_SCL`, `PD3`) — strictly Open-Drain (2.8 V `DOVDD` pull-up).
    pub const OV_SCL_PD: u8 = 3;
    /// FSMC LCD read strobe (`FSMC_NOE`, `PD4`).
    pub const FSMC_NOE_PD: u8 = 4;
    /// FSMC LCD write strobe (`FSMC_NWE`, `PD5`).
    pub const FSMC_NWE_PD: u8 = 5;
    /// AL422B FIFO write pointer reset (`OV_WRST`, `PD6`, active-low).
    pub const OV_WRST_PD: u8 = 6;
    /// Top-board red status LED cathode (`LED1`, `PD9`, active-low; floating input when off).
    pub const LED1_PD: u8 = 9;
    /// Direct MCU override for AL422B `/WE` (`PD10`, Open-Drain; never push-pull against `U7`).
    pub const FIFO_WE_OVERRIDE_PD: u8 = 10;
    /// Tri-state buffer `U7` (`SN74LVC1G125`) output enable (`PD11`, active-low Push-Pull).
    pub const FIFO_WE_BUF_OE_PD: u8 = 11;

    // --- Port E ---
    /// FSMC 8-bit data lines on Port E (`D4..D7 = PE7..PE10`).
    pub const FSMC_D4_PE: u8 = 7;
    pub const FSMC_D5_PE: u8 = 8;
    pub const FSMC_D6_PE: u8 = 9;
    pub const FSMC_D7_PE: u8 = 10;

    // --- Port F ---
    /// Top-board ISO tactile button (`KEYISO`, `PF1`, active-low).
    pub const KEYISO_PF: u8 = 1;
    /// Top-board shutter tactile button (`KEYSHOT`, `PF2`, active-low).
    pub const KEYSHOT_PF: u8 = 2;
    /// Top-board 4x zoom tactile button (`KEY4X`, `PF3`, active-low).
    pub const KEY4X_PF: u8 = 3;
    /// Top-board LCD backlight NPN switch (`LCDEN`, `PF4`, active-high; pulled up externally).
    pub const LCDEN_PF: u8 = 4;
    /// LCD panel hardware reset (`LCDRST`, `PF5`, active-low).
    pub const LCDRST_PF: u8 = 5;
    /// 16-position BCD shutter-speed rotary dial (`TSR1..8 = PF6..PF9`, strictly pull-down).
    pub const TSR1_PF: u8 = 6;
    pub const TSR2_PF: u8 = 7;
    pub const TSR4_PF: u8 = 8;
    pub const TSR8_PF: u8 = 9;
    /// Film-advance lever switch (`FILMKEY`, `PF10`, active-low).
    pub const FILMKEY_PF: u8 = 10;

    // --- Port G ---
    /// FSMC address line driving LCD `RS/DC` (`FSMC_A10`, `PG0`).
    pub const FSMC_A10_PG: u8 = 0;
    /// AL422B FIFO 8-bit output bus (`OV_D0..OV_D7 = PG1..PG8`).
    pub const OV_DATA_SHIFT_PG: u32 = 1;
    pub const OV_D0_PG: u8 = 1;
    pub const OV_D7_PG: u8 = 8;
    /// OV7725 SCCB data (`OV_SDA`, `PG13`, Open-Drain into 2.8 V `DOVDD`).
    pub const OV_SDA_PG: u8 = 13;
    /// AL422B FIFO read pointer reset (`OV_RRST`, `PG14`, active-low).
    pub const OV_RRST_PG: u8 = 14;
    /// AL422B FIFO output enable (`OV_OE`, `PG15`, active-low).
    pub const OV_OE_PG: u8 = 15;
}

/// STM32F103 GPIO 4-bit `CNF[1:0] | MODE[1:0]` configuration encodings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
enum PinMode {
    AnalogInput = 0b0000,
    FloatingInput = 0b0100,
    InputPull = 0b1000,
    OutputPushPull2Mhz = 0b0010,
    OutputPushPull50Mhz = 0b0011,
    OutputOpenDrain2Mhz = 0b0110,
    OutputOpenDrain10Mhz = 0b0101,
    AltPushPull50Mhz = 0b1011,
}

/// Pull resistor selection for pins configured in [`PinMode::InputPull`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Pull {
    Down,
    Up,
}

/// Clock initialization failure modes.
#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub enum ClockError {
    /// External 8 MHz HSE crystal did not stabilize within timeout.
    HseStart,
    /// 72 MHz PLL did not lock within timeout.
    PllLock,
    /// SYSCLK did not switch to PLL within timeout.
    SysclkSwitch,
}

impl fmt::Display for ClockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HseStart => f.write_str("8 MHz HSE crystal failed to start"),
            Self::PllLock => f.write_str("72 MHz PLL failed to lock"),
            Self::SysclkSwitch => f.write_str("SYSCLK switch to PLL timed out"),
        }
    }
}

impl core::error::Error for ClockError {}

/// Configures STM32F103ZET6 clocks for 8 MHz HSE x 9 PLL = 72 MHz SYSCLK.
///
/// Sets Flash prefetch + 2 wait states, AHB = 72 MHz, APB2 = 72 MHz,
/// APB1 = 36 MHz, and ADC prescaler = /6 (12 MHz).
///
/// # Errors
///
/// Returns [`ClockError`] if HSE fails to start, PLL fails to lock, or the
/// system clock multiplexer fails to acknowledge the PLL selection.
pub fn init_clocks(rcc: &pac::RCC, flash: &pac::FLASH) -> Result<(), ClockError> {
    const READY_TIMEOUT: u32 = 500_000;

    // 1. Start the external 8 MHz HSE oscillator.
    rcc.cr.modify(|_, w| w.hseon().on());
    wait_until(READY_TIMEOUT, || rcc.cr.read().hserdy().is_ready()).ok_or(ClockError::HseStart)?;

    // 2. Configure Flash prefetch and 2 wait states required for 48..72 MHz.
    flash
        .acr
        .modify(|_, w| w.prftbe().set_bit().latency().ws2());

    // 3. Configure bus prescalers and PLL (HSE / 1 * 9 = 72 MHz).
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

    // 4. Enable PLL and wait for lock.
    rcc.cr.modify(|_, w| w.pllon().on());
    wait_until(READY_TIMEOUT, || rcc.cr.read().pllrdy().is_ready()).ok_or(ClockError::PllLock)?;

    // 5. Switch SYSCLK to PLL and confirm status bits.
    rcc.cfgr.modify(|_, w| w.sw().pll());
    wait_until(READY_TIMEOUT, || rcc.cfgr.read().sws().is_pll()).ok_or(ClockError::SysclkSwitch)?;

    Ok(())
}

/// Enables the Cortex-M3 DWT cycle counter used by [`delay_us`] and [`delay_ms`].
pub fn enable_cycle_counter(dcb: &mut DCB, dwt: &mut DWT) {
    dcb.enable_trace();
    dwt.set_cycle_count(0);
    dwt.enable_cycle_counter();
}

/// Busy-waits for `us` microseconds using the 72 MHz DWT cycle counter.
///
/// Handles `us == 0` cleanly (immediate return) and 32-bit `CYCCNT` wraparound
/// without overflow.
pub fn delay_us(mut us: u32) {
    // Process in 10 ms chunks so `chunk * CYCLES_PER_US` stays far below `u32::MAX / 2`.
    const MAX_CHUNK_US: u32 = 10_000;

    while us > 0 {
        let chunk = us.min(MAX_CHUNK_US);
        let ticks = chunk * CYCLES_PER_US;
        let start = DWT::cycle_count();
        while DWT::cycle_count().wrapping_sub(start) < ticks {
            cortex_m::asm::nop();
        }
        us -= chunk;
    }
}

/// Busy-waits for `ms` milliseconds using [`delay_us`].
pub fn delay_ms(ms: u32) {
    for _ in 0..ms {
        delay_us(1_000);
    }
}

/// Borrowed references to all seven STM32F103ZET6 GPIO ports for one-time board init.
pub struct GpioPorts<'a> {
    pub a: &'a pac::GPIOA,
    pub b: &'a pac::GPIOB,
    pub c: &'a pac::GPIOC,
    pub d: &'a pac::GPIOD,
    pub e: &'a pac::GPIOE,
    pub f: &'a pac::GPIOF,
    pub g: &'a pac::GPIOG,
}

/// Enables peripheral clocks, applies the NOJTAG SWD-only remap (`SWJ_CFG = 0b010`),
/// and configures every STM32F103ZET6 pin to match the verified C3M1 PCB schematic.
pub fn init_gpio(rcc: &pac::RCC, afio: &pac::AFIO, ports: &GpioPorts<'_>) {
    enable_peripheral_clocks_and_swj(rcc, afio);
    preload_idle_outputs(ports);
    configure_gpio_modes(ports);
    configure_exti_routing(afio);
}

fn enable_peripheral_clocks_and_swj(rcc: &pac::RCC, afio: &pac::AFIO) {
    // Enable APB2 clocks (AFIO, GPIOA..GPIOG, ADC1).
    rcc.apb2enr.modify(|_, w| {
        w.afioen()
            .enabled()
            .iopaen()
            .enabled()
            .iopben()
            .enabled()
            .iopcen()
            .enabled()
            .iopden()
            .enabled()
            .iopeen()
            .enabled()
            .iopfen()
            .enabled()
            .iopgen()
            .enabled()
            .adc1en()
            .enabled()
    });

    // Enable AHB clocks (FSMC for LCD, SDIO + DMA2 for SD card).
    rcc.ahbenr
        .modify(|_, w| w.fsmcen().enabled().sdioen().enabled().dma2en().enabled());

    // Disable JTAG-DP while keeping SW-DP active on PA13/PA14 (`SWJ_CFG = 0b010`).
    // This frees PB3 (OV_WEN) and PB4 (OV_RCLK) for AL422B FIFO control.
    // Note: SWJ_CFG is write-only on STM32F103; always write it explicitly.
    // SAFETY: `swj_cfg` value 0b010 is the documented NOJTAG remap encoding.
    afio.mapr.modify(|_, w| unsafe { w.swj_cfg().bits(0b010) });
}

fn preload_idle_outputs(ports: &GpioPorts<'_>) {
    // Pre-load safe idle output states BEFORE switching pins to output mode so
    // no glitch hits the 2.8 V SCCB bus, AL422B FIFO `/WE` buffer, or LCD panel.
    set_pin_high(ports.d, pins::OV_SCL_PD);
    set_pin_high(ports.g, pins::OV_SDA_PG);
    set_pin_high(ports.d, pins::OV_WRST_PD);
    set_pin_low(ports.b, pins::OV_WEN_PB);
    set_pin_low(ports.b, pins::OV_RCLK_PB);
    set_pin_high(ports.g, pins::OV_RRST_PG);
    set_pin_high(ports.g, pins::OV_OE_PG);
    set_pin_high(ports.d, pins::FIFO_WE_OVERRIDE_PD); // Release Open-Drain line
    set_pin_high(ports.d, pins::FIFO_WE_BUF_OE_PD); // Tri-state U7 initially
    set_pin_low(ports.f, pins::LCDEN_PF); // Backlight off until panel initialized
    set_pin_high(ports.f, pins::LCDRST_PF);
}

fn configure_gpio_modes(ports: &GpioPorts<'_>) {
    // --- Port A ---
    configure_pin(ports.a, pins::BAT_ADC_PA, PinMode::AnalogInput);
    configure_input_pull(ports.a, pins::NUMRST_PA, Pull::Up);
    configure_input_pull(ports.a, pins::OV_VSYNC_PA, Pull::Down);
    // PA9/PA10 (USART1) are unconnected on C3M1 PCB; hold analog to prevent noise.
    configure_pin(ports.a, 9, PinMode::AnalogInput);
    configure_pin(ports.a, 10, PinMode::AnalogInput);

    // --- Port B ---
    configure_pin(ports.b, pins::OV_WEN_PB, PinMode::OutputPushPull50Mhz);
    configure_pin(ports.b, pins::OV_RCLK_PB, PinMode::OutputPushPull50Mhz);
    // PB7 (SDOK) is shorted to GND by the SD socket when a card is inserted:
    // strictly input pull-up, NEVER push-pull output!
    configure_input_pull(ports.b, pins::SDOK_PB, Pull::Up);

    // --- Port C (SDIO 4-bit data + clock) ---
    for pin in [
        pins::SDIO_D0_PC,
        pins::SDIO_D1_PC,
        pins::SDIO_D2_PC,
        pins::SDIO_D3_PC,
        pins::SDIO_CK_PC,
    ] {
        configure_pin(ports.c, pin, PinMode::AltPushPull50Mhz);
    }

    // --- Port D ---
    for pin in [
        pins::FSMC_D2_PD,
        pins::FSMC_D3_PD,
        pins::FSMC_NOE_PD,
        pins::FSMC_NWE_PD,
        pins::FSMC_D0_PD,
        pins::FSMC_D1_PD,
        pins::SDIO_CMD_PD,
    ] {
        configure_pin(ports.d, pin, PinMode::AltPushPull50Mhz);
    }
    // OV_SCL (PD3): strictly Open-Drain so 3.3 V never back-feeds 2.8 V DOVDD!
    configure_pin(ports.d, pins::OV_SCL_PD, PinMode::OutputOpenDrain10Mhz);
    configure_pin(ports.d, pins::OV_WRST_PD, PinMode::OutputPushPull50Mhz);
    configure_pin(
        ports.d,
        pins::FIFO_WE_OVERRIDE_PD,
        PinMode::OutputOpenDrain10Mhz,
    );
    configure_pin(
        ports.d,
        pins::FIFO_WE_BUF_OE_PD,
        PinMode::OutputPushPull50Mhz,
    );
    // LED1 (PD9): floating input = High-Z OFF safely against ~6.19 V VCC5.0 rail.
    configure_pin(ports.d, pins::LED1_PD, PinMode::FloatingInput);

    // --- Port E (FSMC D4..D7) ---
    for pin in [
        pins::FSMC_D4_PE,
        pins::FSMC_D5_PE,
        pins::FSMC_D6_PE,
        pins::FSMC_D7_PE,
    ] {
        configure_pin(ports.e, pin, PinMode::AltPushPull50Mhz);
    }

    // --- Port F ---
    configure_input_pull(ports.f, pins::KEYISO_PF, Pull::Up);
    configure_input_pull(ports.f, pins::KEYSHOT_PF, Pull::Up);
    configure_input_pull(ports.f, pins::KEY4X_PF, Pull::Up);
    configure_pin(ports.f, pins::LCDEN_PF, PinMode::OutputPushPull2Mhz);
    configure_pin(ports.f, pins::LCDRST_PF, PinMode::OutputPushPull2Mhz);
    // TSR1..8 BCD shutter dial: common pin C goes to 3.3 V via 10k R10 with NO
    // external pull-downs on PCB; internal pull-downs are mandatory.
    for pin in [pins::TSR1_PF, pins::TSR2_PF, pins::TSR4_PF, pins::TSR8_PF] {
        configure_input_pull(ports.f, pin, Pull::Down);
    }
    configure_input_pull(ports.f, pins::FILMKEY_PF, Pull::Up);

    // --- Port G ---
    configure_pin(ports.g, pins::FSMC_A10_PG, PinMode::AltPushPull50Mhz);
    for pin in pins::OV_D0_PG..=pins::OV_D7_PG {
        configure_input_pull(ports.g, pin, Pull::Up);
    }
    // OV_SDA (PG13): Open-Drain into 2.8 V DOVDD
    configure_pin(ports.g, pins::OV_SDA_PG, PinMode::OutputOpenDrain10Mhz);
    configure_pin(ports.g, pins::OV_RRST_PG, PinMode::OutputPushPull50Mhz);
    configure_pin(ports.g, pins::OV_OE_PG, PinMode::OutputPushPull50Mhz);
}

fn configure_exti_routing(afio: &pac::AFIO) {
    // Map EXTI1..3 -> Port F (PF1 KEYISO, PF2 KEYSHOT, PF3 KEY4X), EXTI8 -> Port A (PA8 VSYNC).
    // SAFETY: Port code 0b0101 = Port F, 0b0000 = Port A per RM0008 §9.4.3.
    afio.exticr1.modify(|_, w| unsafe {
        w.exti1()
            .bits(0b0101)
            .exti2()
            .bits(0b0101)
            .exti3()
            .bits(0b0101)
    });
    // SAFETY: Port code 0b0000 = Port A for EXTI8 (PA8 OV_VSYNC).
    afio.exticr3
        .modify(|_, w| unsafe { w.exti8().bits(0b0000) });
}

/// Configures EXTI lines for `PF1`/`PF2`/`PF3` buttons (falling edge) and
/// `PA8` `OV_VSYNC` (rising edge).
pub fn init_exti(exti: &pac::EXTI) {
    // Falling edge on active-low buttons PF1, PF2, PF3.
    exti.ftsr
        .modify(|_, w| w.tr1().enabled().tr2().enabled().tr3().enabled());
    // Rising edge on OV7725 VSYNC (PA8).
    exti.rtsr.modify(|_, w| w.tr8().enabled());
    // Clear any stale pending flags before unmasking.
    exti.pr
        .write(|w| w.pr1().clear().pr2().clear().pr3().clear().pr8().clear());
    // Unmask EXTI1, EXTI2, EXTI3, EXTI8.
    exti.imr.modify(|_, w| {
        w.mr1()
            .unmasked()
            .mr2()
            .unmasked()
            .mr3()
            .unmasked()
            .mr8()
            .unmasked()
    });
}

/// Top-board red status LED (`LED1` on `PD9`, anode connected to ~6.19 V `VCC5.0`).
///
/// Turns off by switching `PD9` (a 5 V-tolerant pin) to Floating Input (High-Z)
/// rather than driving 3.3 V push-pull against the 6.19 V supply.
#[derive(Debug)]
pub struct StatusLed {
    _private: (),
}

impl StatusLed {
    /// Creates the status LED handle after [`init_gpio`] has configured `PD9`.
    #[must_use]
    pub const fn new() -> Self {
        Self { _private: () }
    }

    /// Lights `LED1` by sinking `PD9` low through an open-drain output driver.
    #[expect(clippy::unused_self, reason = "enforces exclusive ownership of PD9")]
    pub fn turn_on(&mut self) {
        cortex_m::interrupt::free(|_| {
            // SAFETY: `StatusLed` exclusively owns pin PD9; CS prevents torn CRH RMW.
            let gpiod = unsafe { &*pac::GPIOD::ptr() };
            set_pin_low(gpiod, pins::LED1_PD);
            configure_pin(gpiod, pins::LED1_PD, PinMode::OutputOpenDrain2Mhz);
        });
    }

    /// Turns `LED1` off by placing `PD9` into High-Z floating input mode.
    #[expect(clippy::unused_self, reason = "enforces exclusive ownership of PD9")]
    pub fn turn_off(&mut self) {
        cortex_m::interrupt::free(|_| {
            // SAFETY: `StatusLed` exclusively owns pin PD9; CS prevents torn CRH RMW.
            let gpiod = unsafe { &*pac::GPIOD::ptr() };
            configure_pin(gpiod, pins::LED1_PD, PinMode::FloatingInput);
        });
    }
}

impl Default for StatusLed {
    fn default() -> Self {
        Self::new()
    }
}

/// Read-only view of C3M1 buttons, BCD shutter dial, film-advance lever, and SD detect.
#[derive(Debug)]
pub struct UserInputs {
    _private: (),
}

impl UserInputs {
    /// Creates the user-inputs handle after [`init_gpio`] has configured input pins.
    #[must_use]
    pub const fn new() -> Self {
        Self { _private: () }
    }

    /// Returns `true` when the ISO tactile button (`PF1`, active-low) is pressed.
    #[must_use]
    #[expect(
        clippy::unused_self,
        reason = "requires initialized UserInputs witness"
    )]
    pub fn is_iso_pressed(&self) -> bool {
        // SAFETY: Atomic 32-bit read of GPIOF->IDR.
        let idr = unsafe { (*pac::GPIOF::ptr()).idr.read().bits() };
        (idr & (1 << pins::KEYISO_PF)) == 0
    }

    /// Returns `true` when the shutter button (`PF2`, active-low) is pressed.
    #[must_use]
    #[expect(
        clippy::unused_self,
        reason = "requires initialized UserInputs witness"
    )]
    pub fn is_shutter_pressed(&self) -> bool {
        // SAFETY: Atomic 32-bit read of GPIOF->IDR.
        let idr = unsafe { (*pac::GPIOF::ptr()).idr.read().bits() };
        (idr & (1 << pins::KEYSHOT_PF)) == 0
    }

    /// Returns `true` when the 4x zoom button (`PF3`, active-low) is pressed.
    #[must_use]
    #[expect(
        clippy::unused_self,
        reason = "requires initialized UserInputs witness"
    )]
    pub fn is_zoom4x_pressed(&self) -> bool {
        // SAFETY: Atomic 32-bit read of GPIOF->IDR.
        let idr = unsafe { (*pac::GPIOF::ptr()).idr.read().bits() };
        (idr & (1 << pins::KEY4X_PF)) == 0
    }

    /// Returns `true` when the film-advance lever switch (`PF10`, active-low) is engaged.
    #[must_use]
    #[expect(
        clippy::unused_self,
        reason = "requires initialized UserInputs witness"
    )]
    pub fn is_film_lever_active(&self) -> bool {
        // SAFETY: Atomic 32-bit read of GPIOF->IDR.
        let idr = unsafe { (*pac::GPIOF::ptr()).idr.read().bits() };
        (idr & (1 << pins::FILMKEY_PF)) == 0
    }

    /// Returns `true` when the shutter-counter reset switch (`PA3`, active-low) is pressed.
    #[must_use]
    #[expect(
        clippy::unused_self,
        reason = "requires initialized UserInputs witness"
    )]
    pub fn is_counter_reset_pressed(&self) -> bool {
        // SAFETY: Atomic 32-bit read of GPIOA->IDR.
        let idr = unsafe { (*pac::GPIOA::ptr()).idr.read().bits() };
        (idr & (1 << pins::NUMRST_PA)) == 0
    }

    /// Reads the raw 4-bit BCD code (`0..=15`) from the shutter dial (`PF6..=PF9`).
    #[must_use]
    #[expect(
        clippy::unused_self,
        reason = "requires initialized UserInputs witness"
    )]
    pub fn read_shutter_dial_bcd(&self) -> u8 {
        // SAFETY: Atomic 32-bit read of GPIOF->IDR; PF6..PF9 carry TSR1/2/4/8.
        let idr = unsafe { (*pac::GPIOF::ptr()).idr.read().bits() };
        ((idr >> pins::TSR1_PF) & 0x0F) as u8
    }

    /// Returns `true` when a full-size SD card is seated (`PB7` `SDOK` active-low).
    #[must_use]
    #[expect(
        clippy::unused_self,
        reason = "requires initialized UserInputs witness"
    )]
    pub fn is_sd_card_present(&self) -> bool {
        is_sd_card_present()
    }
}

impl Default for UserInputs {
    fn default() -> Self {
        Self::new()
    }
}

/// Reads the hardware SD card-detect pin (`PB7`, active-low).
#[must_use]
pub fn is_sd_card_present() -> bool {
    // SAFETY: Atomic 32-bit read of GPIOB->IDR.
    let idr = unsafe { (*pac::GPIOB::ptr()).idr.read().bits() };
    (idr & (1 << pins::SDOK_PB)) == 0
}

/// ADC1 driver for the 1:2 battery divider (`PA1`, `ADC1_IN1`) and internal `VREFINT` (`ADC1_IN17`).
pub struct BatteryAdc {
    adc1: pac::ADC1,
}

impl BatteryAdc {
    /// External 1:2 battery divider channel (`PA1` -> `ADC1_IN1`).
    const BAT_CHANNEL: u8 = 1;
    /// Internal `1.20 V` bandgap reference channel (`ADC1_IN17`).
    const VREFINT_CHANNEL: u8 = 17;
    /// Bounded poll iterations waiting for ADC end-of-conversion (`EOC`).
    const CONV_TIMEOUT: u32 = 50_000;

    /// Powers on ADC1 with internal `VREFINT` (`TSVREFE`) enabled, runs STM32F103
    /// hardware calibration, and configures 239.5-cycle sampling on both `ADC1_IN1`
    /// (`PA1`) and `ADC1_IN17` (`VREFINT`).
    #[must_use]
    pub fn init(adc1: pac::ADC1) -> Self {
        // Power up ADC1 and internal VREFINT bandgap; wait >= 10 us for t_STAB / t_START.
        adc1.cr2.write(|w| w.adon().enabled().tsvrefe().set_bit());
        delay_us(15);

        // Reset calibration registers and execute self-calibration (bounded wait).
        adc1.cr2.modify(|_, w| w.rstcal().set_bit());
        let _ = wait_until(100_000, || adc1.cr2.read().rstcal().bit_is_clear());

        adc1.cr2.modify(|_, w| w.cal().set_bit());
        let _ = wait_until(100_000, || adc1.cr2.read().cal().bit_is_clear());

        // Channel 1 (`PA1`) and Channel 17 (`VREFINT`): 239.5-cycle sample time (~20 us
        // at 12 MHz ADCCLK) satisfies both divider impedance and the >= 17.1 us VREFINT spec.
        adc1.smpr2.modify(|_, w| w.smp1().cycles239_5());
        adc1.smpr1.modify(|_, w| w.smp17().cycles239_5());
        // Single conversion sequence: length = 1 (L = 0), SQ1 = channel 1.
        adc1.sqr1.write(|w| w.l().bits(0));
        // SAFETY: Channel 1 is a valid ADC1 external input (`PA1`).
        adc1.sqr3
            .write(|w| unsafe { w.sq1().bits(Self::BAT_CHANNEL) });
        // Enable software trigger (`EXTTRIG = 1`, `EXTSEL = SWSTART = 0b111`), preserving TSVREFE.
        adc1.cr2
            .modify(|_, w| w.exttrig().enabled().extsel().swstart());

        Self { adc1 }
    }

    /// Samples `ADC1_IN1` (5x median) and `ADC1_IN17` `VREFINT` (5x median) to compute
    /// ratiometrically compensated battery voltage in millivolts.
    ///
    /// Falls back to nominal 3.3 V conversion if the `VREFINT` reading is unavailable or
    /// outside the plausible `800..=2200` range. Returns `None` if `ADC1_IN1` times out.
    #[must_use]
    pub fn read_compensated_mv(&mut self) -> Option<u16> {
        let bat_samples = self.read_samples5(Self::BAT_CHANNEL)?;
        let bat_median = c3m1_core::battery::median5(bat_samples);

        let vref_median = self
            .read_samples5(Self::VREFINT_CHANNEL)
            .map(c3m1_core::battery::median5);

        let mv = vref_median
            .and_then(|vref| c3m1_core::battery::adc_to_mv_vrefint(bat_median, vref))
            .unwrap_or_else(|| c3m1_core::battery::adc_to_mv(bat_median));

        Some(mv)
    }

    fn select_channel(&mut self, channel: u8) {
        // SAFETY: Only valid ADC1 channels (`BAT_CHANNEL = 1`, `VREFINT_CHANNEL = 17`) are passed.
        self.adc1.sqr3.write(|w| unsafe { w.sq1().bits(channel) });
    }

    fn convert_once(&mut self) -> Option<u16> {
        // Clear EOC by reading DR, then trigger SWSTART.
        let _ = self.adc1.dr.read().bits();
        self.adc1.cr2.modify(|_, w| w.swstart().set_bit());
        wait_until(Self::CONV_TIMEOUT, || {
            self.adc1.sr.read().eoc().bit_is_set()
        })?;
        Some(self.adc1.dr.read().data().bits())
    }

    fn read_samples5(&mut self, channel: u8) -> Option<[u16; 5]> {
        self.select_channel(channel);
        let mut samples = [0u16; 5];
        for slot in &mut samples {
            *slot = self.convert_once()?;
        }
        Some(samples)
    }
}

/// Independent Watchdog (`IWDG`) protecting the camera from permanent lockups.
pub struct Watchdog {
    iwdg: pac::IWDG,
}

impl Watchdog {
    /// Starts the hardware `IWDG` with the requested timeout in milliseconds
    /// (clamped to the valid `/64` prescaler range of `100..=6000 ms` at ~40 kHz LSI).
    #[must_use]
    pub fn start(iwdg: pac::IWDG, timeout_ms: u16) -> Self {
        const KEY_ENABLE_ACCESS: u16 = 0x5555;
        const KEY_RELOAD: u16 = 0xAAAA;
        const KEY_START: u16 = 0xCCCC;
        const TIMEOUT: u32 = 100_000;

        // LSI is nominally 40 kHz; with /64 prescaler, tick = 625 Hz (1.6 ms/tick).
        let clamped_ms = u32::from(timeout_ms.clamp(100, 6_000));
        let reload = u16::try_from(((clamped_ms * 625) / 1_000).clamp(1, 0x0FFF)).unwrap_or(0x0FFF);

        // SAFETY: Magic keys per RM0008 §19.4.1 IWDG_KR register specification.
        iwdg.kr
            .write(|w| unsafe { w.key().bits(KEY_ENABLE_ACCESS) });
        let _ = wait_until(TIMEOUT, || iwdg.sr.read().pvu().bit_is_clear());
        iwdg.pr.write(|w| w.pr().divide_by64());
        let _ = wait_until(TIMEOUT, || iwdg.sr.read().rvu().bit_is_clear());
        iwdg.rlr.write(|w| w.rl().bits(reload));
        let _ = wait_until(TIMEOUT, || iwdg.sr.read().rvu().bit_is_clear());
        iwdg.kr.write(|w| unsafe { w.key().bits(KEY_RELOAD) });
        iwdg.kr.write(|w| unsafe { w.key().bits(KEY_START) });

        Self { iwdg }
    }

    /// Reloads the `IWDG` counter to prevent a watchdog reset.
    pub fn feed(&mut self) {
        // SAFETY: `0xAAAA` is the documented IWDG reload key (RM0008 §19.4.1).
        self.iwdg.kr.write(|w| unsafe { w.key().bits(0xAAAA) });
    }
}

/// Polls `predicate` up to `max_iters` times, returning `Some(())` once true.
#[inline]
pub(crate) fn wait_until(max_iters: u32, mut predicate: impl FnMut() -> bool) -> Option<()> {
    for _ in 0..max_iters {
        if predicate() {
            return Some(());
        }
    }
    None
}

/// Configures a single pin's 4-bit `CRL`/`CRH` nibble on any STM32F103 GPIO port.
fn configure_pin(port: &pac::gpioa::RegisterBlock, pin: u8, mode: PinMode) {
    let bits = u32::from(mode as u8);
    if pin < 8 {
        let shift = u32::from(pin) * 4;
        let mask = !(0xFu32 << shift);
        // SAFETY: Writing valid 4-bit CNF|MODE nibble for `pin` in CRL.
        port.crl
            .modify(|r, w| unsafe { w.bits((r.bits() & mask) | (bits << shift)) });
    } else {
        let shift = u32::from(pin - 8) * 4;
        let mask = !(0xFu32 << shift);
        // SAFETY: Writing valid 4-bit CNF|MODE nibble for `pin` in CRH.
        port.crh
            .modify(|r, w| unsafe { w.bits((r.bits() & mask) | (bits << shift)) });
    }
}

/// Configures a pin as Input with internal Pull-Up or Pull-Down.
fn configure_input_pull(port: &pac::gpioa::RegisterBlock, pin: u8, pull: Pull) {
    match pull {
        Pull::Up => set_pin_high(port, pin),
        Pull::Down => set_pin_low(port, pin),
    }
    configure_pin(port, pin, PinMode::InputPull);
}

/// Atomically sets `pin` high via `BSRR`.
#[inline]
pub(crate) fn set_pin_high(port: &pac::gpioa::RegisterBlock, pin: u8) {
    // SAFETY: Writing a single bit in the lower 16 bits of BSRR atomically sets that pin.
    port.bsrr.write(|w| unsafe { w.bits(1u32 << pin) });
}

/// Atomically resets `pin` low via `BSRR`.
#[inline]
pub(crate) fn set_pin_low(port: &pac::gpioa::RegisterBlock, pin: u8) {
    // SAFETY: Writing a single bit in the upper 16 bits of BSRR atomically clears that pin.
    port.bsrr.write(|w| unsafe { w.bits(1u32 << (pin + 16)) });
}
