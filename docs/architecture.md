---
type: Architecture
title: 全体の作り
description: 部品の役割と、データの流れと、そう作った理由
---

# 全体の作り

## 起動と更新

[TF-A](../tf-a)に組み込んだ[ブートローダー](../boot)が[カーネル](../kernel)を起動する。[init](../crates/init)がeMMC上の[Debian](system.md)に移り、カーネルと同じ版のプログラムをsystemdで起動する。純正のシステムは`/stock`に読み取り専用で残す。

[導入プログラム](../crates/open-nanokvm-atx)とブートローダーは、[同じ形式](../crates/layout)で起動した版とログインの有無を記録する。更新後にログインできなければ、次は前の版で起動する。[起動の仕組み](boot.md)

## 映像と操作

[公式のサーバーとページ](server.md)を使う。公式のサーバーは[libkvm](../crates/kvm)を通して映像と音声を受け取る。[PiKVM](pikvm.md)に切り替えると、同じ映像をuStreamerが受け取る。

```
HDMI -> /dev/video0 -> nanokvm-video -> /run/kvm/video.sock -> libkvm -> サーバー -> ブラウザー
HDMI -> ALSA -----------------------------------------------> libkvm
PC   <- /dev/hidg0-2 <-------------------------------------- サーバー <- ブラウザー
```

[映像の取り込みと圧縮](video.md)は専用のユーザーで動かす。回路が止まったときは、このプログラムだけを再起動できる。

| 機能 | 実装 |
|---|---|
| [キーボード、マウス、仮想ディスク、マイク、USBネットワーク](usb.md) | [usbdev](../crates/usbdev) |
| [OLEDとUSRボタン](display.md) | [nanokvm-ui](../crates/ui) |
| [設定の引き継ぎ、ネットワーク、初期化](system.md) | [nanokvm-host](../crates/host) |
| [複数台の管理](admin.md) | [NanoKVM Admin](../crates/kvmadmin) |
| AIアシスタント | [公式のアシスタント](../support/assistant) |
