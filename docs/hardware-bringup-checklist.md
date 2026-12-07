# First-Time Hardware Bring-Up Checklist

Follow this step-by-step checklist the first day you bring up a physical **Cangye C3 Mark I (C3M1) V1.0** with `cangye-c3m1-fw`. Complete each check in order before moving to the next.

> [!CAUTION]
> **STOP AND CHECK `USB1` BEFORE PLUGGING ANYTHING IN!**
>
> The Micro-USB connector (`USB1`) is a **3.3 V SWD header** whose Pin 1 (`VBUS`) connects directly to `VCC3.3` with zero protection. Plugging a standard 5 V USB cable or charger into `USB1` will permanently destroy the board. See [docs/flashing-and-recovery.md](flashing-and-recovery.md) for the full pinout.

## 1. SWD Cable & 3.3 V Polarity Check (`USB1`)

- [ ] Verify your custom Micro-USB SWD breakout cable with a multimeter **before** connecting it to the camera:
  - Pin 1 (`VBUS`) → Probe `3.3 V` (or `VTref` only if battery-powered) — measure `<= 3.35 V`, **never 5 V**
  - Pin 2 (`D-`) → `SWDIO` (`PA13`)
  - Pin 3 (`D+`) → `SWCLK` (`PA14`)
  - Pin 4 (`ID`) → `NRST`
  - Pin 5 (`GND`) + shield → `GND`
- [ ] Enforce the **single power-source rule**:
  - Either switch camera power (`SW4`) **OFF** and power `VCC3.3` from the probe for flashing only, **OR**
  - Switch `SW4` **ON** (battery power) and leave the probe's 3.3 V output **disconnected** (connect Pin 1 only to `VTref`).
- [ ] Confirm a FAT32-formatted SD/SDHC card (<= 32 GB recommended for default `storage-sdmmc`) is on hand, and disconnect any Type-C charging cable from `USB3` while operating the camera.

## 2. Back Up Factory Flash Before Erasing

- [ ] Dump all 512 KiB of internal Flash (`0x0800_0000..0x0808_0000`) to a safe location **outside** this Git repository before erasing:

```bash
# Recommended: raw binary backup via OpenOCD
openocd -f interface/stlink.cfg -f target/stm32f1x.cfg \
  -c "init; halt; dump_image c3m1-stock-backup.bin 0x08000000 0x80000; exit"
```

*(If using `probe-rs`, see the backup command in [docs/flashing-and-recovery.md](flashing-and-recovery.md#2-back-up-stock-flash-first).)*

- [ ] Verify `c3m1-stock-backup.bin` is exactly **524,288 bytes** (`512 KiB`) and non-empty.

## 3. Flash the Release Firmware

- [ ] Build and flash the release ELF via `probe-rs` (streams live `defmt` RTT logs) or OpenOCD:

```bash
# Option A: probe-rs (builds, flashes, and attaches RTT logs)
cargo run -p cangye-c3m1-fw --target thumbv7m-none-eabi --release

# Option B: OpenOCD
cargo build -p cangye-c3m1-fw --target thumbv7m-none-eabi --release
openocd -f interface/stlink.cfg -f target/stm32f1x.cfg \
  -c "program target/thumbv7m-none-eabi/release/cangye-c3m1-fw verify reset exit"
```

- [ ] Disconnect the SWD probe (or ensure probe 3.3 V supply is disconnected) and power the camera cleanly from its battery via `SW4` **ON** so `VCC5.0` powers the LCD and CMOS module.

## 4. Hardware Self-Test Screen (Hold `KEY4X` at Boot)

- [ ] Hold **`KEY4X` (`PF3`)** down while flipping `SW4` **ON** (or pressing `SW3` reset) to enter the built-in **Hardware Self-Test Diagnostic Screen**.
- [ ] Verify every subsystem live on screen:
  - [ ] **LCD orientation & backlight**: Text renders crisp left-to-right in **`320×240` Landscape (`MADCTL = 0xA0`)**, backlight (`PF4`) is clean with no color inversion artifacts.
  - [ ] **OV7725 CMOS sensor**: Open-drain SCCB (`PD3`/`PG13`) detects the sensor with valid `PID`/`VER` (`0x77`/`0x21`) and `MID` (`0x7FA2`).
  - [ ] **SD card slot (`PB7` `SDOK`)**: Remove and re-insert the SD card; verify `PB7` toggles cleanly and reports a valid non-zero block count when seated.
  - [ ] **Battery ADC (`PA1` + `VREFINT`)**: Ratiometrically compensated millivolt reading is plausible for a Li-ion cell (`~3500–4200 mV`, matching a multimeter check).
  - [ ] **16-position BCD shutter dial (`PF6..PF9`)**: Rotate through all 16 detents (`0..15`) and verify every value updates cleanly with zero stuck bits. *(Note whether your top-plate silkscreen reads ascending or reversed.)*
  - [ ] **Advance lever & tactile keys**: Pull the film-advance lever (`PF10`) and press `KEYISO` (`PF1`) / `KEY4X` (`PF3`) to confirm clean actuation.
- [ ] Press **`KEYSHOT` (`PF2`)** to exit Self-Test and continue into normal boot.

## 5. Live View, `4X` Zoom & Focus Peaking Check

- [ ] Confirm smooth live viewfinder streaming with accurate orientation (no horizontal mirror or 180° flip) and bottom HUD telemetry.
- [ ] Short-press **`KEYISO` (`PF1`)**: confirm ISO cycles `100` → `200` → `400` → `800` and image brightness steps accordingly.
- [ ] Rotate the **shutter dial**: confirm HUD shutter denominator updates smoothly across all 16 slots (`1/8000`..`1/4`) and exposure responds cleanly.
- [ ] Short-press **`KEY4X` (`PF3`)**: confirm center `4X` digital zoom crop + 300 ms overlay, and short-press again to return to `1X`.
- [ ] Long-press **`KEY4X` (~800 ms)**: confirm crisp `CRIMSON` focus-peaking highlights trace in-focus high-contrast edges as you turn the lens focus ring; long-press again to toggle off.
- [ ] Verify status LED (`LED1`, `PD9`) is **completely off** (no dim red glow) in `LiveView`.

## 6. Capture `C3_00001.DNG` & Validate on Host

- [ ] Press **`KEYSHOT` (`PF2`)** to capture a frame.
- [ ] Confirm `LED1` illuminates during capture, then the non-blocking **Advance Lever** prompt appears once writing finishes.
- [ ] Pull the **film-advance lever (`PF10`)** and confirm immediate return to `LiveView` with the frame counter incremented by 1.
- [ ] Power off (`SW4` **OFF**), move the SD card to a computer, and validate the captured DNG:
  - [ ] File exists in the root directory as `C3_00001.DNG` (strict 8.3 name) and size is **`307,712` bytes** (`512` B header + `640×480` 8-bit Bayer RAW; or `614,912` B if configured for 16-bit).
  - [ ] Open `C3_00001.DNG` in Adobe Lightroom, Camera Raw, RawTherapee, or darktable: verify clean demosaicing, correct upright/non-mirrored orientation, and natural daylight white balance.
  - [ ] Run `exiftool` to inspect DNG 1.4 tags:

```bash
exiftool -ImageWidth -ImageHeight -BitsPerSample -StripOffsets -StripByteCounts \
  -Orientation -CFAPattern -DNGVersion -UniqueCameraModel -WhiteLevel C3_00001.DNG
```

Expected key fields: `ImageWidth: 640`, `ImageHeight: 480`, `StripOffsets: 512`, `Orientation: Horizontal (normal)`, `UniqueCameraModel: Cangye C3 Mark I`, `DNGVersion: 1.4.0.0`.

## 7. Theme Switch, `FLASH_NV` Persistence & Hot-Swap Recovery

- [ ] Long-press **`KEYISO` (~800 ms)** in `LiveView`: verify the display immediately switches between `Classic` (`320×210` viewport) and `Rangefinder` (`320×212` viewport, 4-bit AA typography, and Li-ion `SoC%`).
- [ ] Change ISO and Focus Peaking, then **power-cycle** via `SW4` (**OFF** → wait 3 s → **ON**): verify your chosen theme (including the 16-frame `Rangefinder` crimson boot reveal when selected), ISO, and Focus Peaking state are restored from `FLASH_NV` (`0x0807_0000`).
- [ ] Remove the SD card while powered on: verify the camera transitions cleanly to the recoverable `NoCard` screen (never hangs). Re-insert the SD card and verify automatic recovery back to `LiveView`.
- [ ] Leave the camera idle for 60 seconds: verify backlight turns off and the MCU enters true `WFI` sleep; press `KEYSHOT` or pull the lever to wake cleanly.

## 8. Emergency Factory Recovery

If you ever need to restore factory behavior, flash either your personal `c3m1-stock-backup.bin` from Step 2 or the official **`C3M1生产烧录.hex`** from the [MakerWorld C3M1 package](https://makerworld.com.cn/zh/models/USc4384bbf33f155):

```bash
# Restore official MakerWorld hex with probe-rs
probe-rs download --chip STM32F103ZE --binary-format hex C3M1生产烧录.hex
probe-rs reset --chip STM32F103ZE

# Or restore your raw Flash backup with OpenOCD
openocd -f interface/stlink.cfg -f target/stm32f1x.cfg \
  -c "program c3m1-stock-backup.bin 0x08000000 verify reset exit"
```

> [!WARNING]
> Never flash a build from the vendor archive's `C3M1_Camera/` CubeIDE project—it targets an ALIENTEK dev board and conflicts with C3M1 pins `PB7`, `PD9`, and `PD10`. See [docs/flashing-and-recovery.md](flashing-and-recovery.md) and [docs/hardware-pinout.md](hardware-pinout.md) for details.
