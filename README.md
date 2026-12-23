# open-nanokvm-atx

[日本語](README.ja.md)

Unofficial firmware for the Sipeed NanoKVM-Pro **ATX** (the PCIe bracket model). Everything above U-Boot is built from source.

It is Linux 6.18 and three small Rust programs. It boots once from the spare slot and runs from RAM, so a reboot brings the stock system back. There is no shell, SSH or cloud service.

**Tested on one device: booting, keyboard and mouse, video encoding and streaming. HDMI capture and the ATX buttons are not tested on hardware yet.**

- H.264 video in the browser, only while someone is watching
- Keyboard and mouse, with US and JIS on-screen keyboards and text input from phones
- Power button, reset button and status LEDs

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

It asks for a new password (8+ characters), prints the certificate fingerprint and reboots. A minute later open `https://kvm/`. Without a login it returns to the stock system after 15 minutes.

`out/install.sh remove` restores the spare slot. Details are in [docs](docs/index.md) (Japanese).

## TODO

- [ ] Test HDMI capture and the ATX buttons on hardware
- [ ] Permanent installation
- [ ] Relative mouse mode
- [ ] Virtual media
- [ ] Audio

## License

GPL-3.0-only. `kernel/` is GPL-2.0 ([text](kernel/LICENSE)).

The drivers, the encoder control and most hardware facts come from [open-nanokvm-pro](https://github.com/GoogleBot42/open-nanokvm-pro) (Copyright (C) 2026 GoogleBot42), the boot image compressor and two driver fixes from [NanoKVM-OS](https://github.com/dormancygrace/NanoKVM-OS).
