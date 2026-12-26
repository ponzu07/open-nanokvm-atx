# open-nanokvm-atx

[日本語](README.ja.md)

Unofficial firmware for the Sipeed NanoKVM-Pro ATX (PCIe bracket) with an LT6911UXC HDMI receiver.

- NanoKVM-Pro 1.2.16 web UI and server with JIS layout, phone text input, terminals and virtual media
- Rust implementations of video, audio, USB, OLED controls, boot and updates
- Linux 6.18 and Debian 13 with SSH, PiKVM and NanoKVM Admin

[Build the HDMI firmware and first-stage loader](docs/firmware.md) separately for inspection. Updating the KVM leaves them in place. This model has no Wi-Fi.

## Build and try

```sh
./build.sh
```

Requires Podman. Back up the eMMC and check the [prerequisites](docs/install.md#要るもの) first. Follow the [local build instructions](docs/development.md#ビルド) to try the files in `out/` on the spare slot. Power loss during permanent installation can leave the device unable to boot.

[Documentation](docs/index.md) (Japanese)

## License

GPL-3.0-only. `kernel/` is GPL-2.0 ([text](kernel/LICENSE)), `tf-a/` is BSD-3-Clause ([text](tf-a/LICENSE)). The Debian packages in `root.tar.xz` are unmodified, each under its own licence (`/usr/share/doc/*/copyright`). Their sources are at [snapshot.debian.org](https://snapshot.debian.org/), as of the date in [build/root.sh](build/root.sh).

The drivers, the TF-A port, the encoder control and most hardware facts come from [open-nanokvm-pro](https://github.com/GoogleBot42/open-nanokvm-pro) (Copyright (C) 2026 GoogleBot42), the JPEG settings and part of the H.265 headers from [onekvm-video-ax630c](https://github.com/onekvm/onekvm-video-ax630c) (MIT, [text](crates/vc8000e/LICENSE-MIT)), the boot image compressor and two driver fixes from [NanoKVM-OS](https://github.com/dormancygrace/NanoKVM-OS).

The server, web UI and AI assistant are based on [Sipeed NanoKVM-Pro](docs/server.md).
