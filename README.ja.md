# open-nanokvm-atx

[English](README.md)

Sipeed NanoKVM-Pro **ATX**(PCIeブラケット型)の非公式ファームウェア。ソースからビルドする。

中身はTrusted Firmware-A、1KBのブートローダー、Linux 6.18、4つの小さなRustのプログラムで、RAMだけで動く。シェル、SSH、クラウドの機能はない。

**実機1台で、640x480から2560x1440までのHDMIの入力、音声、キーボード、マウス、USBドライブ、映像の配信、`try`と`install`、純正への自動復帰を確かめた。`install`したあとの電源投入からの起動と、PCの電源ボタンは、実機ではまだ確かめていない。**

- H.264の映像とHDMIの音声をブラウザーで再生(見ている間だけ取り込む)
- キーボードとマウス(絶対位置と相対移動)。画面のキーボードはUSとJIS。スマホの文字入力にも対応
- 手元のISOやディスクイメージを、アップロードせずに読み取り専用のUSBドライブとして見せる
- 電源ボタン、リセットボタン、ランプ

純正のまま使うのは、SoCの最初のローダー(SPL)と、HDMI受信チップの中のファームウェアだけ。Wi-Fiには対応しない。

## ビルド

```sh
./build.sh    # podmanが必要。out/に出る
```

## 導入

自己責任で。先にeMMCのバックアップを取る。予備の起動区画で試し、問題がなければ常用できる。どちらもいつでも純正に戻せる。手順は[導入](docs/install.md)へ。

## TODO

- [ ] 実機での、`install`したあとの電源投入からの起動と、電源ボタンの確認

## ライセンス

GPL-3.0-only。`kernel/`はGPL-2.0([全文](kernel/LICENSE))、`tf-a/`はBSD-3-Clause([全文](tf-a/LICENSE))。

ドライバー、TF-Aの移植、エンコーダーの制御、ハードウェアの情報の多くは[open-nanokvm-pro](https://github.com/GoogleBot42/open-nanokvm-pro)(Copyright (C) 2026 GoogleBot42)、起動イメージの圧縮とドライバーの修正2件は[NanoKVM-OS](https://github.com/dormancygrace/NanoKVM-OS)から。
