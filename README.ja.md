# open-nanokvm-atx

[English](README.md)

Sipeed NanoKVM-Pro **ATX**(PCIeブラケット型)の非公式ファームウェア。U-Bootより上は、すべてソースからビルドする。

中身はLinux 6.18と3つの小さなRustのプログラム。予備の起動区画から1回だけ起動してRAMで動くので、再起動すれば純正のシステムに戻る。シェル、SSH、クラウドの機能はない。

**実機1台で、起動、640x480から2560x1440までのHDMIの入力、キーボードとマウス、映像の配信を確かめた。電源ボタンは、実機ではまだ確かめていない。**

- H.264の映像をブラウザーで表示(見ている間だけ取り込む)
- キーボードとマウス。画面のキーボードはUSとJIS。スマホの文字入力にも対応
- 電源ボタン、リセットボタン、ランプ

## ビルド

```sh
./build.sh    # podmanが必要。out/に出る
```

## 試す

自己責任で。先にeMMCのバックアップを取る。手順は[導入](docs/install.md)へ。

## TODO

- [ ] 実機での電源ボタンの確認
- [ ] 常用できる導入方法
- [ ] マウスの相対移動
- [ ] 仮想メディア
- [ ] 音声

## ライセンス

GPL-3.0-only。`kernel/`はGPL-2.0([全文](kernel/LICENSE))。

ドライバー、エンコーダーの制御、ハードウェアの情報の多くは[open-nanokvm-pro](https://github.com/GoogleBot42/open-nanokvm-pro)(Copyright (C) 2026 GoogleBot42)、起動イメージの圧縮とドライバーの修正2件は[NanoKVM-OS](https://github.com/dormancygrace/NanoKVM-OS)から。
