---
type: Manual
title: PiKVMのモード
description: NanoKVMのページの代わりにPiKVMを動かすモードの、入り方、安全のためにしていること、IPMIのパスワードの決め方、自分の設定、中身と試験
sources:
  - resource: https://github.com/pikvm/kvmd
  - resource: https://github.com/pikvm/ustreamer
---

# PiKVMのモード

NanoKVMのページの設定で「PiKVMに切り替え」を選ぶと、本体が再起動し、同じアドレスで[PiKVM](https://pikvm.org)のページが開く。戻すには、KVMの画面の`Options`メニューから`Switch to NanoKVM`を選び、再起動したら同じアドレスを開き直す。選んだモードは純正のシステムとは別に覚えるので、純正に戻しても変わらない。

ページが開けないときは、SSHで入って戻せる。

```sh
echo nanokvm > /etc/open-nanokvm-atx/server.txt && reboot
```

## 入り方

ページもVNCも、NanoKVMのページと同じ名前とパスワードで入る。

- 利用者を足すには`kvmd-htpasswd add 名前`、消すには`kvmd-htpasswd del 名前`。足した人も、rootの端末を含めて、同じことが何でもできる。NanoKVMのアカウントと同じ名前で足すと、PiKVMのモードではそのパスワードに替わる。
- 2段階認証を入れるには`kvmd-totp init`、やめるには`kvmd-totp del`。VNCでは、パスワードのすぐ後ろに6桁の数字を続ける。

## 知らないと迷うところ

- `Drive`メニューの種類をCDからFlashに替えたときは、つないだあとで`Options`メニューの`Mass Storage Drive`を切り、入れ直す。PCは、USBをつないだときの種類を使い続ける。逆も同じ。
- SSHや端末で`/data`に置いたイメージは、PCからは読むだけになる。書き込ませるには、`chmod g+w`とする。
- マイクは、`Options`メニューの`Microphone`を入れてから`System`メニューの`Multimedia`を入れ直すと、`System`メニューに出る。

## 安全のためにしていること

- ログインするまで使えるのは、ログインの画面だけ。APIも、映像も、端末も、本体の中からの接続も断る。Redfishは、規格どおり、版の番号と入口の場所だけを誰にでも答える。
- 間違ったパスワードには2秒待って答える。同じ相手からのパスワードは1つずつ確かめるので、並べて試しても速くならない。
- 初期パスワードはない。NanoKVMのページでパスワードを決めるまで、PiKVMには切り替えられない。
- 動き続けるサービスは、どれもrootではない別々の利用者で動く。証明書の秘密鍵とパスワードのファイルは、要るサービスだけが受け取る。rootで動かせるのは、`Options`メニューの操作と、ページの端末だけ。
- VNCは、TLSで暗号化した入り方だけを受け付ける。IPMIは、はじめは使えない。

## IPMI

IPMIは、名前を知っている人なら誰にでもパスワードのハッシュを渡す仕組みなので、総当たりに弱い。使うなら、ほかで使っていないパスワードをできるだけ長くして、インターネットには出さない。IPMIで使えるのは20文字まで。

PiKVMのモードで、`名前:パスワード`の行を足し、有効にする。

```sh
echo 'admin:ほかで使っていないパスワード' >> /etc/kvmd/ipmipasswd
systemctl enable --now kvmd-ipmi
```

```sh
ipmitool -C 3 -I lanplus -H KVMのアドレス -U admin -P パスワード power status
```

やめるには`systemctl disable --now kvmd-ipmi`とする。

## 純正のPiKVMとの違い

| 違い | 理由 |
|---|---|
| 名前とパスワードはNanoKVMのページのもの。純正のPiKVMの設定は引き継がない | 初期パスワードを残さない |
| IPMIは、パスワードを決めて有効にするまで動かない | 同じ |
| VNCの、暗号化しない入り方(VeNCryptのPlain)はない | パスワードがそのままLANを流れる。TLSを使えないアプリには、`override.yaml`で`vnc/server/tls/ciphers`を`""`にすると、暗号化しない入り方だけになる |
| nginxの設定は変えられない | 書き間違えると、ログインなしで使えるようになる |
| `Options`メニューの項目は、ボタンとランプではなく、1つのスイッチ | 今の状態と操作が、1か所で分かる |
| `Drive`メニューに`Bind remote image`を出さない | 純正にもボタンはあるが、受け持つプログラムがなく、押しても失敗する |
| イメージを置く空きが足りなければ、始める前に断る | 途中まで送ってから失敗するのを防ぐ |
| USBはFull Speedでつなぐ。ドライブは1MB/sほどになる | [通信エラーが出ることがある](usb.md#速さ)。`/etc/kvm/usb-highspeed`を作って再起動すると、High Speedになる |

## 自分の設定

[PiKVMの説明書](https://docs.pikvm.org/)のとおり、`/etc/kvmd/override.yaml`に書いて再起動する。`kvmd`の節だけなら、`systemctl restart kvmd`で足りる。元の値は[main.yaml](../pikvm/main.yaml)にある。説明書にある`rw`と`ro`は要らない。

1か所でも書き間違えると、書いた設定をすべて無視して、元の値で動く。どこを間違えたかは、`kvmd -m`とログに出る。

Wake-on-LANのボタンは、PCのMACアドレスを書くまで何も起こさない。

```yaml
kvmd:
    wol:
        mac: 02:00:00:00:00:01
```

`/etc/kvmd`を消して再起動すると、PiKVMの設定だけが初期の状態に戻る。

## 中身

[build/pikvm.sh](../build/pikvm.sh)が、kvmd、ustreamer、janus、ttydを公式のソースから作る。変えたところは[pikvm/patches](../pikvm/patches)にあり、理由は各ファイルの先頭に書いてある。

- 映像は、映像プログラムが圧縮したものをustreamerが受け取り、PiKVMのほかのプログラムに配る。ustreamerは、取り込みも圧縮もしない。
- ATXの4本の線は別々のチップにあるので、`pikvm.service`が1つの仮想のチップにまとめて、kvmdに渡す。
- `Options`メニューの、USBのほかのスイッチは、[kvmd-nanokvm](../pikvm/kvmd-nanokvm)を呼ぶ。

kvmdの版を上げるときは、`build/pikvm.sh`の版とハッシュを書き換え、当たらなくなったパッチを直し、試験を通す。

## 試験

```sh
tests/pikvm/run.sh            # 全部
tests/pikvm/run.sh video      # 1つだけ
```

エミュレーターの中で、本体に入れるのと同じarm64のプログラムを動かし、ブラウザーからログイン、映像、音、キーボード、ドライブなどを使う。はじめての起動の途中や、イメージを送っている途中で、電源も抜く。USBでつないだPCの役は、同じカーネルがする。映像プログラム、GPIO、HDMIの音声は代わりのものなので、本物の映像、基板の線、USBコントローラーは試せない。
