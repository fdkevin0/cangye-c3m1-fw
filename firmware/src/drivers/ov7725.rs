//! `OmniVision` OV7725 CMOS sensor (bit-banged Open-Drain SCCB) and `AverLogic`
//! AL422B 3 Mbit FIFO driver for the Cangye C3 Mark I (C3M1).
//!
//! Hardware invariants enforced by this driver:
//! - `OV_SCL` (`PD3`) and `OV_SDA` (`PG13`) are driven strictly **Open-Drain**
//!   against external 10 kOhm pull-ups to the 2.8 V `DOVDD` rail.
//! - SCCB clock low time `t_LOW >= 3 us` (exceeding the 1.3 us OV7725 minimum).
//! - Sensor identity (`PID = 0x77`, `VER = 0x21`, `MID = 0x7FA2`) is verified on
//!   init instead of assuming presence.
//! - Consistent `COM3 = 0x00` orientation across both live view and RAW capture,
//!   matching DNG `Orientation = 1` (`TopLeft`) without stock mirroring bugs.
//! - `COM8 = 0x00` strictly disables AWB, AGC, and AEC during 8-bit Raw Bayer capture.
//! - `set_window()` reads and preserves `EXHCH` (`0x2A`) upper bits rather than
//!   overwriting them with `HREF` (`0x32`).
//! - `AL422B` `/WRST` (`PD6`) pulse is held low for `>= 3 us`.
//! - `FIFO_WE_OVERRIDE` (`PD10`, Open-Drain) and `FIFO_WE_BUF_OE` (`PD11`, Push-Pull)
//!   are sequenced so `U7` (`SN74LVC1G125`) and `PD10` never contend.
//! - `OV_OE` (`PG15`) is asserted low only inside an RAII [`FifoReadGuard`] and
//!   automatically released high on drop.
//! - Pixel bytes are sampled from `PG1..PG8` via `((GPIOG->IDR >> 1) & 0xFF)`.

use core::fmt;

use stm32f1::stm32f103 as pac;

use crate::board::{self, pins};

/// QVGA live-view sensor width in pixels.
pub const LIVE_VIEW_WIDTH: usize = 320;
/// QVGA live-view sensor height in pixels.
pub const LIVE_VIEW_HEIGHT: usize = 240;

/// Full-frame VGA RAW capture width in pixels.
pub const RAW_CAPTURE_WIDTH: usize = 640;
/// Full-frame VGA RAW capture height in pixels.
pub const RAW_CAPTURE_HEIGHT: usize = 480;

/// OV7725 8-bit SCCB write address (7-bit address `0x21`).
const OV7725_ADDR_WRITE: u8 = 0x42;
/// OV7725 8-bit SCCB read address.
const OV7725_ADDR_READ: u8 = 0x43;

/// Expected OV7725 product and manufacturer ID bytes.
pub const EXPECTED_PID: u8 = 0x77;
pub const EXPECTED_VER: u8 = 0x21;
pub const EXPECTED_MIDH: u8 = 0x7F;
pub const EXPECTED_MIDL: u8 = 0xA2;

/// SCCB half-period delay in microseconds (`t_LOW >= 3 us`, ~166 kHz, safe for 10 kOhm @ 2.8 V).
const SCCB_HALF_PERIOD_US: u32 = 3;

/// AL422B `/WRST` active-low pulse width in microseconds (`>= 2 us` guaranteed).
const FIFO_WRST_PULSE_US: u32 = 3;

/// OV7725 register addresses referenced by this driver.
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
    pub const BDBASE: u8 = 0x22;
    pub const BDMSTEP: u8 = 0x23;
    pub const AEW: u8 = 0x24;
    pub const AEB: u8 = 0x25;
    pub const VPT: u8 = 0x26;
    pub const HOUTSIZE: u8 = 0x29;
    pub const EXHCH: u8 = 0x2A;
    pub const EXHCL: u8 = 0x2B;
    pub const VOUTSIZE: u8 = 0x2C;
    pub const ADVFL: u8 = 0x2D;
    pub const ADVFH: u8 = 0x2E;
    pub const HREF: u8 = 0x32;
    pub const DM_LNL: u8 = 0x33;
    pub const DM_LNH: u8 = 0x34;
    pub const COM11: u8 = 0x3B;
    pub const LC_CTR: u8 = 0x42;
    pub const MTX1: u8 = 0x4F;
    pub const MTX2: u8 = 0x50;
    pub const MTX3: u8 = 0x51;
    pub const MTX4: u8 = 0x52;
    pub const MTX5: u8 = 0x53;
    pub const MTX6: u8 = 0x54;
    pub const MTX_CTRL: u8 = 0x58;
    pub const DSP_CTRL1: u8 = 0x64;
    pub const DSP_CTRL2: u8 = 0x65;
    pub const DSP_CTRL3: u8 = 0x66;
    pub const DSP_CTRL4: u8 = 0x67;
    pub const AWB_CTRL0: u8 = 0x63;
    pub const GAM1: u8 = 0x7E;
    pub const GAM2: u8 = 0x7F;
    pub const GAM3: u8 = 0x80;
    pub const GAM4: u8 = 0x81;
    pub const GAM5: u8 = 0x82;
    pub const GAM6: u8 = 0x83;
    pub const GAM7: u8 = 0x84;
    pub const GAM8: u8 = 0x85;
    pub const GAM9: u8 = 0x86;
    pub const GAM10: u8 = 0x87;
    pub const GAM11: u8 = 0x88;
    pub const GAM12: u8 = 0x89;
    pub const GAM13: u8 = 0x8A;
    pub const GAM14: u8 = 0x8B;
    pub const GAM15: u8 = 0x8C;
    pub const GAM_SLOP: u8 = 0x8D;
    pub const EDGE0: u8 = 0x90;
    pub const EDGE1: u8 = 0x91;
    pub const DNSOFF: u8 = 0x92;
    pub const UVADJ0: u8 = 0x9E;
    pub const UVADJ1: u8 = 0x9F;
    pub const SCAL0: u8 = 0xA0;
    pub const SCAL1: u8 = 0xA1;
    pub const SCAL2: u8 = 0xA2;
    pub const SDE: u8 = 0xA6;
    pub const USAT: u8 = 0xA7;
    pub const VSAT: u8 = 0xA8;
}

/// Shared clean-room baseline registers applied after OV7725 reset.
///
/// - 12 MHz `OSC1` -> 4x PLL = 48 MHz internal clock (`COM4 = 0x41`), `/2` PCLK = 24 MHz.
/// - `COM3 = 0x00`: consistent non-mirrored, non-flipped readout matching DNG `Orientation = 1`.
/// - Deduplicated `AEW` (`0x24`), `AEB` (`0x25`), and `VPT` (`0x26`) stability targets.
const BASELINE_REGS: &[(u8, u8)] = &[
    (reg::COM4, 0x41),
    (reg::CLKRC, 0x01),
    (reg::COM2, 0x03),
    (reg::COM3, 0x00),
    (reg::COM5, 0x01),
    (reg::COM6, 0x43),
    (reg::COM9, 0x2A),
    (reg::COM10, 0x00),
    (reg::COM11, 0x00),
    (reg::BDBASE, 0x99),
    (reg::BDMSTEP, 0x03),
    (reg::AEW, 0x75),
    (reg::AEB, 0x63),
    (reg::VPT, 0xD1),
    (reg::EXHCL, 0x00),
    (reg::ADVFL, 0x00),
    (reg::ADVFH, 0x00),
    (reg::DM_LNL, 0x00),
    (reg::DM_LNH, 0x00),
    (reg::LC_CTR, 0x00),
    (reg::SDE, 0x00),
    (reg::USAT, 0x40),
    (reg::VSAT, 0x40),
];

/// Complete QVGA (`320 x 240`) RGB565 live-view DSP, color matrix, and gamma register table.
///
/// - `COM7 = 0x46`: QVGA resolution + RGB565 output format.
/// - `COM8 = 0x02`: AWB enabled for natural viewfinder color; AGC and AEC disabled so manual
///   ASA and shutter-dial exposure settings take direct effect in live preview.
const QVGA_RGB565_REGS: &[(u8, u8)] = &[
    (reg::COM7, 0x46),
    (reg::COM3, 0x00),
    (reg::COM8, 0x02),
    (reg::AWB_CTRL0, 0xE0),
    (reg::DSP_CTRL1, 0xFF),
    (reg::DSP_CTRL2, 0x00),
    (reg::DSP_CTRL3, 0x00),
    (reg::DSP_CTRL4, 0x00),
    // Standard daylight RGB color correction matrix.
    (reg::MTX1, 0x80),
    (reg::MTX2, 0x80),
    (reg::MTX3, 0x00),
    (reg::MTX4, 0x22),
    (reg::MTX5, 0x5E),
    (reg::MTX6, 0x80),
    (reg::MTX_CTRL, 0x9E),
    // Smooth sRGB-like preview gamma curve.
    (reg::GAM1, 0x0C),
    (reg::GAM2, 0x16),
    (reg::GAM3, 0x2A),
    (reg::GAM4, 0x4E),
    (reg::GAM5, 0x61),
    (reg::GAM6, 0x6F),
    (reg::GAM7, 0x7B),
    (reg::GAM8, 0x86),
    (reg::GAM9, 0x8E),
    (reg::GAM10, 0x97),
    (reg::GAM11, 0xA4),
    (reg::GAM12, 0xAF),
    (reg::GAM13, 0xC5),
    (reg::GAM14, 0xD7),
    (reg::GAM15, 0xE8),
    (reg::GAM_SLOP, 0x20),
    (reg::EDGE0, 0x05),
    (reg::EDGE1, 0x01),
    (reg::DNSOFF, 0x01),
    (reg::UVADJ0, 0x11),
    (reg::UVADJ1, 0x02),
    (reg::SCAL0, 0x00),
    (reg::SCAL1, 0x40),
    (reg::SCAL2, 0x40),
];

/// Complete VGA (`640 x 480`) 8-bit Raw Bayer capture register table.
///
/// - `COM7 = 0x01`: VGA resolution + Raw Bayer output format.
/// - `COM3 = 0x00`: matches live-view orientation (`Orientation = 1`, BGGR Bayer).
/// - `COM8 = 0x00`: strictly disables AWB, AGC, and AEC for uncorrupted raw sensor data.
/// - `DSP_CTRL4 = 0x02`: outputs 8-bit Raw Bayer on sensor pins `D2..D9` -> FIFO `D0..D7`.
/// - Unity channel gains (`0x80`) and DSP bypass (`DSP_CTRL1 = 0x00`) keep pixel response linear.
const VGA_RAW_BAYER_REGS: &[(u8, u8)] = &[
    (reg::COM7, 0x01),
    (reg::COM3, 0x00),
    (reg::COM8, 0x00),
    (reg::BLUE, 0x80),
    (reg::RED, 0x80),
    (reg::GREEN, 0x80),
    (reg::AWB_CTRL0, 0x00),
    (reg::DSP_CTRL1, 0x00),
    (reg::DSP_CTRL2, 0x00),
    (reg::DSP_CTRL3, 0x00),
    (reg::DSP_CTRL4, 0x02),
];

/// OV7725 hardware identity read from `PID`, `VER`, `MIDH`, and `MIDL`.
#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub struct SensorId {
    pub pid: u8,
    pub ver: u8,
    pub midh: u8,
    pub midl: u8,
}

impl SensorId {
    /// Returns `true` when all four identity bytes match an `OmniVision` OV7725.
    #[must_use]
    pub const fn is_ov7725(self) -> bool {
        self.pid == EXPECTED_PID
            && self.ver == EXPECTED_VER
            && self.midh == EXPECTED_MIDH
            && self.midl == EXPECTED_MIDL
    }

    /// Returns the combined 16-bit manufacturer ID (`0x7FA2` for `OmniVision`).
    #[must_use]
    pub const fn mid(self) -> u16 {
        u16::from_be_bytes([self.midh, self.midl])
    }
}

/// Errors produced by SCCB communication or OV7725 configuration.
#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub enum CameraError {
    /// Slave did not acknowledge an SCCB address or data byte.
    SccbNack { reg: u8 },
    /// Readback ID registers did not match an OV7725 sensor.
    UnexpectedSensorId(SensorId),
    /// Requested capture window exceeds the active sensor array dimensions.
    InvalidWindow,
}

impl fmt::Display for CameraError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SccbNack { reg } => write!(f, "SCCB NACK accessing register 0x{reg:02X}"),
            Self::UnexpectedSensorId(id) => write!(
                f,
                "unexpected OV7725 ID: PID=0x{:02X} VER=0x{:02X} MID=0x{:04X}",
                id.pid,
                id.ver,
                id.mid()
            ),
            Self::InvalidWindow => f.write_str("requested OV7725 window exceeds sensor bounds"),
        }
    }
}

impl core::error::Error for CameraError {}

/// Sensor output mode separating live-view RGB565 from full-frame 8-bit Raw Bayer capture.
#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub enum OutputMode {
    /// `320 x 240` QVGA RGB565 for LCD viewfinder streaming.
    Rgb565LiveView,
    /// `640 x 480` VGA 8-bit Raw Bayer (BGGR on sensor `D2..D9` -> FIFO `D0..D7`) for DNG capture.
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

    /// Probes the four OV7725 identity registers (`PID`, `VER`, `MIDH`, `MIDL`).
    ///
    /// # Errors
    ///
    /// Returns [`CameraError::SccbNack`] if the sensor does not acknowledge on SCCB.
    pub fn probe_sensor_id(&mut self) -> Result<SensorId, CameraError> {
        let pid = self.read_reg(reg::PID)?;
        let ver = self.read_reg(reg::VER)?;
        let mfg_hi = self.read_reg(reg::MIDH)?;
        let mfg_lo = self.read_reg(reg::MIDL)?;
        Ok(SensorId {
            pid,
            ver,
            midh: mfg_hi,
            midl: mfg_lo,
        })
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
    id: SensorId,
    mode: OutputMode,
    cached_gain: Option<u8>,
    cached_exposure: Option<u16>,
}

impl Ov7725 {
    /// Resets the OV7725, verifies its hardware ID registers (`PID`/`VER`/`MID`),
    /// and applies the clean baseline + QVGA RGB565 live-view register configuration.
    ///
    /// # Errors
    ///
    /// Returns [`CameraError::SccbNack`] if the sensor does not respond on SCCB, or
    /// [`CameraError::UnexpectedSensorId`] if the ID registers do not match OV7725.
    pub fn init(mut sccb: SccbBus) -> Result<Self, CameraError> {
        // Issue software reset (`COM7[7] = 1`) and wait for internal stabilization.
        sccb.write_reg(reg::COM7, 0x80)?;
        board::delay_ms(10);

        let id = sccb.probe_sensor_id()?;
        if !id.is_ov7725() {
            return Err(CameraError::UnexpectedSensorId(id));
        }

        let mut sensor = Self {
            sccb,
            id,
            mode: OutputMode::Rgb565LiveView,
            cached_gain: None,
            cached_exposure: None,
        };
        sensor.apply_baseline()?;
        sensor.set_output_mode(OutputMode::Rgb565LiveView)?;
        Ok(sensor)
    }

    /// Returns the verified hardware identity bytes read during initialization.
    #[must_use]
    pub const fn sensor_id(&self) -> SensorId {
        self.id
    }

    /// Switches between QVGA `320 x 240` RGB565 live view and VGA `640 x 480` 8-bit Raw Bayer.
    ///
    /// Invalidates cached exposure/gain registers so subsequent [`Self::set_gain`] and
    /// [`Self::set_exposure`] calls always re-program the new mode cleanly.
    ///
    /// # Errors
    ///
    /// Propagates any [`CameraError`] from SCCB writes or window configuration.
    pub fn set_output_mode(&mut self, mode: OutputMode) -> Result<(), CameraError> {
        match mode {
            OutputMode::Rgb565LiveView => {
                self.write_table(QVGA_RGB565_REGS)?;
                self.mode = OutputMode::Rgb565LiveView;
                self.set_window(0, 0, 320, 240)?;
            }
            OutputMode::RawBayerCapture => {
                self.write_table(VGA_RAW_BAYER_REGS)?;
                self.mode = OutputMode::RawBayerCapture;
                self.set_window(0, 0, 640, 480)?;
            }
        }
        self.cached_gain = None;
        self.cached_exposure = None;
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
    /// Uses mode-appropriate OV7725 active-array origin offsets (`0x3F`/`0x03` in QVGA,
    /// `0x22`/`0x07` in VGA).
    ///
    /// # Errors
    ///
    /// Returns [`CameraError::InvalidWindow`] if the window is empty or exceeds the active
    /// sensor resolution, or [`CameraError::SccbNack`] on bus error.
    pub fn set_window(
        &mut self,
        x: u16,
        y: u16,
        width: u16,
        height: u16,
    ) -> Result<(), CameraError> {
        let (max_w, max_h, h_origin, v_origin) = match self.mode {
            OutputMode::Rgb565LiveView => (320u16, 240u16, 0x3Fu16, 0x03u16),
            OutputMode::RawBayerCapture => (640u16, 480u16, 0x22u16, 0x07u16),
        };

        if width == 0
            || height == 0
            || x.saturating_add(width) > max_w
            || y.saturating_add(height) > max_h
        {
            return Err(CameraError::InvalidWindow);
        }

        let hstart = h_origin + (x >> 2);
        let vstrt = v_origin + (y >> 1);

        self.sccb.write_reg(reg::HSTART, (hstart & 0xFF) as u8)?;
        self.sccb
            .write_reg(reg::HSIZE, ((width >> 2) & 0xFF) as u8)?;
        self.sccb.write_reg(reg::VSTRT, (vstrt & 0xFF) as u8)?;
        self.sccb
            .write_reg(reg::VSIZE, ((height >> 1) & 0xFF) as u8)?;

        // Update HREF low-order window bits without disturbing bit 7.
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

        // Read and preserve `EXHCH` (0x2A) upper 5 bits when updating output size LSBs.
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

    /// Issues an OV7725 software reset (`COM7[7] = 1`) and places the sensor into
    /// low-power soft-sleep mode (`COM2[4] = 1`).
    ///
    /// # Errors
    ///
    /// Returns [`CameraError::SccbNack`] on SCCB failure.
    pub fn enter_sleep(&mut self) -> Result<(), CameraError> {
        self.sccb.write_reg(reg::COM7, 0x80)?;
        board::delay_ms(5);
        let com2 = self.sccb.read_reg(reg::COM2)?;
        self.sccb.write_reg(reg::COM2, com2 | 0x10)?;
        self.cached_gain = None;
        self.cached_exposure = None;
        Ok(())
    }

    /// Wakes the OV7725 from soft-sleep mode and restores the full baseline + live-view tables.
    ///
    /// # Errors
    ///
    /// Returns [`CameraError::SccbNack`] on SCCB failure.
    pub fn exit_sleep(&mut self) -> Result<(), CameraError> {
        let com2 = self.sccb.read_reg(reg::COM2)?;
        self.sccb.write_reg(reg::COM2, com2 & !0x10)?;
        board::delay_ms(5);
        self.apply_baseline()?;
        self.set_output_mode(OutputMode::Rgb565LiveView)?;
        Ok(())
    }

    fn apply_baseline(&mut self) -> Result<(), CameraError> {
        self.write_table(BASELINE_REGS)
    }

    fn write_table(&mut self, table: &[(u8, u8)]) -> Result<(), CameraError> {
        for &(register, value) in table {
            self.sccb.write_reg(register, value)?;
        }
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

    /// Advances the AL422B read pointer by `count` bytes without storing them.
    #[inline]
    #[expect(
        clippy::unused_self,
        reason = "requires active FifoReadGuard holding /OE low"
    )]
    pub fn skip_bytes(&mut self, count: usize) {
        // SAFETY: `Al422bFifo` exclusively owns PB4; BSRR writes are atomic.
        let rclk_b = unsafe { &*pac::GPIOB::ptr() };
        for _ in 0..count {
            board::set_pin_high(rclk_b, pins::OV_RCLK_PB);
            board::set_pin_low(rclk_b, pins::OV_RCLK_PB);
        }
    }

    /// Reads sequential 8-bit Raw Bayer bytes from the AL422B FIFO into `dst`.
    pub fn read_raw_bytes(&mut self, dst: &mut [u8]) {
        for slot in dst.iter_mut() {
            *slot = self.read_byte();
        }
    }

    /// Reads one scanline of big-endian RGB565 pixels from the AL422B FIFO into `dst`.
    pub fn read_rgb565_row(&mut self, dst: &mut [u16]) {
        for pixel in dst.iter_mut() {
            let hi = self.read_byte();
            let lo = self.read_byte();
            *pixel = u16::from_be_bytes([hi, lo]);
        }
    }

    /// Extracts the centered half-width crop from a `src_width`-pixel RGB565 FIFO row
    /// and scales it 2x horizontally into `dst` (for 4x-area digital zoom).
    ///
    /// For a 320-pixel QVGA source row and 320-pixel output row, skips the left 80 pixels,
    /// reads the center 160 pixels (duplicating each horizontally), and skips the right 80 pixels.
    pub fn read_rgb565_row_zoom2x(&mut self, src_width: usize, dst: &mut [u16]) {
        let crop_pixels = (dst.len() / 2).min(src_width);
        let left_skip = (src_width - crop_pixels) / 2;
        let right_skip = src_width - crop_pixels - left_skip;

        self.skip_bytes(left_skip * 2);
        for pair in dst.chunks_exact_mut(2).take(crop_pixels) {
            let hi = self.read_byte();
            let lo = self.read_byte();
            let px = u16::from_be_bytes([hi, lo]);
            pair[0] = px;
            pair[1] = px;
        }
        self.skip_bytes(right_skip * 2);
    }
}

impl Drop for FifoReadGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: `Al422bFifo` exclusively owns PG15; BSRR write is atomic.
        let gpiog = unsafe { &*pac::GPIOG::ptr() };
        board::set_pin_high(gpiog, pins::OV_OE_PG);
    }
}
