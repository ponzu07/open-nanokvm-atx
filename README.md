# open-nanokvm-atx

[日本語](README.ja.md)

Unofficial firmware for the Sipeed NanoKVM-Pro **ATX** (the PCIe bracket model). Everything above U-Boot is built from source.

It is Linux 6.18 and four small Rust programs. It boots once from the spare slot and runs from RAM, so a reboot brings the stock system back. There is no shell, SSH or cloud service.

**Tested on one device: booting, HDMI input from 640x480 to 2560x1440, audio, keyboard, mouse, USB drive, streaming. The ATX buttons are not tested on hardware yet.**

- H.264 video and HDMI audio in the browser, only while someone is watching
- Keyboard and mouse (absolute or relative), US and JIS on-screen keyboards, text input from phones
- ISO and disk images on your computer as a read-only USB drive, without uploading them first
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

- [ ] Test the ATX buttons on hardware
- [ ] Permanent installation

## License

GPL-3.0-only. `kernel/` is GPL-2.0 ([text](kernel/LICENSE)).

The drivers, the encoder control and most hardware facts come from [open-nanokvm-pro](https://github.com/GoogleBot42/open-nanokvm-pro) (Copyright (C) 2026 GoogleBot42), the boot image compressor and two driver fixes from [NanoKVM-OS](https://github.com/dormancygrace/NanoKVM-OS).
