---
type: Reference
title: USB
description: PCに見せる機器とそれを決めるファイル、断られたときに外す順、USB越しのネットワーク、仮想ディスク、つなぎ直し
sources:
  - resource: https://github.com/sipeed/NanoKVM-Go
---

# USB

PCには、1本のケーブルで、いくつもの機能を持つ1台の機器に見える。[usbdev](../crates/usbdev)がそれを組み立てて終わり、残るのは見張りだけ。番号、名前、並びは純正と同じなので、システムを入れ替えても、PCには同じ機器に見える。

公式のサーバーは、純正と同じ場所にある`/kvmapp/scripts/usbdev.sh`と`/kvmcomm/scripts/mount_emmc.py`からusbdevを呼ぶ。

## 見せるもの

`/boot`にファイルがあれば見せる。中身は要らない。ページのスイッチは、これを作ったり消したりしている。手で変えたときは、`systemctl restart usbdev`で反映する。変えるたびに、PCからは、ケーブルを1秒抜いて挿し直したように見える。

| `/boot`のファイル | 見せるもの |
|---|---|
| (いつも) | キーボード、相対位置のマウス、絶対位置のマウス |
| `usb.ncm` | ネットワーク |
| `usb.rndis` | ネットワーク(NCMのドライバーがない、古いWindows用) |
| `usb.uac2` | マイク |
| `usb.disk1.emmc` | 仮想ディスク |
| `usb.disk0` | ページで選んだイメージ。ある間、仮想ディスクは引っ込む |
| `usb.disk0.ro` | `usb.disk0`を、最初から書き込み禁止にする |
| `usb.acm` | シリアルポート。本体の側は`/dev/ttyGS0` |

名前などは、次のファイルの中身で変えられる。使えない値なら元の値にする。

- 機器: `usb.vid`、`usb.pid`、`usb.bcddevice`、`usb.serialnumber`、`usb.manufacturer`、`usb.product`
- ドライブとマイク: `disk.inquiry_string`、`disk.inquiry_string_cdrom`、`uac2.function_name`

## 速さ

Full Speed(12Mbps)でつなぐ。この基板は、High Speedだと通信エラーが出ることがある。ドライブは1MB/sほどになる。`/etc/kvm/usb-highspeed`を作って`systemctl restart usbdev`を実行すると、High Speedになる。

## 断られたとき

USBコントローラーには送信用のエンドポイントが7つしかなく、多すぎる組み合わせはカーネルが断る。そのときは、次の順に、つながるまで外す。

1. シリアルポート
2. RNDIS
3. マイク
4. NCM
5. 仮想ディスク、イメージ

ページで選べるものは、全部入れてもちょうど7つなので外れない。キーボードとマウスは外さない。外したものは`journalctl -t usbdev`に残り、usbdevは終了コード3で終わる。

## ネットワーク

本体のMACアドレスとIPアドレスは、`/device_key`から純正と同じ計算で決まる。PCはDHCPでアドレスをもらう。次の`ncm.`を`rndis.`にすると、RNDISの設定になる。

| `/boot`のファイル | 中身 |
|---|---|
| `ncm.ipv4` | 本体のアドレス。例: `10.10.10.1/24` |
| `ncm.dns` | PCに教えるDNSサーバー |
| `ncm.forward` | PCに使わせる、本体のインターフェース。例: `eth0` |
| `ncm.dhcp` | 中身は要らない。本体がPCからアドレスをもらい、上の3つは使わない |
| `ncm.host_mac`、`ncm.dev_mac` | PCの側と、本体の側のMACアドレス |

`ncm.forward`があるときだけ、PCにルーターを教え、そのインターフェースへの通信を本体のアドレスに変えて通す。ほかのネットワークとの間は、本体がVPNなどのために転送していても、どちらの向きにも通さない。

## 仮想ディスク

ページで最初に使うときに、空きから5GiBを引いた大きさのexFATのイメージを作る。空きが10GiBに満たないときと、`/data`の下にNASなどがマウントされているときは、作らない。それまで`/data`にあったファイルは、イメージができてから消す。

イメージは純正と同じファイルで、本体では`/data`にマウントし、PCにはドライブとして見せる。PCが書いたものは、ページの更新のボタンを押すか、PCから外すまで、本体に見えない。そのときに`/data`の中を開いているプログラムや端末があると、読み直せない。両方から書くと壊れるので、PCに見せている間は、ページからイメージを送らない。

やめるときは、ページで切ってから`/kvmcomm/scripts/mount_emmc.py remove`を実行する。中のファイルも消える。

## つなぎ直し

PCが画面を出しているのに、90秒たってもUSBを使い始めないときは、つなぎ直す。PCが応えなければ、3回でやめる。記録は`journalctl -u usbdev-guard`に残る。

PiKVMのときは仮想ディスクだけを用意し、USBの機器はPiKVMが組み立てる。
