---
type: Manual
title: 基板上のファームウェア
description: HDMIチップのプログラムを読み出して組み立てる手順と、初段のビルド
sources:
  - resource: https://github.com/ponzu07/NanoKVM-Pro/tree/2e891d6140238944d3d4a6bf5fd48f95106da55b/support/firmware/lt86102
    title: 移植元の8051アセンブラーとエミュレーター
  - resource: https://github.com/onekvm/onekvm-capture-firmware/tree/09759e614671a0c0500eb32d25f5422f711e561d
    title: LT6911UXCの読み出しとCRC
  - resource: https://github.com/sipeed/maix_ax620e_sdk/tree/f56e5b2fd6ef9ac69ac69aa0b099046b7e046259/boot/bl1
    title: SipeedのSPLとDDR初期化
---

# 基板上のファームウェア

通常のビルドと更新では、HDMIチップと初段のプログラムはそのまま残す。以下はPCで別に組み立てて調べる手順。読み出したものと生成したソースは手元に置く。

## HDMI受信チップ(LT6911UXC)

自作版でHDMI入力が有効なときに、PCから実行する。I2Cのレジスターを一時的に切り替えるため、映像が途切れることがある。読み出し中はケーブル、EDID、電源の状態を変えない。

```sh
cargo build --locked -p hdmi-firmware
work=$(mktemp -d)
ssh root@kvm 'python3 -' <firmware/read-lt6911uxc.py >"$work/original.bin"
tool=target/debug/hdmi-firmware
"$tool" source "$work/original.bin" "$work/lt6911uxc.asm"
"$tool" lt6911uxc "$work/lt6911uxc.asm" "$work/receiver.bin"
cmp "$work/original.bin" "$work/receiver.bin"
echo "$work"
```

[読み出し](../firmware/read-lt6911uxc.py)は先頭24KiBを2回読んで照合する。EDIDや機種名は含まない。[ソース生成](../crates/hdmi-firmware/src/receiver.rs)はCRCと版を確かめ、組み立て直して全バイトが一致したときだけ出力する。命令と分岐表の境界が版ごとに違うため、解析した版だけを受け付ける。

関数名は命令とログからの推定。`publish_timing`は入力の総画素数と有効画素数を[ドライバー](../kernel/tree/drivers/misc/lt6911-manage.c)の読むレジスターに移す。R7が0なら消す。

編集するときは、次の`.org`までに収める。呼び出しの直後に定数が続く箇所もある。CRCは組み立て時に計算する。出力先には新しいファイル名を指定する。

## HDMI分配チップ(LT86102)

[分配チップのソース](https://github.com/ponzu07/nanokvm-pro-lt86102-firmware)のディレクトリを`splitter`に指定する。信号がない間も接続を保つ修正を含む版は、純正版から命令4バイトと末尾のCRCが変わっている。

```sh
"$tool" lt86102 "$splitter/lt86102.asm" "$work/splitter.bin"
tests/firmware/run.sh "$work/original.bin" "$splitter"
```

試験は両方を組み立て、分配チップ用の8051エミュレーターで受信チップの解像度の通知と消去を確かめる。実際のHDMI信号は再現しない。

## 初段(SPL)

[SipeedのSDK](https://github.com/sipeed/maix_ax620e_sdk/tree/f56e5b2fd6ef9ac69ac69aa0b099046b7e046259)とPodmanを使う。SDKのディレクトリを渡す。

```sh
firmware/spl.sh /path/to/maix_ax620e_sdk
```

NanoKVM用の設定でDDR初期化とeMMCの読み込みを含む`target/firmware/spl.elf`と`spl.bin`を作る。署名や書き込み用のパッケージ化は行わない。純正との一致と実機での起動は未確認。SPLの区画は1つしかないので、生成物を本体に書き込まない。SoC内蔵ROMは製造時に固定されている。
