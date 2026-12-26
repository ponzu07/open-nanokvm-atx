---
type: Manual
title: NanoKVM Admin
description: 何台かのNanoKVMを一覧にして開くページの、使い方と作り
---

# NanoKVM Admin

公式のNanoKVM Adminはソースが公開されていないので、同じ機能のものを作った。公式のもので作った一覧は引き継がない。

## 使い方

1. 公式のページの「Settings」→「Account」→「NanoKVM Admin」で「Install」を押す。押すまでは動かない。
2. `https://本体のアドレス:8999/`を開き、`admin`/`admin`でログインして、自分のパスワードを決める。決めるまではLANの誰でも先に決められるので、すぐに済ませる。
3. 「デバイスを探す」を押すと、同じLANのNanoKVMが一覧に入る。見つけたいNanoKVMでは、mDNSを有効にしておく。別のネットワークのNanoKVMと、名前を変えて無線でつないだNanoKVMは、手で加える。

DHCPなどでIPアドレスが変わったら、もう一度探す。同じ機器かどうかはMACアドレスと名前で見分けるので、備考は残る。「別の機器が応答」と出る行は、そのIPアドレスを今は別の機器が使っている。

「Uninstall」を押すと、一覧とユーザーも消える。

## 誰もログインできないとき

ユーザーを全員消すと、最初のログインに戻る。一覧は残る。

1. `systemctl stop kvmadmin`
2. `/etc/kvmadmin/kvmadmin.json`の`users`の中身を`{}`にする。
3. `systemctl start kvmadmin`

## 作り

- データは`/etc/kvmadmin/kvmadmin.json`だけにある。壊れていたら、起動せずに理由をログに残す。空とみなすと、`admin`/`admin`でログインできてしまう。
- 証明書は公式のページと同じ`/etc/kvm/server.crt`と`server.key`。`/etc/kvm/server.yaml`が`proto: http`なら、こちらもHTTPで動く。証明書か`proto`を変えたら、`systemctl restart kvmadmin`で読み直す。1024ビットのRSAの鍵では起動しない。
- リバースプロキシを通すときは、`Host`を変えずに渡す。変えると、別のサイトからの要求とみなして断る。
- オンラインかどうかは、一覧の相手の80番か443番に、1分ごとにつないで確かめる。何も送らずに切るので、相手の中身を見る踏み台にはならない。
- ログインは、公式のページと同じ31日続く。RAMだけに持つので、起動し直すと終わる。同じ相手が5回続けて間違えると、5分待たせる。
- 専用のユーザー`kvmadmin`で動き、自分のデータのほかは書き換えられない。

## 試験

```sh
tests/admin/run.sh
```

NanoKVMの代わりを並べたコンテナーで、ブラウザーから一通り使う。画面の写真が`target/shots/`に残る。
