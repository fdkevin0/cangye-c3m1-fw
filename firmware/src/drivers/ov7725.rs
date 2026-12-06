//! `OmniVision` OV7725 CMOS sensor (bit-banged Open-Drain SCCB) and `AverLogic`
//! AL422B 3 Mbit FIFO driver for the Cangye C3 Mark I (C3M1).
//!
//! Hardware invariants enforced by this driver:
//! - `OV_SCL` (`PD3`) and `OV_SDA` (`PG13`) are driven strictly **Open-Drain**
//!   against external 10 kOhm pull-ups to the 2.8 V `DOVDD` rail.
//! - SCCB clock low time `t_LOW >= 3 us` (exceeding the 1.3 us OV7725 minimum).
//! - Sensor identity (`PID = 0x77`, `VER = 0x21`, `MID = 0x7FA2`) is verified on
//!   init instead of assuming presence.
//! - `set_window()` reads and preserves `EXHCH` (`0x2A`) rather than discarding it
//!   and corrupting it with `HREF` (`0x32`).
//! - `AL422B` `/WRST` (`PD6`) pulse is held low for `>= 3 us`.
//! - `FIFO_WE_OVERRIDE` (`PD10`, Open-Drain) and `FIFO_WE_BUF_OE` (`PD11`, Push-Pull)
//!   are sequenced so `U7` (`SN74LVC1G125`) and `PD10` never contend.
//! - `OV_OE` (`PG15`) is asserted low only inside an RAII [`FifoReadGuard`] and
//!   automatically released high on drop.
//! - Pixel bytes are read from `PG1..PG8` via `((GPIOG->IDR >> 1) & 0xFF)`.

use core::fmt;

use stm32f1::stm32f103 as pac;

use crate::board::{self, pins};

/// OV7725 8-bit SCCB write address (7-bit address `0x21`).
const OV7725_ADDR_WRITE: u8 = 0x42;
/// OV7725 8-bit SCCB read address.
const OV7725_ADDR_READ: u8 = 0x43;

/// Expected OV7725 product and manufacturer ID bytes.
const EXPECTED_PID: u8 = 0x77;
const EXPECTED_VER: u8 = 0x21;
const EXPECTED_MIDH: u8 = 0x7F;
const EXPECTED_MIDL: u8 = 0xA2;

/// SCCB half-period delay in microseconds (`t_LOW >= 3 us`, ~166 kHz, safe for 10 kOhm @ 2.8 V).
const SCCB_HALF_PERIOD_US: u32 = 3;

/// AL422B `/WRST` active-low pulse width in microseconds (`>= 2 us` guaranteed).
const FIFO_WRST_PULSE_US: u32 = 3;

/// Baseline OV7725 register table (12 MHz OSC1 -> 4x PLL = 48 MHz, /2 PCLK = 24 MHz).
///
/// - `COM3 = 0x00`: consistent mirror=0, vflip=0 orientation matching DNG `Orientation = 1`.
/// - `COM8 = 0xC0`: manual exposure & gain (AGC/AEC disabled so ASA and shutter dial win).
const BASELINE_REGS: &[(u8, u8)] = &[
    (reg::COM4, 0x41),
    (reg::CLKRC, 0x01),
    (reg::COM2, 0x03),
    (reg::COM3, 0x00),
    (reg::COM8, 0xC0),
    (reg::COM10, 0x00),
];

/// OV7725 register addresses referenced by this driver.
#[allow(dead_code)]
mod reg {
    pub const GAIN: u8 = 0x00;
    pub const BLUE: u8 = 0x01;
    pub const RED: u8 = 0x02;
    pub const GREEN: u8 = 0x03;
    pub const AECH: u8 = 0x08;
    pub const COM2: u8 = 0x09;
    pub const PID: u8 = 0x0A;
    pub const VER: u8 = 0x0B;
    pub const COM3: u8 = 0x0C;
    pub const COM4: u8 = 0x0D;
    pub const COM5: u8 = 0x0E;
    pub const COM6: u8 = 0x0F;
    pub const AEC: u8 = 0x10;
    pub const CLKRC: u8 = 0x11;
    pub const COM7: u8 = 0x12;
    pub const COM8: u8 = 0x13;
    pub const COM9: u8 = 0x14;
    pub const COM10: u8 = 0x15;
    pub const HSTART: u8 = 0x17;
    pub const HSIZE: u8 = 0x18;
    pub const VSTRT: u8 = 0x19;
    pub const VSIZE: u8 = 0x1A;
    pub const MIDH: u8 = 0x1C;
    pub const MIDL: u8 = 0x1D;
    pub const HOUTSIZE: u8 = 0x29;
    pub const EXHCH: u8 = 0x2A;
    pub const EXHCL: u8 = 0x2B;
    pub const VOUTSIZE: u8 = 0x2C;
    pub const HREF: u8 = 0x32;
    pub const DSP_CTRL4: u8 = 0x67;
}

/// Errors produced by SCCB communication or OV7725 configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub enum CameraError {
    /// Slave did not acknowledge an SCCB address or data byte.
    SccbNack { reg: u8 },
    /// Readback ID registers did not match an OV7725 sensor.
    UnexpectedSensorId {
        pid: u8,
        ver: u8,
        midh: u8,
        midl: u8,
    },
    /// Requested capture window exceeds the 640x480 VGA sensor array.
    InvalidWindow,
}

impl fmt::Display for CameraError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SccbNack { reg } => write!(f, "SCCB NACK accessing register 0x{reg:02X}"),
            Self::UnexpectedSensorId {
                pid,
                ver,
                midh,
                midl,
            } => write!(
                f,
                "unexpected OV7725 ID: PID=0x{pid:02X} VER=0x{ver:02X} MID=0x{midh:02X}{midl:02X}"
            ),
            Self::InvalidWindow => f.write_str("requested OV7725 window exceeds 640x480"),
        }
    }
}

impl core::error::Error for CameraError {}

/// Sensor output mode separating live-view RGB565 from full-frame 8-bit Raw Bayer capture.
#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub enum OutputMode {
    /// 320x240 QVGA RGB565 for fast LCD viewfinder streaming.
    Rgb565LiveView,
    /// 640x480 VGA 8-bit Raw Bayer (BGGR on sensor `D2..D9` -> FIFO `D0..D7`) for DNG capture.
    RawBayerCapture,
}

/// Bit-banged Open-Drain SCCB bus (`PD3 = OV_SCL`, `PG13 = OV_SDA`).
#[derive(Debug)]
pub struct SccbBus {
    _private: (),
}

impl SccbBus {
    /// Creates an SCCB bus handle after [`board::init_gpio`] has configured
    /// `PD3` and `PG13` as Open-Drain outputs.
    #[must_use]
    pub const fn new() -> Self {
        Self { _private: () }
    }

    /// Writes a single 8-bit value to `register` using an SCCB 3-phase write cycle.
    ///
    /// # Errors
    ///
    /// Returns [`CameraError::SccbNack`] if any phase is not acknowledged.
    #[expect(clippy::unused_self, reason = "enforces exclusive SCCB bus ownership")]
    pub fn write_reg(&mut self, register: u8, value: u8) -> Result<(), CameraError> {
        Self::start();
        let res = (|| {
            if !Self::write_byte(OV7725_ADDR_WRITE) {
                return Err(CameraError::SccbNack { reg: register });
            }
            if !Self::write_byte(register) {
                return Err(CameraError::SccbNack { reg: register });
            }
            if !Self::write_byte(value) {
                return Err(CameraError::SccbNack { reg: register });
            }
            Ok(())
        })();
        Self::stop();
        res
    }

    /// Reads a single 8-bit value from `register` using the `OmniVision` 2-phase write
    /// followed by STOP and 2-phase read sequence.
    ///
    /// # Errors
    ///
    /// Returns [`CameraError::SccbNack`] if the sensor fails to acknowledge the
    /// address or register phases.
    #[expect(clippy::unused_self, reason = "enforces exclusive SCCB bus ownership")]
    pub fn read_reg(&mut self, register: u8) -> Result<u8, CameraError> {
        // Phase 1: 2-phase write to set internal register pointer.
        Self::start();
        let addr_res = (|| {
            if !Self::write_byte(OV7725_ADDR_WRITE) {
                return Err(CameraError::SccbNack { reg: register });
            }
            if !Self::write_byte(register) {
                return Err(CameraError::SccbNack { reg: register });
            }
            Ok(())
        })();
        Self::stop();
        addr_res?;

        board::delay_us(SCCB_HALF_PERIOD_US);

        // Phase 2: 2-phase read returning the register value + master NACK.
        Self::start();
        let val = if Self::write_byte(OV7725_ADDR_READ) {
            Ok(Self::read_byte_nack())
        } else {
            Err(CameraError::SccbNack { reg: register })
        };
        Self::stop();
        val
    }

    fn start() {
        Self::sda_release();
        Self::scl_release();
        board::delay_us(SCCB_HALF_PERIOD_US);
        Self::sda_low();
        board::delay_us(SCCB_HALF_PERIOD_US);
        Self::scl_low();
        board::delay_us(SCCB_HALF_PERIOD_US);
    }

    fn stop() {
        Self::sda_low();
        board::delay_us(SCCB_HALF_PERIOD_US);
        Self::scl_release();
        board::delay_us(SCCB_HALF_PERIOD_US);
        Self::sda_release();
        board::delay_us(SCCB_HALF_PERIOD_US);
    }

    /// Shifts out 8 bits MSB-first and samples the 9th-cycle ACK bit (`true` = ACK low).
    fn write_byte(byte: u8) -> bool {
        for bit in (0..8).rev() {
            if (byte & (1 << bit)) != 0 {
                Self::sda_release();
            } else {
                Self::sda_low();
            }
            board::delay_us(SCCB_HALF_PERIOD_US);
            Self::scl_release();
            board::delay_us(SCCB_HALF_PERIOD_US);
            Self::scl_low();
            board::delay_us(SCCB_HALF_PERIOD_US);
        }

        // Release SDA for slave ACK/Don't-Care bit.
        Self::sda_release();
        board::delay_us(SCCB_HALF_PERIOD_US);
        Self::scl_release();
        board::delay_us(SCCB_HALF_PERIOD_US);
        let ack_low = !Self::sda_read();
        Self::scl_low();
        board::delay_us(SCCB_HALF_PERIOD_US);
        ack_low
    }

    /// Reads 8 bits MSB-first and drives master NACK (SDA released high) on bit 9.
    fn read_byte_nack() -> u8 {
        Self::sda_release();
        let mut value = 0u8;
        for bit in (0..8).rev() {
            board::delay_us(SCCB_HALF_PERIOD_US);
            Self::scl_release();
            board::delay_us(SCCB_HALF_PERIOD_US);
            if Self::sda_read() {
                value |= 1 << bit;
            }
            Self::scl_low();
            board::delay_us(SCCB_HALF_PERIOD_US);
        }

        // 9th clock cycle: master NACK (SDA remains released high).
        Self::sda_release();
        board::delay_us(SCCB_HALF_PERIOD_US);
        Self::scl_release();
        board::delay_us(SCCB_HALF_PERIOD_US);
        Self::scl_low();
        board::delay_us(SCCB_HALF_PERIOD_US);
        value
    }

    #[inline]
    fn scl_release() {
        // SAFETY: `SccbBus` exclusively owns PD3 (configured Open-Drain); BSRR is atomic.
        let port_d = unsafe { &*pac::GPIOD::ptr() };
        board::set_pin_high(port_d, pins::OV_SCL_PD);
    }

    #[inline]
    fn scl_low() {
        // SAFETY: `SccbBus` exclusively owns PD3 (configured Open-Drain); BSRR is atomic.
        let port_d = unsafe { &*pac::GPIOD::ptr() };
        board::set_pin_low(port_d, pins::OV_SCL_PD);
    }

    #[inline]
    fn sda_release() {
        // SAFETY: `SccbBus` exclusively owns PG13 (configured Open-Drain); BSRR is atomic.
        let port_g = unsafe { &*pac::GPIOG::ptr() };
        board::set_pin_high(port_g, pins::OV_SDA_PG);
    }

    #[inline]
    fn sda_low() {
        // SAFETY: `SccbBus` exclusively owns PG13 (configured Open-Drain); BSRR is atomic.
        let port_g = unsafe { &*pac::GPIOG::ptr() };
        board::set_pin_low(port_g, pins::OV_SDA_PG);
    }

    #[inline]
    fn sda_read() -> bool {
        // SAFETY: Atomic 32-bit read of GPIOG->IDR.
        let idr = unsafe { (*pac::GPIOG::ptr()).idr.read().bits() };
        (idr & (1 << pins::OV_SDA_PG)) != 0
    }
}

impl Default for SccbBus {
    fn default() -> Self {
        Self::new()
    }
}

/// High-level `OmniVision` OV7725 sensor controller with cached exposure/gain writes.
#[derive(Debug)]
pub struct Ov7725 {
    sccb: SccbBus,
    mode: OutputMode,
    cached_gain: Option<u8>,
    cached_exposure: Option<u16>,
}

impl Ov7725 {
    /// Resets the OV7725, verifies its hardware ID registers (`PID`/`VER`/`MID`),
    /// and applies the clean baseline register configuration for live view.
    ///
    /// # Errors
    ///
    /// Returns [`CameraError::SccbNack`] if the sensor does not respond on SCCB, or
    /// [`CameraError::UnexpectedSensorId`] if the ID registers do not match OV7725.
    pub fn init(mut sccb: SccbBus) -> Result<Self, CameraError> {
        // Issue software reset (`COM7[7] = 1`) and wait for internal stabilization.
        sccb.write_reg(reg::COM7, 0x80)?;
        board::delay_ms(10);

        let pid = sccb.read_reg(reg::PID)?;
        let ver = sccb.read_reg(reg::VER)?;
        let mfg_hi = sccb.read_reg(reg::MIDH)?;
        let mfg_lo = sccb.read_reg(reg::MIDL)?;
        if pid != EXPECTED_PID
            || ver != EXPECTED_VER
            || mfg_hi != EXPECTED_MIDH
            || mfg_lo != EXPECTED_MIDL
        {
            return Err(CameraError::UnexpectedSensorId {
                pid,
                ver,
                midh: mfg_hi,
                midl: mfg_lo,
            });
        }

        for &(register, value) in BASELINE_REGS {
            sccb.write_reg(register, value)?;
        }

        let mut sensor = Self {
            sccb,
            mode: OutputMode::Rgb565LiveView,
            cached_gain: None,
            cached_exposure: None,
        };
        sensor.set_output_mode(OutputMode::Rgb565LiveView)?;
        Ok(sensor)
    }

    /// Switches between RGB565 QVGA live view and 640x480 8-bit Raw Bayer capture.
    ///
    /// # Errors
    ///
    /// Propagates any [`CameraError`] from SCCB writes or window configuration.
    pub fn set_output_mode(&mut self, mode: OutputMode) -> Result<(), CameraError> {
        match mode {
            OutputMode::Rgb565LiveView => {
                // QVGA RGB565: COM7 = 0x46 (QVGA=bit6, RGB565=bits[3:2]=01, RGB=bits[1:0]=10).
                self.sccb.write_reg(reg::COM7, 0x46)?;
                // Normal RGB565 DSP output (`DSP_CTRL4[1:0] = 0b00`).
                self.sccb.write_reg(reg::DSP_CTRL4, 0x00)?;
                self.set_window(0, 0, 320, 240)?;
            }
            OutputMode::RawBayerCapture => {
                // VGA Processed/Raw Bayer 8-bit: COM7 = 0x01 (VGA=0, Raw Bayer=0b01).
                // Note: Sensor pins D2..D9 map to FIFO D0..D7, so 8-bit Raw Bayer
                // (`DSP_CTRL4 = 0x02`) outputs clean 8-bit Bayer pixels (fixing stock RAW10 bug).
                self.sccb.write_reg(reg::COM7, 0x01)?;
                self.sccb.write_reg(reg::DSP_CTRL4, 0x02)?;
                self.set_window(0, 0, 640, 480)?;
            }
        }
        self.mode = mode;
        Ok(())
    }

    /// Returns the active [`OutputMode`].
    #[must_use]
    pub const fn output_mode(&self) -> OutputMode {
        self.mode
    }

    /// Configures the OV7725 capture and output window (`HSTART`/`HSIZE`/`VSTRT`/`VSIZE`/
    /// `HREF`/`HOUTSIZE`/`VOUTSIZE`/`EXHCH`) while preserving unrelated `EXHCH` bits.
    ///
    /// # Errors
    ///
    /// Returns [`CameraError::InvalidWindow`] if the window exceeds 640x480 or has
    /// zero width/height, or [`CameraError::SccbNack`] on bus error.
    pub fn set_window(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
    ) -> Result<(), CameraError> {
        if width == 0
            || height == 0
            || x.saturating_add(width) > 640
            || y.saturating_add(height) > 480
        {
            return Err(CameraError::InvalidWindow);
        }

        // Standard OV7725 VGA active array origin offsets (`0x22` HSTART, `0x07` VSTRT).
        let hstart = 0x22u16 + (x >> 2);
        let vstrt = 0x07u16 + (y >> 1);

        self.sccb.write_reg(reg::HSTART, (hstart & 0xFF) as u8)?;
        self.sccb
            .write_reg(reg::HSIZE, ((width >> 2) & 0xFF) as u8)?;
        self.sccb.write_reg(reg::VSTRT, (vstrt & 0xFF) as u8)?;
        self.sccb
            .write_reg(reg::VSIZE, ((height >> 1) & 0xFF) as u8)?;

        // Update HREF low-order window bits without disturbing unrelated bits.
        let href = self.sccb.read_reg(reg::HREF)?;
        let y_lsb = y.to_le_bytes()[0] & 0x01;
        let x_lsb = x.to_le_bytes()[0] & 0x03;
        let h_lsb = height.to_le_bytes()[0] & 0x01;
        let w_lsb = width.to_le_bytes()[0] & 0x03;
        let href_lsb = (y_lsb << 6) | (x_lsb << 4) | (h_lsb << 2) | w_lsb;
        self.sccb
            .write_reg(reg::HREF, (href & 0x80) | (href_lsb & 0x7F))?;

        self.sccb
            .write_reg(reg::HOUTSIZE, ((width >> 2) & 0xFF) as u8)?;
        self.sccb
            .write_reg(reg::VOUTSIZE, ((height >> 1) & 0xFF) as u8)?;

        // Read and preserve `EXHCH` (0x2A) upper bits when updating output size LSBs.
        // Fixes the stock firmware bug that discarded `read_reg(0x2A)` and ORed `HREF`.
        let exhch = self.sccb.read_reg(reg::EXHCH)?;
        let out_lsb = (h_lsb << 2) | w_lsb;
        self.sccb
            .write_reg(reg::EXHCH, (exhch & 0xF8) | (out_lsb & 0x07))?;

        Ok(())
    }

    /// Updates OV7725 analog `GAIN` (`0x00`) only if the value differs from cache.
    ///
    /// # Errors
    ///
    /// Returns [`CameraError::SccbNack`] on SCCB failure.
    pub fn set_gain(&mut self, gain: u8) -> Result<(), CameraError> {
        if self.cached_gain == Some(gain) {
            return Ok(());
        }
        self.sccb.write_reg(reg::GAIN, gain)?;
        self.cached_gain = Some(gain);
        Ok(())
    }

    /// Updates OV7725 16-bit manual exposure (`AECH` = high byte, `AEC` = low byte)
    /// only if the value differs from cache.
    ///
    /// # Errors
    ///
    /// Returns [`CameraError::SccbNack`] on SCCB failure.
    pub fn set_exposure(&mut self, exposure: u16) -> Result<(), CameraError> {
        if self.cached_exposure == Some(exposure) {
            return Ok(());
        }
        self.sccb.write_reg(reg::AECH, (exposure >> 8) as u8)?;
        self.sccb.write_reg(reg::AEC, (exposure & 0xFF) as u8)?;
        self.cached_exposure = Some(exposure);
        Ok(())
    }

    /// Places the OV7725 into soft-sleep mode (`COM2[4] = 1`) to reduce standby current.
    ///
    /// # Errors
    ///
    /// Returns [`CameraError::SccbNack`] on SCCB failure.
    pub fn enter_sleep(&mut self) -> Result<(), CameraError> {
        let com2 = self.sccb.read_reg(reg::COM2)?;
        self.sccb.write_reg(reg::COM2, com2 | 0x10)
    }

    /// Wakes the OV7725 from soft-sleep mode (`COM2[4] = 0`).
    ///
    /// # Errors
    ///
    /// Returns [`CameraError::SccbNack`] on SCCB failure.
    pub fn exit_sleep(&mut self) -> Result<(), CameraError> {
        let com2 = self.sccb.read_reg(reg::COM2)?;
        self.sccb.write_reg(reg::COM2, com2 & !0x10)?;
        board::delay_ms(5);
        Ok(())
    }
}

/// `AverLogic` AL422B 3 Mbit FIFO controller on the C3M1 Mainboard.
///
/// Sequences `PD10` (Open-Drain `/WE` override) and `PD11` (`U7` tri-state `OE#`)
/// so the MCU never contends with the `U4`/`U7` hardware `HREF & WEN` write gate.
#[derive(Debug)]
pub struct Al422bFifo {
    _private: (),
}

impl Al422bFifo {
    /// Creates an AL422B FIFO controller after [`board::init_gpio`] has configured
    /// `PB3`, `PB4`, `PD6`, `PD10`, `PD11`, `PG1..PG8`, `PG14`, and `PG15`.
    #[must_use]
    pub const fn new() -> Self {
        Self { _private: () }
    }

    /// Pulses `/WRST` (`PD6`) low for `>= 3 us` to reset the FIFO write pointer to address 0.
    #[expect(
        clippy::unused_self,
        reason = "enforces exclusive AL422B FIFO ownership"
    )]
    pub fn reset_write_pointer(&mut self) {
        // SAFETY: `Al422bFifo` exclusively owns PD6; BSRR writes are atomic.
        let port_d = unsafe { &*pac::GPIOD::ptr() };
        board::set_pin_low(port_d, pins::OV_WRST_PD);
        board::delay_us(FIFO_WRST_PULSE_US);
        board::set_pin_high(port_d, pins::OV_WRST_PD);
    }

    /// Enables hardware-gated FIFO writes (`U4` NAND of `OV_WEN` + `HREF` via `U7`).
    ///
    /// Always releases Open-Drain `PD10` high *before* enabling `U7` (`PD11` low)
    /// to prevent bus contention on `/WE`.
    #[expect(
        clippy::unused_self,
        reason = "enforces exclusive AL422B FIFO ownership"
    )]
    pub fn enable_hardware_capture(&mut self) {
        // SAFETY: `Al422bFifo` exclusively owns PB3, PD10, and PD11; BSRR writes are atomic.
        let ctrl_d = unsafe { &*pac::GPIOD::ptr() };
        let wen_b = unsafe { &*pac::GPIOB::ptr() };
        board::set_pin_high(ctrl_d, pins::FIFO_WE_OVERRIDE_PD);
        board::set_pin_low(ctrl_d, pins::FIFO_WE_BUF_OE_PD);
        board::set_pin_high(wen_b, pins::OV_WEN_PB);
    }

    /// Halts FIFO writes cleanly and tri-states `U7` (`PD11` high).
    #[expect(
        clippy::unused_self,
        reason = "enforces exclusive AL422B FIFO ownership"
    )]
    pub fn disable_capture(&mut self) {
        // SAFETY: `Al422bFifo` exclusively owns PB3, PD10, and PD11; BSRR writes are atomic.
        let ctrl_d = unsafe { &*pac::GPIOD::ptr() };
        let wen_b = unsafe { &*pac::GPIOB::ptr() };
        board::set_pin_low(wen_b, pins::OV_WEN_PB);
        board::set_pin_high(ctrl_d, pins::FIFO_WE_BUF_OE_PD);
        board::set_pin_high(ctrl_d, pins::FIFO_WE_OVERRIDE_PD);
    }

    /// Resets the AL422B read pointer to address 0 by asserting `/RRST` (`PG14`) low
    /// across a rising edge of `OV_RCLK` (`PB4`).
    #[expect(
        clippy::unused_self,
        reason = "enforces exclusive AL422B FIFO ownership"
    )]
    pub fn reset_read_pointer(&mut self) {
        // SAFETY: `Al422bFifo` exclusively owns PG14 and PB4; BSRR writes are atomic.
        let rrst_g = unsafe { &*pac::GPIOG::ptr() };
        let rclk_b = unsafe { &*pac::GPIOB::ptr() };
        board::set_pin_low(rrst_g, pins::OV_RRST_PG);
        board::set_pin_low(rclk_b, pins::OV_RCLK_PB);
        cortex_m::asm::nop();
        board::set_pin_high(rclk_b, pins::OV_RCLK_PB);
        cortex_m::asm::nop();
        board::set_pin_low(rclk_b, pins::OV_RCLK_PB);
        board::set_pin_high(rrst_g, pins::OV_RRST_PG);
    }

    /// Asserts `OV_OE` (`PG15`) low and returns an RAII guard for reading FIFO pixels.
    ///
    /// Dropping the returned [`FifoReadGuard`] automatically de-asserts `OV_OE` high.
    #[must_use]
    pub fn begin_read(&mut self) -> FifoReadGuard<'_> {
        // SAFETY: `Al422bFifo` exclusively owns PG15; BSRR write is atomic.
        let gpiog = unsafe { &*pac::GPIOG::ptr() };
        board::set_pin_low(gpiog, pins::OV_OE_PG);
        FifoReadGuard { _fifo: self }
    }
}

impl Default for Al422bFifo {
    fn default() -> Self {
        Self::new()
    }
}

/// Scoped read guard that keeps AL422B `OV_OE` (`PG15`) asserted only during reads.
#[derive(Debug)]
pub struct FifoReadGuard<'fifo> {
    _fifo: &'fifo mut Al422bFifo,
}

impl FifoReadGuard<'_> {
    /// Clocks one byte out of the AL422B FIFO via `PB4` (`OV_RCLK`) and samples `PG1..PG8`.
    #[inline]
    #[must_use]
    #[expect(
        clippy::unused_self,
        reason = "requires active FifoReadGuard holding /OE low"
    )]
    pub fn read_byte(&mut self) -> u8 {
        // SAFETY: `Al422bFifo` exclusively owns PB4; GPIOG->IDR read is atomic.
        let rclk_b = unsafe { &*pac::GPIOB::ptr() };
        let data_g = unsafe { &*pac::GPIOG::ptr() };
        board::set_pin_high(rclk_b, pins::OV_RCLK_PB);
        let byte = ((data_g.idr.read().bits() >> pins::OV_DATA_SHIFT_PG) & 0xFF) as u8;
        board::set_pin_low(rclk_b, pins::OV_RCLK_PB);
        byte
    }

    /// Fills `buf` sequentially with bytes clocked from the AL422B FIFO.
    pub fn read_slice(&mut self, buf: &mut [u8]) {
        for slot in buf.iter_mut() {
            *slot = self.read_byte();
        }
    }
}

impl Drop for FifoReadGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: `Al422bFifo` exclusively owns PG15; BSRR write is atomic.
        let gpiog = unsafe { &*pac::GPIOG::ptr() };
        board::set_pin_high(gpiog, pins::OV_OE_PG);
    }
}
