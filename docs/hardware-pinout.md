# C3M1 Hardware Pinout & Electrical Invariants

Authoritative hardware reference for the **Cangye C3 Mark I (C3M1) V1.0** 3-PCB modular camera, cross-verified across the official V1.0 schematics (`Board 1` Mainboard, `Board 2` Top Board, `Board 3` CMOS Module) and production hardware behavior.

> [!CAUTION]
> **Critical Warning**: The legacy `C3M1_Camera/` example project in the vendor archive targets an ALIENTEK Elite F103 development board, **not** the C3M1 PCB. Flashing it onto C3M1 hardware causes active GPIO shorts on `PB7` (`SDOK`), `PD9` (`LED1`), and `PD10` (`/WE`). All firmware must follow the production pinout below.

## 1. Multi-Board Overview & Power Architecture

| Board | Role | Local Regulation | Interconnect |
|---|---|---|---|
| **Board 1 (Mainboard)** | `STM32F103ZET6`, `AL422B-PBF` FIFO + glue logic (`SN74LVC1G00`, `SN74LVC1G125`), `TP4056` charger, `MT3608L` boost, full-size SD slot (`SD-106M`), Micro-USB SWD (`USB1`), Type-C charge (`USB3`), `SW3`/`SW5` | `AMS1117-3.3` (`VCC5.0` → `VCC3.3`) | `FPC3` (24P) to Board 2; `X2` (18P) to Board 3 |
| **Board 2 (Top Board)** | Bare 2.0" `ZJY200K-IF09` LCD (`P1` 22P FPC) + NPN backlight switch (`Q3`), 16-pos BCD dial (`SW6`), advance lever (`SW1`), 3 tactile keys (`SW2`–`SW4`), status red `LED1` | `XC6206P332MR` (`VCC5.0` → `VCC3.3`) | `FPC2` (24P) to Board 1 (**mirrored 1↔24**) |
| **Board 3 (CMOS Module)** | `OV7725` VGA CMOS sensor, 12 MHz active oscillator (`OSC1`) | `XC6206P332MR` (`VCC5.0` → `3.3 V`) → `XC6206P282MR` (`2.8 V DOVDD`) | `X1` (18P) to Board 1 (**mirrored 1↔18**) |

### MCU Core & Clocking (`STM32F103ZET6`, LQFP144)

- **SYSCLK / HCLK / APB2 / FSMC / SDIO**: 72 MHz (`8 MHz` HSE crystal `X1` × 9 PLL); **APB1**: 36 MHz; **ADC**: 12 MHz (`ADCPRE = /6`).
- **RTC / LSE**: No 32.768 kHz crystal (`PC14`/`PC15` NC); `VBAT` tied to `VCC3.3`.
- **Boot pins**: `BOOT0` pulled down via 10 kΩ (`R2`); `PB2` (`BOOT1`) left floating.
- **Debug remap**: Firmware **must** configure `AFIO_MAPR.SWJ_CFG = 0b010` (SWD-only, JTAG disabled) at startup to free `PB3` (`OV_WEN`) and `PB4` (`OV_RCLK`) while keeping `PA13`/`PA14` active for SWD.
- **Unconnected peripherals**: `PA9`/`PA10` (`USART1`), `PA11`/`PA12` (USB), `PB5`/`PE5`/`PB8` (no buzzer or dev-board LEDs) are NC.

## 2. Authoritative Pinout Truth Table

### 2.1 LCD Subsystem (`ZJY200K-IF09`, 2.0" `320×240` Landscape IPS, ST7789V2/V3, 8-bit 8080 FSMC Bank 1)

Native panel matrix is `240×320`; C3M1 mounts the display in **`320×240` Landscape (`MADCTL = 0xA0`, `CASET = 0..319`, `RASET = 0..239`)** with the 22-pin FPC ribbon on the left edge (verified in both production firmware and hardware assembly video). `CS` is hardwired to `GND` (always selected); `TE` is NC; `FSMC_A10` (`PG0`) selects command vs. data (`0x6000_0000` = Command/REG, `0x6000_0400` = Data/RAM, byte accesses).

| Signal | MCU Pin | Mode | Notes |
|---|---|---|---|
| `FSMC_D0` | `PD14` | AF Push-Pull | 8-bit parallel data bit 0 |
| `FSMC_D1` | `PD15` | AF Push-Pull | 8-bit parallel data bit 1 |
| `FSMC_D2` | `PD0` | AF Push-Pull | 8-bit parallel data bit 2 |
| `FSMC_D3` | `PD1` | AF Push-Pull | 8-bit parallel data bit 3 |
| `FSMC_D4` | `PE7` | AF Push-Pull | 8-bit parallel data bit 4 |
| `FSMC_D5` | `PE8` | AF Push-Pull | 8-bit parallel data bit 5 |
| `FSMC_D6` | `PE9` | AF Push-Pull | 8-bit parallel data bit 6 |
| `FSMC_D7` | `PE10` | AF Push-Pull | 8-bit parallel data bit 7 |
| `FSMC_NOE` (`RD`) | `PD4` | AF Push-Pull | Read strobe |
| `FSMC_NWE` (`WR`) | `PD5` | AF Push-Pull | Write strobe |
| `FSMC_A10` (`RS/DC`) | `PG0` | AF Push-Pull | `0` = Command (`0x6000_0000`), `1` = Data (`0x6000_0400`) |
| `LCDEN` (Backlight) | `PF4` | Output Push-Pull | Drives NPN `Q3` base via 1 kΩ (`R8`); 10 kΩ `R9` pulls **up** to `VCC3.3` (defaults ON when floating) |
| `LCDRST` (Reset) | `PF5` | Output Push-Pull | Active-low hardware reset (pulse low ≥10 ms, wait ≥120 ms) |

### 2.2 Camera (`OV7725`) & 3 Mbit FIFO (`AL422B-PBF`)

OV7725 is clocked by a 12 MHz active oscillator (`OSC1`, 2.8 V `DOVDD`). Sensor `D2..D9` feed AL422B `DI0..DI7`; `PCLK(OUT)` feeds `WCK`; `/RE` is tied to `GND`. Write-enable `/WE` is gated by `U4` (`SN74LVC1G00` NAND of `OV_WEN` and `HREF(OUT)`) through tri-state buffer `U7` (`SN74LVC1G125`, `OE# = PD11`), with `PD10` also connected directly to `/WE` for MCU override/monitoring.

| Signal | MCU Pin | Mode | Notes |
|---|---|---|---|
| `OV_D0..OV_D7` | `PG1..PG8` | Input Pull-Up | Read byte via `((GPIOG->IDR >> 1) & 0xFF)` |
| `OV_VSYNC` | `PA8` | Input / `EXTI9_5` | Frame sync (22 pF `C21` to GND) |
| `OV_SCL` (SCCB) | `PD3` | **Output Open-Drain** | 10 kΩ pull-up to **2.8 V `DOVDD`** — **never Push-Pull!** |
| `OV_SDA` (SCCB) | `PG13` | **Output Open-Drain** | 10 kΩ pull-up to **2.8 V `DOVDD`** |
| `OV_WRST` | `PD6` | Output Push-Pull | AL422B `/WRST` (active-low, hold ≥2 µs) |
| `OV_WEN` | `PB3` | Output Push-Pull | Feeds `U4` NAND with `HREF`; requires JTAG disabled |
| `OV_RCLK` | `PB4` | Output Push-Pull | AL422B `RCK`; requires JTAG disabled |
| `OV_RRST` | `PG14` | Output Push-Pull | AL422B `/RRST` (active-low) |
| `OV_OE` | `PG15` | Output Push-Pull | AL422B `/OE` (active-low output enable) |
| `FIFO_WE_OVERRIDE` | `PD10` | **Output Open-Drain** | Wired directly to AL422B `/WE`; release high-Z when `U7` drives `/WE` |
| `FIFO_WE_BUF_OE` | `PD11` | Output Push-Pull | `U7` (`SN74LVC1G125`) `OE#` (low enables `U4` NAND drive) |

### 2.3 Full-Size SD Card (`CARD1`, `SD-106M`, 4-bit SDIO)

| Signal | MCU Pin | Mode | Notes |
|---|---|---|---|
| `SDIO_D0..D3` | `PC8..PC11` | AF Push-Pull | 47 kΩ external pull-ups (`R4`–`R7`) |
| `SDIO_CK` | `PC12` | AF Push-Pull | 100 Ω series damping resistor (`R9`) |
| `SDIO_CMD` | `PD2` | AF Push-Pull | 47 kΩ external pull-up (`R8`) |
| `SDOK` (Card Detect) | `PB7` | **Input Pull-Up** | 47 kΩ pull-up (`R10`); `0 = card inserted`, `1 = no card`. **Never drive Push-Pull!** |

### 2.4 Inputs, Battery Sense, Status LED & Debug

| Signal | MCU Pin | Mode | Notes |
|---|---|---|---|
| `KEYISO` (`SW3`) | `PF1` | Input (Pull-Up / EXTI) | Active-low tactile button (10 kΩ PU + 100 nF + 1 kΩ) |
| `KEYSHOT` (`SW2`) | `PF2` | Input (Pull-Up / EXTI) | Active-low shutter button (10 kΩ PU + 100 nF + 1 kΩ) |
| `KEY4X` (`SW4`) | `PF3` | Input (Pull-Up / EXTI) | Active-low 4x digital zoom toggle (10 kΩ PU + 100 nF + 1 kΩ) |
| `TSR1/2/4/8` (`SW6`) | `PF6..PF9` | **Input Pull-Down** | 16-position BCD shutter dial (`PF6`=bit 0 .. `PF9`=bit 3); common `C` via single 10 kΩ `R10` to `VCC3.3` |
| `FILMKEY` (`SW1`) | `PF10` | Input Pull-Up | Active-low film-advance lever switch (10 kΩ PU + 100 nF + 1 kΩ) |
| `NUMRST` (`SW5`) | `PA3` | Input | Mainboard shutter-count reset button (active-low, 10 kΩ PU + 1 µF) |
| `BAT_ADC` | `PA1` | Analog (`ADC1_IN1`) | 1:2 battery divider (`R17`/`R18` 10 kΩ / 10 kΩ + 100 nF); `Vbat = raw * 6600 / 4095 mV` |
| `LED1` (Status Red) | `PD9` | **Output Low (ON) / Floating Input (OFF)** | Anode to `VCC5.0` (~6.19 V) via 1 kΩ `R2`, cathode to 5 V-tolerant `PD9` |
| `SWDIO` / `SWCLK` | `PA13` / `PA14` | SWD | Routed via 100 Ω (`R11`/`R12`) to `USB1` pins 2 & 3 |
| `NRST` | Pin 25 | Reset | Mainboard `SW3` + `USB1` pin 4 |

## 3. Mirrored Board-to-Board FPC Connectors

Both board-to-board 0.5 mm FPC headers invert pin numbering between mating boards (`1 ↔ N`):

- **24-pin Mainboard `FPC3` ↔ Top Board `FPC2`** (`FPC-05FB-24PH20`): Pin 1 on `FPC3` maps to Pin 24 on `FPC2`. Carries `VCC5.0`, `GND`, 8× FSMC data, `A10`/`NWE`/`NOE`, `LCDEN`, `LCDRST`, `FILMKEY`, `TSR1..8`, `KEY4X`/`KEYSHOT`/`KEYISO`, `LED1`.
- **18-pin Mainboard `X2` ↔ CMOS Board `X1`** (`AFC01-S18FCA-00`): Pin 1 on `X2` maps to Pin 18 on `X1`. Carries `VCC5.0`, 4× `GND` shields, `PCLK(OUT)`, `HREF(OUT)`, `OV_SCL`, `OV_SDA`, `D0..D7(OUT)`, `OV_VSYNC`.

Verify contact orientation (same-side vs. reverse-side ribbon) before replacing an FPC cable.

## 4. Electrical Hazards & Design Caveats

1. **`USB1` Micro-USB 3.3 V SWD hazard**: Pin 1 (`VBUS`) connects directly to `VCC3.3` with no diode or regulator. Applying 5 V destroys the MCU and 3.3 V peripherals.
2. **`XC6206` LDO input over-voltage margin**: `MT3608L` feedback (`R19 = 47 kΩ`, `R16 = 5.1 kΩ`) boosts `VCC5.0` to **6.13–6.19 V**, which exceeds the 6.0 V recommended operating maximum (and approaches the 6.5 V absolute maximum) of `XC6206P332MR` on Board 2 and Board 3.
3. **`PD3` (`OV_SCL`) voltage-domain crossing**: Driving `PD3` push-pull to 3.3 V back-feeds OV7725's 2.8 V `DOVDD` rail through input ESD diodes (`3.3 V > 2.8 V + 0.3 V`). `PD3` **must** stay Open-Drain.
4. **`PF6..PF9` BCD dial pull-downs**: Common `C` uses a single shared 10 kΩ pull-up (`R10`) with no external pull-downs on `PF6..PF9`. Firmware must enable STM32 internal pull-downs (~40 kΩ); note that positions with multiple bits closed (`0x7`, `0xF`) form a parallel divider (~40 kΩ / N against 10 kΩ), leaving valid `VIH` margin on 3.3 V logic when internal pull-downs are active.
5. **`PD9` (`LED1`) off-state leakage**: Because `LED1` anode sits at ~6.19 V (`VCC5.0`), driving `PD9` push-pull HIGH (`3.3 V`) leaves ~2.9 V across the red LED + 1 kΩ resistor, keeping `LED1` dimly lit and sinking current into the 3.3 V rail. Because `PD9` is a 5 V-tolerant (`FT`) pin, switching `PD9` to **floating input** (`Input::Floating`) cleanly turns the LED off (~4.2–4.3 V at the cathode after forward drop).
6. **Standby battery drain & charging**: Battery divider `R17`/`R18` (20 kΩ total) sits ahead of power switch `SW4`, drawing ~185–210 µA continuously even when switched off. `TP4056` has no load-sharing power-path MOSFET; avoid operating the camera while charging. USB-C `USB3` ties `CC1` and `CC2` to a single shared 5.1 kΩ resistor (`R20`), which may fail 5 V negotiation with e-marked USB-C-to-C PD cables (use USB-A-to-C if charging fails).

## Related Guides

- [First-Time Hardware Bring-Up Checklist](hardware-bringup-checklist.md)
- [Flashing & Factory Recovery](flashing-and-recovery.md)
- [Architecture & Stock Bug Fixes](architecture.md)
- [Dual-Theme UI Design & Screenshots](ui-themes.md)
