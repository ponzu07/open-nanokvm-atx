# open-nanokvm-atx

[日本語](README.ja.md)

Unofficial firmware for the Sipeed NanoKVM-Pro **ATX** (the PCIe bracket model), built from source.

It is Trusted Firmware-A, a 1 KB boot loader, Linux 6.18 and four small Rust programs, running from RAM. There is no shell, SSH or cloud service.

**Tested on one device: HDMI input from 640x480 to 2560x1440, audio, keyboard, mouse, USB drive, streaming, `try`, `install`, fallback to stock. Not tested on hardware yet: a cold start after `install`, the ATX buttons.**

- H.264 video and HDMI audio in the browser, only while someone is watching
- Keyboard and mouse (absolute or relative), US and JIS on-screen keyboards, text input from phones
- ISO and disk images on your computer as a read-only USB drive, without uploading them first
- Power button, reset button and status LEDs

Two parts stay as shipped: the SoC's first-stage loader (SPL) and the firmware inside the HDMI receiver. Wi-Fi is not supported.

## Build

```sh
./build.sh    # needs podman, writes out/
```

## Try

At your own risk. Back up the eMMC first.

```sh
scp -r out root@kvm:
ssh -t root@kvm out/install.sh try
```

It asks for a new password (8+ characters), prints the certificate fingerprint and starts from the spare slot. A minute later open `https://kvm/`. "Boot stock system" in the menu, a power cycle, or 15 minutes without a login brings the stock system back.

## Install

`out/install.sh install` makes what you have tried permanent and keeps the stock system in the spare slot. `out/install.sh remove` undoes everything. Details are in [docs](docs/index.md) (Japanese).

## TODO

- [ ] Test a cold start after `install` and the ATX buttons on hardware

## License

GPL-3.0-only. `kernel/` is GPL-2.0 ([text](kernel/LICENSE)), `tf-a/` is BSD-3-Clause ([text](tf-a/LICENSE)).

The drivers, the TF-A port, the encoder control and most hardware facts come from [open-nanokvm-pro](https://github.com/GoogleBot42/open-nanokvm-pro) (Copyright (C) 2026 GoogleBot42), the boot image compressor and two driver fixes from [NanoKVM-OS](https://github.com/dormancygrace/NanoKVM-OS).
