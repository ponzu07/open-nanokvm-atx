---
type: Reference
title: 画面とUSRボタン
description: 本体の小さな画面、USRボタン、PCで動くSipeedのアプリとのやりとり
sources:
  - resource: https://github.com/olikraus/u8g2
  - resource: https://github.com/sipeed/NanoKVM-Pro/releases/tag/v1.0.5
---

# 画面とUSRボタン

`nanokvm-ui`([crates/ui](../crates/ui))が、画面に状態を出し、USRボタンを読む。公式のサーバーには、純正の画面のプログラムと同じ`127.0.0.1:65501`のHTTPで答える。NanoKVMでもPiKVMでも動く。

## 画面

| 表示 | 元 |
|---|---|
| NanoKVM、PiKVM | `/etc/open-nanokvm-atx/server.txt` |
| ETH | `eth0`の`carrier` |
| WIFI | 無線の装置があるときだけ出す |
| HID | USBコントローラーの`state`。PCがスリープしていても、つながっているとみなす |
| HDMI | `/proc/lt6911_info/hdmi_rx_status`。純正と同じく、映像を取り込むチップのつながりで、PCのケーブルの抜き差しは分からない。映像が届いているかはRESで見る |
| E IP、W IP | 有線と無線のIPv4アドレス。複数あれば5秒ごとに替わる |
| RES | 届いている映像の大きさ。`/proc/lt6911_info/`の`width`と`height` |
| TYPE、STREAM、QUALITY | 映像プログラムの`STATUS`。PiKVMのときは、uStreamerの`/state` |

つながっているものは、塗りつぶした枠に抜き文字で出す。分からない値は`--`にする。起動してからまだ誰も映像を見ていなければ、公式のサーバーの初めの設定(H264、EXTRA)を出す。

QUALITYの区切りは次のとおり。H.264の方は、純正のプログラムに値を渡して測ったものと同じ。

| | LOW | MIDDLE | HIGH | EXTRA |
|---|---|---|---|---|
| H.264、H.265(kbit/s) | 3500未満 | 4500未満 | 7500未満 | 7500以上 |
| MJPEG(画質) | 60未満 | 75未満 | 90未満 | 90以上 |

焼き付かないように、ボタンも設定も触らないまま`sleep`秒たつと、パネルの電源を切る。絵が乱れたら、ボタンで消して点け直すと、パネルのリセットからやり直す。

## ボタン

| 押す長さ | 起こること |
|---|---|
| 3秒未満 | 画面を点ける、または消す |
| 3秒から8秒 | 秒読みが出る。離すとやめる |
| 8秒から20秒 | `RESET`と出る。離すと、3秒後に工場出荷時の設定に戻し、再起動する。その3秒の間に押すとやめる |
| 20秒以上 | やめる。挟まって押されたままのボタンで戻さないため |

`nanokvm-ui`はrootで動かない。`/run/nanokvm-ui/reset`を作ると、`nanokvm-reset.path`が`nanokvm-host reset`を始める。戻せないと、このファイルが消えて、画面に`FAILED`と出る。理由は`journalctl -u nanokvm-reset`にある。

## 設定

純正と同じ`/etc/kvm/kvm_ui.toml`を使い、知らない項目は残す。手で変えたら`systemctl restart nanokvm-ui`。

| 項目 | 意味 |
|---|---|
| `[oled] sleep` | 画面が消えるまでの秒数。`0`なら消えない。書いていなければ`3600`(純正は`0`) |
| `[oled] dir` | `true`なら絵を180度回す。初めから`true` |
| `[time] format` | ページの時計。`12h`か`24h` |
| `[strip]` | 帯状のLED。この機種にはなく、覚えるだけ |

## PCのアプリ

SipeedのPC用のアプリ(kvmhostinfo 1.0.0-alpha)は、KVMで使っている間、PC側のカーソルを隠す。暗号はない。次のことは、アプリに入っているPythonのソース(Apache-2.0)を読み、動かして確かめた。

- 約2秒ごとに、本体のUDP 65502番へ報告を送る。中身は、`4b564d10`、`0`、JSONの長さ、JSON(CPUなどの使用率)、JSONのCRC-32で、数はどれも32ビットのビッグエンディアン。
- 100ミリ秒以内に`HB`の2文字が返ると、カーソルを隠す。最後の`HB`から10秒たつと戻す。

誰かが映像を見ている間だけ`HB`を返す。LANの誰でも送れる番号なので、正しい形の報告にだけ答え、使用率は読まずに捨てる。相手に分かるのは、誰かが見ているかどうかだけになる。

## 確かめ方

- 本体の`/usr/lib/nanokvm/nanokvm-ui text`が、今の絵を文字で出す。
- `cargo test -p nanokvm-ui`が、[保存した絵](../crates/ui/pictures)と比べる。違う絵は`target/pictures/`に出るので、正しければ置き換える。
- `tests/ui/run.sh`が、公式のサーバーのコードから`nanokvm-ui`を呼ぶ。
