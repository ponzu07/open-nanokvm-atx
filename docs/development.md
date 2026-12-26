---
type: Manual
title: 開発
description: ビルド、検査、模擬基板での試験、カーネルとTF-Aの更新
---

# 開発

## ビルド

podmanだけあればよい。

```sh
./build.sh
```

本体へ送るファイルが`out/`に出る。途中の生成物は`target/`にあり、消せば最初からビルドする。

手元のビルドには署名がないので、`--unsigned`を付けて入れる。更新は`open-nanokvm-atx update --unsigned パッケージ`。

```sh
version=$(cat target/stage/version)
scp out/open-nanokvm-atx "out/open-nanokvm-atx_$version.tar.gz" out/root.tar.xz root@kvm:
ssh root@kvm "./open-nanokvm-atx try --unsigned open-nanokvm-atx_$version.tar.gz root.tar.xz"
```

再起動したら、15分以内にLANからWeb画面にログインする。[常用化の手順](install.md#常用する)に進むまでは、電源を入れ直すと純正に戻る。

部品ごとの手順は`build/`にある。`./build.sh kernel`のように名前を渡すと、その部品だけを作る。同時に動かす数は`JOBS`で変えられる。

リリースに入るものは、リリースの中と同じ並びで`target/stage/`に集まる。リリースの名前は`RELEASE=1.2.3 ./build.sh`のように付ける。指定しなければコミットの日時を使い、未コミットの変更があればビルドを始めた日時を使う。カーネルに埋め込む[init](../crates/init)は、同じ名前のリリースしか起動しない。

Debianのルート(`root`)は、パッケージを集めるので10分ほどかかる。作り直しが要るのは、[root](../root)か[build/root.sh](../build/root.sh)を変えたとき。ただし`root/package/`と`root/links`だけなら要らない。土台のパッケージとして、リリースと一緒に届く。Debianのパッケージの版は、`build/root.sh`にある日時で決まる。

## 検査

```sh
cargo fmt --all --check
cargo clippy --locked --all-targets
cargo clippy --locked -p boot --target aarch64-unknown-none-softfloat
cargo test --locked
python3 tests/firmware/read.py
shellcheck -s sh -e SC1090,SC2034,SC2154 build.sh build/*.sh
shellcheck -x release.sh tests/*.sh tests/*/run.sh tests/admin/scene.sh kernel/test/*/run.sh firmware/spl.sh
shellcheck -x server/make-certificate root/customize.sh root/package/DEBIAN/postinst \
  pikvm/kvmd-nanokvm pikvm/prepare tests/pikvm/vm/hardware tests/usb/init crates/usbdev/scripts/usbdev.sh
find tests/web -type f -exec grep -Il '^#!/bin/sh' {} + | xargs shellcheck
```

ビルド後、変更した箇所に応じて次も試す。

| コマンド | 対象 |
|---|---|
| `tests/firmware/run.sh` | [HDMIチップの組み立てと解像度の通知](firmware.md) |
| `tests/boot/run.sh` | 本体に書くTF-Aとブートローダー |
| `tests/release.sh` | 署名とパッケージ |
| `tests/install/run.sh` | 試用、常用化、更新、復帰、取り外し |
| `kernel/test/drivers/run.sh` | HDMI受信チップと温度センサー |
| `kernel/test/usb/run.sh` | USBのカーネルパッチ |
| `tests/usb/run.sh` | USBの組み合わせと再接続 |
| `tests/ui/run.sh` | 本体の画面とサーバーの通信 |
| `tests/video/run.sh` | 映像と音声の配信 |
| `tests/web/run.sh` | 公式のサーバーとブラウザーでの操作 |
| `tests/admin/run.sh` | NanoKVM Admin |
| `tests/pikvm/run.sh` | [PiKVM](pikvm.md#試験) |

ブートローダーとTF-Aを変えたら、本体の[予備側でも試す](install.md#試す)。

## 手元のPCの中の基板

```sh
tests/board/run.sh
tests/board/run.sh start display
```

引数がなければ全項目を試す。実際に配るDebianとプログラムをQEMUで起動し、設定の引き継ぎ、USRボタン、電源が切れたときの復帰を確かめる。チップのレジスターは[試験用のドライバー](../tests/board/kernel/fakesoc.c)がまねる。映像と音声の中身、USBの通信はそれぞれの試験で確かめる。

## カーネル

- `kernel/tree/`は新しいファイルで、カーネルのソースに重ねて置く。コメントにある`docs/`の文書と`#81`のような番号は、移植元の[open-nanokvm-pro](https://github.com/GoogleBot42/open-nanokvm-pro)のもの。
- `kernel/patches/`は既存のファイルへの変更。
- `kernel/config`は`make allnoconfig`に足す設定。依存関係で消えた設定があると、ビルドが止まる。

6.18系の更新は、`build/kernel.sh`の版と、kernel.orgの`sha256sums.asc`にあるハッシュを書き換える。

## TF-A

`tf-a/plat/`は新しいファイルで、TF-Aのソースに重ねて置く。

TF-Aの更新は、`build/boot.sh`の版とハッシュを書き換える。公式のハッシュはないので、tarballの中身を[公式のGit](https://git.trustedfirmware.org/TF-A/trusted-firmware-a.git)の同じ版のタグと比べてから決める。
