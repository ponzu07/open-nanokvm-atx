---
type: Architecture
title: 全体の作り
description: 部品の役割と、データの流れと、そう作った理由
---

# 全体の作り

| 部品 | 役割 |
|---|---|
| [tf-a](../tf-a) | Trusted Firmware-Aに足す、このSoCの対応 |
| [boot](../boot) | U-Bootの代わりにカーネルを起動する |
| [kernel](../kernel) | Linux 6.18 LTSに足すドライバーと設定 |
| [init](../crates/init) | PID 1。基板の準備、IPアドレスの設定、USBドライブのつなぎ替え、下の3つの見張り |
| [video](../crates/video) | HDMIの取り込みとH.264への圧縮。エンコーダーの制御は[vc8000e](../crates/vc8000e) |
| [audio](../crates/audio) | HDMIの音声の取り込み |
| [server](../crates/server) | HTTPS、ログイン、画面、キーボードとマウス、電源ボタン |
| [setup](../crates/setup) | 導入時に純正のシステムの上で動き、鍵と設定を作る |
| [bootimg](../crates/bootimg) | 起動に使うものを、SPLとbootが読める形にする |

```
HDMI -> /dev/video0 -> video -> /run/video -> server -> WebSocket -> ブラウザー
HDMI -> ALSA --------> audio -> /run/audio -> server -> WebSocket -> ブラウザー
PC   <- /dev/hidg0-2 <----------------------- server <- WebSocket <- ブラウザー
PC   <- USBドライブ <- /dev/nbd0 <----------- server <- WebSocket <- ブラウザーが開いたファイル
```

プログラムの間の取り決めは[common](../crates/common/src/lib.rs)にある。

## 決めたこと

- **すべてをカーネルに埋め込み、RAMだけで動かす。** 電源が突然切れても壊れない。eMMCに書くのは、導入後の最初のログインの記録だけ。
- **ディストリビューション、シェル、SSHを入れない。** 更新し続けるものと攻撃される面を減らす。調査には、画面のログと[再起動後に残るログ](boot.md#残るログ)を使う。更新は純正のシステムから行う。
- **videoをserverから分け、別のユーザーで動かす。** エンコーダーは物理アドレスをそのまま受け取るので、操作できるプログラムはメモリー全体を読み書きできてしまう。ブラウザーから届くデータを扱うserverには触らせない。
- **WebRTCを使わず、H.264をWebSocketで送りWebCodecsで再生する。** サーバーの部品が大きく減る。WebCodecsはHTTPSのページでしか使えない。
- **見る人がいる間だけ取り込む。**
- **送り終わるまで、次のフレームを作らない。** 遅い回線では、枚数とビットレートが下がる代わりに、遅れが溜まらない。何人かで見るときは、いちばん遅い人に合わせる。
- **キーフレームを定期的に送らない。** ほかのフレームの何倍も大きく、送るたびに映像が詰まる。見始めたときと、復号をやり直すときだけ送る。
- **音声は圧縮しない。** 1.5Mbpsで、映像よりずっと小さい。
- **ディスクイメージを本体に置かない。** PCが読みに来た所だけを、ブラウザーがファイルから送る。イメージの大きさに制限がなく、eMMCにも書かない。ページを閉じるとドライブは外れる。
- **USBはfull-speedに固定する。** この基板はhigh-speedだと通信エラーが出ることがある。ドライブは1MB/sほどになる。
- **HDMI分配チップのファームウェアは扱わない。** [別のリポジトリ](https://github.com/ponzu07/nanokvm-pro-lt86102-firmware)で管理し、純正のシステムから書き込む。
