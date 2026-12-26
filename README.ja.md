# open-nanokvm-atx

[English](README.md)

Sipeed NanoKVM-Pro ATX(PCIeブラケット型)用の非公式ファームウェア。対象はHDMI受信チップがLT6911UXCの基板。

- 公式版1.2.16のWeb画面とサーバー。JIS配列、スマホからの文字入力、端末、仮想ディスクに対応
- HDMI映像と音声、USB、本体のOLED、起動と更新はRustで実装
- Linux 6.18とDebian 13。SSH、PiKVM、NanoKVM Adminを利用可能

[HDMIチップと初段のプログラム](docs/firmware.md)は別に組み立てられる。通常の更新では書き換えない。この機種にWi-Fiはない。

## ビルドと導入

```sh
./build.sh
```

Podmanが必要。先にeMMCの控えを取り、[導入の前提](docs/install.md#要るもの)を確認する。手元で作った`out/`は[開発](docs/development.md#ビルド)の手順で予備側から試す。常用化の書き込み中に電源を切ると起動できなくなる。

[文書一覧](docs/index.md)

## ライセンス

GPL-3.0-only。`kernel/`はGPL-2.0([全文](kernel/LICENSE))、`tf-a/`はBSD-3-Clause([全文](tf-a/LICENSE))。`root.tar.xz`に入れたDebianのパッケージは、変更していない。ライセンスはパッケージごとに`/usr/share/doc/*/copyright`にあり、ソースは[snapshot.debian.org](https://snapshot.debian.org/)の、[build/root.sh](build/root.sh)にある日時のもの。

ドライバー、TF-Aの移植、エンコーダーの制御、ハードウェアの情報の多くは[open-nanokvm-pro](https://github.com/GoogleBot42/open-nanokvm-pro)(Copyright (C) 2026 GoogleBot42)、JPEGの設定とH.265のヘッダーの一部は[onekvm-video-ax630c](https://github.com/onekvm/onekvm-video-ax630c)(MIT、[全文](crates/vc8000e/LICENSE-MIT))、起動イメージの圧縮とドライバーの修正2件は[NanoKVM-OS](https://github.com/dormancygrace/NanoKVM-OS)から。

サーバー、Web画面、AIアシスタントは[Sipeed NanoKVM-Pro](docs/server.md)を元にしている。
