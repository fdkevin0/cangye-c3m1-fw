//! `OmniVision` OV7725 (bit-banged Open-Drain SCCB) and `AverLogic` AL422B 3 Mbit FIFO driver.
//!
//! Hardware invariants:
//! - `OV_SCL` (`PD3`) and `OV_SDA` (`PG13`) strictly Open-Drain into 2.8 V `DOVDD`, `t_LOW >= 3 us`.
//! - `COM3 = 0x00` across live view & RAW capture (DNG `Orientation = 1`, no stock mirror bug).
//! - `COM8 = 0x00` disables AWB/AGC/AEC in 8-bit Raw Bayer mode; `EXHCH` (`0x2A`) upper bits preserved.
//! - `PD10` released high before `PD11` low so `U7` never contends; `OV_OE` (`PG15`) RAII-guarded.

use stm32f1::stm32f103 as pac;

use crate::board::{self, pins};

pub const LIVE_VIEW_WIDTH: usize = 320;
pub const LIVE_VIEW_HEIGHT: usize = 240;
pub const RAW_CAPTURE_WIDTH: usize = 640;
pub const RAW_CAPTURE_HEIGHT: usize = 480;

const SCCB_HALF_US: u32 = 3; // ~166 kHz, safe for 10 kOhm @ 2.8 V
const REG_COM2: u8 = 0x09;
const REG_COM7: u8 = 0x12;
const REG_EXHCH: u8 = 0x2A;
const REG_HREF: u8 = 0x32;

/// Post-reset baseline: 12 MHz x4 PLL (`COM4=0x41`), `/2` PCLK (`CLKRC=0x01`), `COM3=0x00`.
const BASELINE_SEQ: &[(u8, &[u8])] = &[
    (0x0D, &[0x41]),                         // COM4: 4x PLL = 48 MHz
    (0x11, &[0x01]),                         // CLKRC: /2 = 24 MHz PCLK
    (0x09, &[0x03]),                         // COM2
    (0x0C, &[0x00]),                         // COM3: non-mirrored/non-flipped (DNG Orientation=1)
    (0x0E, &[0x01, 0x43]),                   // COM5, COM6
    (0x14, &[0x2A, 0x00]),                   // COM9, COM10
    (0x3B, &[0x00]),                         // COM11
    (0x22, &[0x99, 0x03, 0x75, 0x63, 0xD1]), // BDBASE, BDMSTEP, AEW, AEB, VPT
    (0x2B, &[0x00]),                         // EXHCL
    (0x2D, &[0x00, 0x00]),                   // ADVFL, ADVFH
    (0x33, &[0x00, 0x00]),                   // DM_LNL, DM_LNH
    (0x42, &[0x00]),                         // LC_CTR
    (0xA6, &[0x00, 0x40, 0x40]),             // SDE, USAT, VSAT
];

/// QVGA (`320 x 240`) RGB565 live-view (`COM7=0x46`, `COM8=0x02` AWB-only, manual AGC/AEC).
const QVGA_SEQ: &[(u8, &[u8])] = &[
    (0x12, &[0x46]),                               // COM7: QVGA + RGB565
    (0x0C, &[0x00]),                               // COM3: consistent orientation
    (0x13, &[0x02]),                               // COM8: AWB on, AGC/AEC off for manual exposure
    (0x63, &[0xE0, 0xFF, 0x00, 0x00, 0x00]),       // AWB_CTRL0, DSP_CTRL1..4
    (0x4F, &[0x80, 0x80, 0x00, 0x22, 0x5E, 0x80]), // Daylight RGB MTX1..6
    (0x58, &[0x9E]),                               // MTX_CTRL
    (
        0x7E,
        &[
            0x0C, 0x16, 0x2A, 0x4E, 0x61, 0x6F, 0x7B, 0x86, 0x8E, 0x97, 0xA4, 0xAF, 0xC5, 0xD7,
            0xE8, 0x20,
        ],
    ), // GAM1..15 + GAM_SLOP
    (0x90, &[0x05, 0x01, 0x01]),                   // EDGE0..1, DNSOFF
    (0x9E, &[0x11, 0x02, 0x00, 0x40, 0x40]),       // UVADJ0..1, SCAL0..2
];

/// VGA (`640 x 480`) 8-bit Raw Bayer capture (`COM8=0x00`, unity gains, DSP bypass).
const VGA_RAW_SEQ: &[(u8, &[u8])] = &[
    (0x12, &[0x01]),                         // COM7: VGA + Raw Bayer
    (0x0C, &[0x00]),                         // COM3: Orientation=1, BGGR
    (0x13, &[0x00]),                         // COM8: AWB/AGC/AEC strictly disabled
    (0x01, &[0x80, 0x80, 0x80]),             // BLUE/RED/GREEN unity gains
    (0x63, &[0x00, 0x00, 0x00, 0x00, 0x02]), // AWB off, DSP bypass, DSP_CTRL4=0x02 (8-bit Raw Bayer)
];

#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub struct SensorId {
    pub pid: u8,
    pub ver: u8,
    pub midh: u8,
    pub midl: u8,
}

impl SensorId {
    #[must_use]
    pub const fn is_ov7725(self) -> bool {
        self.pid == 0x77 && self.ver == 0x21 && self.midh == 0x7F && self.midl == 0xA2
    }

    #[must_use]
    pub const fn mid(self) -> u16 {
        u16::from_be_bytes([self.midh, self.midl])
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub enum CameraError {
    SccbNack { reg: u8 },
    UnexpectedSensorId(SensorId),
    InvalidWindow,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, defmt::Format)]
pub enum OutputMode {
    Rgb565LiveView,
    RawBayerCapture,
}

/// Bit-banged Open-Drain SCCB bus (`PD3 = OV_SCL`, `PG13 = OV_SDA`).
#[derive(Debug, Default)]
pub struct SccbBus(());

#[expect(clippy::unused_self, reason = "enforces exclusive SCCB bus ownership")]
impl SccbBus {
    #[must_use]
    pub const fn new() -> Self {
        Self(())
    }

    pub fn probe_sensor_id(&mut self) -> Result<SensorId, CameraError> {
        Ok(SensorId {
            pid: self.read_reg(0x0A)?,
            ver: self.read_reg(0x0B)?,
            midh: self.read_reg(0x1C)?,
            midl: self.read_reg(0x1D)?,
        })
    }

    pub fn write_reg(&mut self, reg: u8, val: u8) -> Result<(), CameraError> {
        Self::write_phase(reg, &[0x42, reg, val])
    }

    pub fn read_reg(&mut self, reg: u8) -> Result<u8, CameraError> {
        Self::write_phase(reg, &[0x42, reg])?;
        board::delay_us(SCCB_HALF_US);
        Self::start();
        let val = if Self::write_byte(0x43) {
            Ok(Self::read_byte_nack())
        } else {
            Err(CameraError::SccbNack { reg })
        };
        Self::stop();
        val
    }

    fn write_phase(reg: u8, bytes: &[u8]) -> Result<(), CameraError> {
        Self::start();
        let res = bytes.iter().try_for_each(|&b| {
            Self::write_byte(b)
                .then_some(())
                .ok_or(CameraError::SccbNack { reg })
        });
        Self::stop();
        res
    }

    fn step(sda: bool, scl: bool) {
        // SAFETY: `SccbBus` exclusively owns PD3 and PG13 (strictly Open-Drain); BSRR is atomic.
        board::set_pin(unsafe { &*pac::GPIOG::ptr() }, pins::OV_SDA_PG, sda);
        board::set_pin(unsafe { &*pac::GPIOD::ptr() }, pins::OV_SCL_PD, scl);
        board::delay_us(SCCB_HALF_US);
    }

    fn start() {
        Self::step(true, true);
        Self::step(false, true);
        Self::step(false, false);
    }

    fn stop() {
        Self::step(false, false);
        Self::step(false, true);
        Self::step(true, true);
    }

    fn pulse_scl() -> bool {
        // SAFETY: `SccbBus` exclusively owns PD3 (strictly Open-Drain); GPIOG->IDR read is atomic.
        let (d, g) = unsafe { (&*pac::GPIOD::ptr(), &*pac::GPIOG::ptr()) };
        board::delay_us(SCCB_HALF_US);
        board::set_pin_high(d, pins::OV_SCL_PD);
        board::delay_us(SCCB_HALF_US);
        let sda = (g.idr.read().bits() & (1 << pins::OV_SDA_PG)) != 0;
        board::set_pin_low(d, pins::OV_SCL_PD);
        board::delay_us(SCCB_HALF_US);
        sda
    }

    fn set_sda(high: bool) {
        // SAFETY: `SccbBus` exclusively owns PG13 (strictly Open-Drain); BSRR is atomic.
        board::set_pin(unsafe { &*pac::GPIOG::ptr() }, pins::OV_SDA_PG, high);
    }

    fn write_byte(byte: u8) -> bool {
        for bit in (0..8).rev() {
            Self::set_sda((byte & (1 << bit)) != 0);
            let _ = Self::pulse_scl();
        }
        Self::set_sda(true);
        !Self::pulse_scl()
    }

    fn read_byte_nack() -> u8 {
        Self::set_sda(true);
        let mut val = 0u8;
        for bit in (0..8).rev() {
            if Self::pulse_scl() {
                val |= 1 << bit;
            }
        }
        Self::set_sda(true); // 9th clock cycle: master NACK
        let _ = Self::pulse_scl();
        val
    }
}

/// High-level OV7725 controller with cached exposure and gain SCCB writes.
#[derive(Debug)]
pub struct Ov7725 {
    sccb: SccbBus,
    id: SensorId,
    mode: OutputMode,
    cached_gain: Option<u8>,
    cached_exposure: Option<u16>,
}

impl Ov7725 {
    pub fn init(mut sccb: SccbBus) -> Result<Self, CameraError> {
        sccb.write_reg(REG_COM7, 0x80)?;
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
        sensor.write_seq(BASELINE_SEQ)?;
        sensor.set_output_mode(OutputMode::Rgb565LiveView)?;
        Ok(sensor)
    }

    #[must_use]
    pub const fn sensor_id(&self) -> SensorId {
        self.id
    }

    #[must_use]
    pub const fn output_mode(&self) -> OutputMode {
        self.mode
    }

    pub fn set_output_mode(&mut self, mode: OutputMode) -> Result<(), CameraError> {
        let (seq, w, h) = match mode {
            OutputMode::Rgb565LiveView => (QVGA_SEQ, 320, 240),
            OutputMode::RawBayerCapture => (VGA_RAW_SEQ, 640, 480),
        };
        self.write_seq(seq)?;
        self.mode = mode;
        self.set_window(0, 0, w, h)?;
        self.cached_gain = None;
        self.cached_exposure = None;
        Ok(())
    }

    /// Configures OV7725 window while preserving unrelated `HREF` & `EXHCH` (`0x2A`) bits.
    pub fn set_window(&mut self, x: u16, y: u16, w: u16, h: u16) -> Result<(), CameraError> {
        let (max_w, max_h, h_org, v_org) = match self.mode {
            OutputMode::Rgb565LiveView => (320, 240, 0x3F, 0x03),
            OutputMode::RawBayerCapture => (640, 480, 0x22, 0x07),
        };
        if w == 0 || h == 0 || x.saturating_add(w) > max_w || y.saturating_add(h) > max_h {
            return Err(CameraError::InvalidWindow);
        }
        let (w_hi, h_hi) = (((w >> 2) & 0xFF) as u8, ((h >> 1) & 0xFF) as u8);
        let hstart = ((h_org + (x >> 2)) & 0xFF) as u8;
        let vstrt = ((v_org + (y >> 1)) & 0xFF) as u8;
        self.write_seq(&[
            (0x17, &[hstart, w_hi, vstrt, h_hi]),
            (0x29, &[w_hi]),
            (0x2C, &[h_hi]),
        ])?;

        let (x_l, y_l, w_l, h_l) = ((x & 3) as u8, (y & 1) as u8, (w & 3) as u8, (h & 1) as u8);
        let href = self.sccb.read_reg(REG_HREF)?;
        self.sccb.write_reg(
            REG_HREF,
            (href & 0x80) | (y_l << 6) | (x_l << 4) | (h_l << 2) | w_l,
        )?;
        // Preserve `EXHCH` (`0x2A`) upper 5 bits when updating output size LSBs.
        let exhch = self.sccb.read_reg(REG_EXHCH)?;
        self.sccb
            .write_reg(REG_EXHCH, (exhch & 0xF8) | (h_l << 2) | w_l)
    }

    pub fn set_gain(&mut self, gain: u8) -> Result<(), CameraError> {
        if self.cached_gain != Some(gain) {
            self.sccb.write_reg(0x00, gain)?;
            self.cached_gain = Some(gain);
        }
        Ok(())
    }

    pub fn set_exposure(&mut self, exposure: u16) -> Result<(), CameraError> {
        if self.cached_exposure != Some(exposure) {
            let [hi, lo] = exposure.to_be_bytes();
            self.sccb.write_reg(0x08, hi)?;
            self.sccb.write_reg(0x10, lo)?;
            self.cached_exposure = Some(exposure);
        }
        Ok(())
    }

    pub fn enter_sleep(&mut self) -> Result<(), CameraError> {
        self.sccb.write_reg(REG_COM7, 0x80)?;
        board::delay_ms(5);
        let com2 = self.sccb.read_reg(REG_COM2)?;
        self.sccb.write_reg(REG_COM2, com2 | 0x10)?;
        self.cached_gain = None;
        self.cached_exposure = None;
        Ok(())
    }

    pub fn exit_sleep(&mut self) -> Result<(), CameraError> {
        let com2 = self.sccb.read_reg(REG_COM2)?;
        self.sccb.write_reg(REG_COM2, com2 & !0x10)?;
        board::delay_ms(5);
        self.write_seq(BASELINE_SEQ)?;
        self.set_output_mode(OutputMode::Rgb565LiveView)
    }

    fn write_seq(&mut self, seq: &[(u8, &[u8])]) -> Result<(), CameraError> {
        for &(base, vals) in seq {
            for (i, &val) in vals.iter().enumerate() {
                self.sccb
                    .write_reg(base.wrapping_add(u8::try_from(i).unwrap_or(0)), val)?;
            }
        }
        Ok(())
    }
}

/// `AverLogic` AL422B 3 Mbit FIFO controller on the C3M1 Mainboard.
#[derive(Debug, Default)]
pub struct Al422bFifo(());

#[expect(
    clippy::unused_self,
    reason = "enforces exclusive AL422B FIFO ownership"
)]
impl Al422bFifo {
    #[must_use]
    pub const fn new() -> Self {
        Self(())
    }

    pub fn reset_write_pointer(&mut self) {
        // SAFETY: `Al422bFifo` exclusively owns PD6; BSRR writes are atomic.
        let d = unsafe { &*pac::GPIOD::ptr() };
        board::set_pin_low(d, pins::OV_WRST_PD);
        board::delay_us(3); // >= 2 us AL422B minimum
        board::set_pin_high(d, pins::OV_WRST_PD);
    }

    /// Enables hardware-gated FIFO writes (`PD10` high before `PD11` low so `U7` never contends).
    pub fn enable_hardware_capture(&mut self) {
        // SAFETY: `Al422bFifo` exclusively owns PB3, PD10, PD11; BSRR writes are atomic.
        let (d, b) = unsafe { (&*pac::GPIOD::ptr(), &*pac::GPIOB::ptr()) };
        board::set_pin_high(d, pins::FIFO_WE_OVERRIDE_PD);
        board::set_pin_low(d, pins::FIFO_WE_BUF_OE_PD);
        board::set_pin_high(b, pins::OV_WEN_PB);
    }

    pub fn disable_capture(&mut self) {
        // SAFETY: `Al422bFifo` exclusively owns PB3, PD10, PD11; BSRR writes are atomic.
        let (d, b) = unsafe { (&*pac::GPIOD::ptr(), &*pac::GPIOB::ptr()) };
        board::set_pin_low(b, pins::OV_WEN_PB);
        board::set_pin_high(d, pins::FIFO_WE_BUF_OE_PD);
        board::set_pin_high(d, pins::FIFO_WE_OVERRIDE_PD);
    }

    pub fn reset_read_pointer(&mut self) {
        // SAFETY: `Al422bFifo` exclusively owns PG14 and PB4; BSRR writes are atomic.
        let (g, b) = unsafe { (&*pac::GPIOG::ptr(), &*pac::GPIOB::ptr()) };
        board::set_pin_low(g, pins::OV_RRST_PG);
        board::set_pin_low(b, pins::OV_RCLK_PB);
        cortex_m::asm::nop();
        board::set_pin_high(b, pins::OV_RCLK_PB);
        cortex_m::asm::nop();
        board::set_pin_low(b, pins::OV_RCLK_PB);
        board::set_pin_high(g, pins::OV_RRST_PG);
    }

    #[must_use]
    pub fn begin_read(&mut self) -> FifoReadGuard<'_> {
        // SAFETY: `Al422bFifo` exclusively owns PG15; BSRR write is atomic.
        board::set_pin_low(unsafe { &*pac::GPIOG::ptr() }, pins::OV_OE_PG);
        FifoReadGuard { _fifo: self }
    }
}

/// Scoped read guard keeping AL422B `OV_OE` (`PG15`) asserted only during reads.
#[derive(Debug)]
pub struct FifoReadGuard<'fifo> {
    _fifo: &'fifo mut Al422bFifo,
}

#[expect(
    clippy::unused_self,
    reason = "requires active FifoReadGuard holding /OE low"
)]
impl FifoReadGuard<'_> {
    #[inline]
    #[must_use]
    pub fn read_byte(&mut self) -> u8 {
        // SAFETY: `Al422bFifo` exclusively owns PB4; GPIOG->IDR read is atomic.
        let (b, g) = unsafe { (&*pac::GPIOB::ptr(), &*pac::GPIOG::ptr()) };
        board::set_pin_high(b, pins::OV_RCLK_PB);
        let byte = ((g.idr.read().bits() >> pins::OV_DATA_SHIFT_PG) & 0xFF) as u8;
        board::set_pin_low(b, pins::OV_RCLK_PB);
        byte
    }

    #[inline]
    pub fn skip_bytes(&mut self, count: usize) {
        // SAFETY: `Al422bFifo` exclusively owns PB4; BSRR writes are atomic.
        let b = unsafe { &*pac::GPIOB::ptr() };
        for _ in 0..count {
            board::set_pin_high(b, pins::OV_RCLK_PB);
            board::set_pin_low(b, pins::OV_RCLK_PB);
        }
    }

    pub fn read_raw_bytes(&mut self, dst: &mut [u8]) {
        for slot in dst {
            *slot = self.read_byte();
        }
    }

    pub fn read_rgb565_row(&mut self, dst: &mut [u16]) {
        for px in dst {
            *px = u16::from_be_bytes([self.read_byte(), self.read_byte()]);
        }
    }

    pub fn read_rgb565_row_zoom2x(&mut self, src_width: usize, dst: &mut [u16]) {
        let crop = (dst.len() / 2).min(src_width);
        let left = (src_width - crop) / 2;
        self.skip_bytes(left * 2);
        for pair in dst.chunks_exact_mut(2).take(crop) {
            let px = u16::from_be_bytes([self.read_byte(), self.read_byte()]);
            pair[0] = px;
            pair[1] = px;
        }
        self.skip_bytes((src_width - crop - left) * 2);
    }
}

impl Drop for FifoReadGuard<'_> {
    fn drop(&mut self) {
        // SAFETY: `Al422bFifo` exclusively owns PG15; BSRR write is atomic.
        board::set_pin_high(unsafe { &*pac::GPIOG::ptr() }, pins::OV_OE_PG);
    }
}
