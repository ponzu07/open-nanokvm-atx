---
type: Manual
title: 本体のDebian
description: 置き場所、純正のシステムと分け合うもの、パッケージの更新、アドレスと時計、ログ、工場出荷時の設定への戻し方
sources:
  - resource: https://www.debian.org/releases/trixie/
  - resource: https://wiki.debian.org/LTS
---

# 本体のDebian

サーバーは、Debian 13の上で動く。rootで入って普通のDebianとして使える。入れたものと変えた設定は、ファームウェアを更新しても残る。

## 置き場所

| 場所 | 中身 |
|---|---|
| `/stock` | 純正のルート。読み取り専用で、setuidは効かない |
| `/run/open-nanokvm-atx/release` | 起動したリリース。`/kvmapp`、`/kvmcomm`、`/usr/lib/nanokvm`、`/usr/local/lib/systemd`は、ここへのリンク |
| `/etc/open-nanokvm-atx` | このファームウェアだけの設定 |

純正からは、このルートが`/open-nanokvm-atx/root`に見える。Debianが起動しないときは、純正で次を動かすと、中に入って直せる。aptも使える。

```sh
cd /open-nanokvm-atx/root
mount --rbind /dev dev
mount --rbind /run run
mount -t proc proc proc
chroot .
```

終わったら、マウントしたものは外さずに再起動する。外すと、純正の`/dev/pts`などまで外れる。

## 純正のシステムと分け合うもの

どちらで変えても、もう一方に届く。

| もの | 届き方 |
|---|---|
| `/etc/kvm`(公式のサーバーの設定)、`/root`、`/data`、`/boot`、Tailscaleの鍵 | 同じ場所を見ている |
| rootのパスワード、ホスト名、時間帯 | 変えるとすぐ純正に写り、起動のときに純正から写る |
| SSHのホスト鍵 | 純正のものを読む |

ほかは別々になる。SSH、mDNS、Tailscale、省電力の入り切りと、Tailscaleのプログラムは、導入のときに一度だけ純正から写す。

## パッケージ

```sh
apt update
apt full-upgrade
```

- 自動では更新しない。セキュリティの更新は2028年8月9日まで、そのあとはLTSとして2030年6月30日まで出る。
- カーネルと、このリポジトリのプログラムは、[リリース](install.md#使う)と一緒に更新される。
- 公式の`nanokvm`、`kvmcomm`、`pikvm`は、同じ場所を使うので入らない。`open-nanokvm-atx`は、消すと起動しなくなるので、aptが断る。
- `man`の説明書と翻訳は、大きいので入れない。要るなら`/etc/dpkg/dpkg.cfg.d/99mmdebstrap`を消してから、そのパッケージを入れ直す。
- `pip`は`/usr/local`に入れるので、Debianや純正にあるものより新しい版も入る。それを使うのは、端末かページから、`python`か`python3`で動かしたとき。`/usr/bin/python3`と書いたスクリプト、cronから動かしたもの、Debianのプログラムは、Debianにあるモジュールなら、その版のまま動く。
- 純正に入っているPythonのモジュールも、Debianにないものは使える。

## アドレスと時計

- `/boot/eth.nodhcp`に`192.168.0.10/24 192.168.0.1`のように1行に1つ書くと、LANで空いている最初のものを使う。どれも使えなければDHCPで受け取り、30秒たっても受け取れない間は`192.168.90.1/22`でも開ける。ファイルがなければDHCPだけを使う。
- 時計に電池がないので、起動してからネットワークで合うまでは遅れている。`chronyc sources`で、合わせている相手が分かる。

## ログ

```sh
journalctl -b -u nanokvm    # サーバーの、起動してからのログ。-b -1なら1つ前の起動
journalctl -f               # 出たものから順に
systemctl --failed          # 動いていないユニット
```

- eMMCに200MBまで残る。書くのは30秒ごとなので、電源を急に切ると、最後の30秒はない。
- カーネルが落ちたときと、起動できずに戻ったときの理由は、`open-nanokvm-atx log`で見る。
- 純正が動いているときは、`chroot /open-nanokvm-atx/root journalctl`で読む。

## 工場出荷時の設定に戻す

[USRボタン](display.md#ボタン)を8秒押して離すか、次を動かす。終わると再起動する。

```sh
systemctl start nanokvm-reset
```

`/usr/lib/nanokvm/nanokvm-host reset --dry-run`なら、何も変えずに、することだけを並べる。

| もの | 戻ったあと |
|---|---|
| ページのログイン | `admin`/`admin` |
| rootのパスワード | `sipeed`。**SSHは切れる**ので、使うならパスワードを変えてから、ページの設定で入れる |
| `/etc/kvm`のページの設定、スクリプト、証明書 | 消える。証明書は作り直すので、ブラウザーがもう一度警告する |
| PiKVMのモードと、その設定 | NanoKVMのモードに戻る |
| Tailscale、NanoKVM Admin、`/userapp`のアプリ | プログラムもデータも消える |
| 固定のアドレス、USBの設定 | DHCPになり、USBのネットワークだけが有効になる |
| ホスト名、時間帯、EDID | `kvm-`とMACアドレスの終わりの4桁、Asia/Shanghai、2560x1440の60Hz |
| `/etc/open-nanokvm-atx`の更新の設定 | 消える。入手先とプレビューの選択に加え、自分で足した署名の鍵も消える |

純正のシステムでも同じように戻る。純正で戻したときとのおもな違いは、SSHが切れること、NanoKVMのモードになること、再起動すること。

戻せないものがあると、残りを戻したところで、再起動せずに失敗する。理由は`journalctl -u nanokvm-reset`にある。

`/data`のイメージ、`/root`のファイルとSSHの鍵、aptやpipで入れたもの、ログは残る。人に譲るときは、別に消す。
