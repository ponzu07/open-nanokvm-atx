---
type: Reference
title: 基板
description: HDMIの通り道、EDIDと機種名の保存場所と戻し方、GPIO、温度
sources:
  - resource: https://github.com/sipeed/maix_ax620e_sdk_kernel
  - resource: https://github.com/sipeed/NanoKVM-Pro
  - resource: https://github.com/GoogleBot42/open-nanokvm-pro
---

# 基板

## HDMI

[受信チップと分配チップのプログラムを組み立てる](firmware.md)

```
PC -> 分配チップ(LT86102UXE) -> モニター
                             -> 受信チップ(LT6911UXC) -> 映像(MIPI CSI-2)と音声(I2S) -> SoC
```

- **分配チップ**は、自分のファームウェアで動く。本体からは電源だけを切り替える。PCには、モニターのEDID(映せる形の一覧)を、受信チップのEDIDで狭めて見せる。モニターがなければ、受信チップのEDIDをそのまま見せる。
- **受信チップ**の電源、EDID、入力の形は、[ドライバー](../kernel/tree/drivers/misc/lt6911-manage.c)が扱う。入力の変化は、カーネルのログに`input: 2560x1440 at 60 Hz`のような1行で残る。変化が続くときは間を省き、落ち着いた形を残す。

モニターが映せない形は、画面でどのEDIDを選んでもPCからは選べない。画面の「HDMI Passthrough」を切ると、使えるはず(実機では未確認)。その間、モニターは映らない。

低消費電力の間は、受信チップの電源を切る。その間に電源を入れたPCにはモニターだけが見え、誰かが画面を開くと、選んであるEDIDに切り替わるはず(実機では未確認)。

### /proc/lt6911_info

名前と値は純正に合わせてある。誰も読まない`chip_id`、`hdcp`、`asr`はない。書けるのはrootだけ。`status`と`power`は、映像のプログラムにも書かせる。

| ファイル | 内容 | 書くと |
|---|---|---|
| `width` `height` `fps` | 入力の形。映像がなければ0 | - |
| `status` | `new res`は変わった直後、`stable`は取り込み中、`disappear`は映像なし、`unknown`は確かめている途中 | 取り込む側が`ok`と書くと、`new res`が`stable`になる。`width`と`height`は、そのあとに読む |
| `power` | 受信チップの電源 | `on`、`off` |
| `hdmi_power` | 分配チップの電源 | `on`、`off`。切るとモニターも消える |
| `loopout_power` | モニターへの出力 | `on`、`off` |
| `hdmi_rx_status` `hdmi_tx_status` | 受信チップの側と、モニターの側の接続。`access`か`extract` | - |
| `edid` `edid_snapshot` | 受信チップのEDID、256バイト。純正と違い、`edid`を読んでも映像は途切れない | `edid`に書くと、保存して受信チップを再起動する。PCからは抜き差しされたように見え、モニターも数秒消える |
| `version` | 機種名と番号。例:`NanoKVM_Pro (ATX-B) ...` | 失われたときだけ書ける |

### EDIDと機種名の保存場所

どちらも、受信チップのフラッシュメモリーの同じ消去の単位にある(`0x018000`から256バイトと、`0x018100`から32バイト)。EDIDを変えるには、機種名も一度消して書き直すしかない。

- ドライバーは、書いたものを読み直して確かめ、違えば3回まで書き直す。3回とも駄目なら、前の内容に戻してエラーを返す。
- 書いている約0.5秒の間に本体の電源が切れると、両方が失われることがある。画面が出なくなるか、画面から機種ごとの機能が消えたら、次のように戻す。

```sh
cat /stock/open-nanokvm-atx/board >/proc/lt6911_info/version
cat /kvmcomm/edid/nanokvm-pro-2560x1440-60.bin >/proc/lt6911_info/edid
```

機種名の控え(`board`)は、導入のときに取ってある。なければ、`NanoKVM_Pro (ATX-X) NxaL00000`でもよい。画面が見るのは`(ATX-`があるかどうかで、残りは番号として表示するだけ。

### EDIDの種類

画面で選べる5つは、[presets.py](../edid/presets.py)がビルドのときに作る。名前と、PCが最初に選ぶ形は公式と同じ。初期化すると2560x1440の60Hzになる。音は48kHzのステレオだけにしてある。

4Kの2つを選ぶと、速いモニターをつないだPCは、本体が取り込めない2560x1440の120Hzや144Hzも選べる。公式も同じ。ほかの3つでは選べない。

自分で作ったEDIDは256バイトで、先頭の8バイトと、2つのブロックの検査値が正しいものだけを受け付ける。

## GPIO

| 名前 | 線 | 意味 |
|---|---|---|
| `atx-power` `atx-reset` | gpio0の7、gpio1の3 | 1の間、PCのボタンを押す |
| `atx-power-led` `atx-hdd-led` | gpio2の11、gpio2の10 | PCのLEDが点いている間は0 |
| `usr-button` | gpio3の2 | 押している間は0 |
| `oled-reset` | gpio2の12 | 0の間、OLEDを止める |
| `boot-a` `boot-b` `boot-a-ok` `boot-b-ok` | `0x02390024`のビット2、3、4、5 | [起動する側](boot.md#起動する側の決まり) |
| `trial` | `0x02390024`のビット28 | 1なら、次の起動で一度だけ、ふだんと違うほうのリリースを使う |

次の線はドライバーが使う。残りの線は、プログラムから触れないようにしてある。

| 線 | 意味 |
|---|---|
| gpio0の5、6 | 1で受信チップ、分配チップの電源が入る |
| gpio0の21、gpio2の17 | 0でモニターへ出力する |
| gpio0の23 | 橙色のLED。動いている間は、心拍のように光る |
| gpio1の28 | 受信チップの割り込み |
| gpio2の18、19 | つながっていれば0。受信チップの側と、モニターの側 |

ほかに、OLEDが`/dev/i2c-7`、シリアル2つが`/dev/ttyS1`と`/dev/ttyS2`にある。シリアルの端子は、ケースの中のはんだ付けする所にある。

## 温度

`/sys/class/thermal/thermal_zone0/temp`で読める(1000分の1度)。ふだんは60度台。

- 110度が2秒続くと、カーネルが再起動する。この基板は自分の電源を切れない。
- 120度になると、センサーがSoCを直接リセットするように設定してある。

どちらも、実機で熱くして試してはいない。
