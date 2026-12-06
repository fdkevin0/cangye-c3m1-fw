# Flashing, Debugging & Factory Recovery

> [!CAUTION]
> **NEVER PLUG A STANDARD 5 V USB CABLE OR CHARGER INTO THE MICRO-USB PORT (`USB1`)!**
>
> `USB1` is **not** a USB data or power port—it is a raw **3.3 V SWD debug interface** whose Pin 1 (`VBUS`) connects directly to the STM32 `VCC3.3` rail with **no over-voltage or reverse-current protection**. Connecting 5 V to `USB1` will permanently destroy the MCU and 3.3 V peripherals.
>
> - Use **Type-C (`USB3`)** for 5 V battery charging only.
> - Use **Micro-USB (`USB1`)** exclusively with a custom **3.3 V SWD breakout cable** wired to a debug probe (ST-Link V2, CMSIS-DAP, or J-Link).

## 1. Micro-USB SWD Pinout (`USB1`)

`USB1` sits between the Type-C charging port (`USB3`, left) and the reset button (`SW3`, right). Pin order matches standard Micro-USB Pins 1 → 5:

| `USB1` Pin | Standard USB Name | C3M1 Signal | MCU Connection | Voltage |
|---|---|---|---|---|
| **1** | `VBUS` | **`VCC3.3`** | Main 3.3 V rail | **3.3 V ONLY** |
| **2** | `D-` | **`SWDIO`** | `PA13` (via 100 Ω `R11`) | 3.3 V |
| **3** | `D+` | **`SWCLK`** | `PA14` (via 100 Ω `R12`) | 3.3 V |
| **4** | `ID` | **`RESET`** | `NRST` (Pin 25) | 3.3 V active-low |
| **5** | `GND` | **`GND`** | Ground (shell tied to `GND`) | 0 V |

### Powering Safely During Flashing

Choose **one** power source at a time—never power the board from both the internal battery/boost rail and a probe's 3.3 V supply simultaneously:

- **Option A (recommended)**: Turn the camera power switch (`SW4`) **OFF** and power the 3.3 V rail from the debug probe's 3.3 V output (only if your probe supplies clean 3.3 V; note `VCC5.0` will be unpowered, so LCD/CMOS won't run until you switch to battery power).
- **Option B (live debugging)**: Power the camera from its battery (`SW4` **ON**) and connect Pin 1 (`VCC3.3`) **only** to a probe voltage-sense (`VTref`) pin—leave probe power-supply 3.3 V disconnected so rails do not fight.

## 2. Back Up Stock Flash First

Before erasing or flashing your camera for the first time, dump the full 512 KiB internal Flash (`0x0800_0000 .. 0x0808_0000`) so you always have an exact personal backup:

### Using `probe-rs`

```bash
probe-rs read --chip STM32F103ZE b8 0x08000000 524288 > c3m1-stock-backup.txt
```

### Using OpenOCD (recommended for raw binary backup)

```bash
openocd -f interface/stlink.cfg -f target/stm32f1x.cfg \
  -c "init; halt; dump_image c3m1-stock-backup.bin 0x08000000 0x80000; exit"
```

Store `c3m1-stock-backup.bin` safely off-repo (never commit vendor binaries to Git).

## 3. Flashing `cangye-c3m1-fw`

### Option A: `probe-rs` (with live `defmt` RTT logs)

Install [`probe-rs`](https://probe.rs/) and ensure the Cortex-M3 target is installed:

```bash
rustup target add thumbv7m-none-eabi
cargo install probe-rs-tools
```

Build, flash, and attach live RTT logging:

```bash
cargo run -p cangye-c3m1-fw --target thumbv7m-none-eabi --release
```

Or flash a pre-built ELF directly:

```bash
cargo build -p cangye-c3m1-fw --target thumbv7m-none-eabi --release
probe-rs download --chip STM32F103ZE target/thumbv7m-none-eabi/release/cangye-c3m1-fw
probe-rs reset --chip STM32F103ZE
```

### Option B: OpenOCD

```bash
cargo build -p cangye-c3m1-fw --target thumbv7m-none-eabi --release
openocd -f interface/stlink.cfg -f target/stm32f1x.cfg \
  -c "program target/thumbv7m-none-eabi/release/cangye-c3m1-fw verify reset exit"
```

### Troubleshooting SWD Attach

If the probe cannot attach (for example, while the MCU is in low-power sleep):

1. Ensure `RESET` (`USB1` Pin 4) is wired to your probe's `NRST` pin and enable connect-under-reset (`--connect-under-reset` in `probe-rs`, or `reset_config srst_only connect_assert_srst` in OpenOCD).
2. Alternatively, hold the mainboard reset button (`SW3`) down, start the flash command, and release `SW3` immediately.

## 4. Factory Recovery (Restoring Official Stock Firmware)

To restore your camera to stock firmware:

1. Obtain the official **`C3M1生产烧录.hex`** from the creator's official MakerWorld package:
   `https://makerworld.com.cn/zh/models/USc4384bbf33f155`
   *(or use your own `c3m1-stock-backup.bin` dumped in Section 2).*
2. Flash the stock image via `probe-rs` or OpenOCD:

```bash
# With probe-rs (official .hex)
probe-rs download --chip STM32F103ZE --binary-format hex C3M1生产烧录.hex
probe-rs reset --chip STM32F103ZE

# With OpenOCD (official .hex)
openocd -f interface/stlink.cfg -f target/stm32f1x.cfg \
  -c "program C3M1生产烧录.hex verify reset exit"

# Or restore your raw binary backup with OpenOCD
openocd -f interface/stlink.cfg -f target/stm32f1x.cfg \
  -c "program c3m1-stock-backup.bin 0x08000000 verify reset exit"
```

> [!WARNING]
> **Do NOT flash firmware built from the vendor archive's `C3M1_Camera/` CubeIDE project.** That source tree targets an ALIENTEK Elite F103 development board and drives `PB7` (`SDOK` card-detect), `PD9` (`LED1`), and `PD10` (FIFO `/WE`) with conflicting pin modes. Use only `C3M1生产烧录.hex` (or your personal Flash dump) for factory recovery.

## Related Guides

- [First-Time Hardware Bring-Up Checklist](hardware-bringup-checklist.md)
- [Hardware Pinout & Electrical Invariants](hardware-pinout.md)
- [Architecture & Stock Bug Fixes](architecture.md)
