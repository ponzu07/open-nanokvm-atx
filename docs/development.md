---
type: Manual
title: 開発
description: ビルド、検査、手元のPCでの動かし方、カーネルの更新
---

# 開発

## ビルド

podmanだけあればよい。

```sh
./build.sh
```

本体へ送るファイルが`out/`に出る。途中の生成物は`target/`にあり、消せば最初からビルドする。

## 検査

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets
cargo test --workspace
```

## サーバーを手元で動かす

画面の変更は、本体がなくても確かめられる。映像と音声は出ない。

```sh
mkdir -p target/root/run target/root/dev
echo 'testtest' | cargo run -p setup -- localhost 02:00:00:00:00:01 127.0.0.1 >target/root/run/settings
ROOT=target/root LISTEN=127.0.0.1:8443 cargo run -p server
```

`https://localhost:8443/`を開く。`target/root/dev/`に`hidg0`(キー)、`hidg1`と`hidg2`(マウスの絶対位置と相対移動)を作っておくと、操作がそこに書かれる。

## カーネル

- `kernel/tree/`は新しいファイルで、カーネルのソースに重ねて置く。コメントにある`docs/`の文書と`#81`のような番号は、移植元の[open-nanokvm-pro](https://github.com/GoogleBot42/open-nanokvm-pro)のもの。
- `kernel/patches/`は既存のファイルへの変更。
- `kernel/config`は`make allnoconfig`に足す設定。依存関係で消えた設定があると、ビルドが止まる。

6.18系の更新は、`build.sh`の版と、kernel.orgの`sha256sums.asc`にあるハッシュを書き換える。
