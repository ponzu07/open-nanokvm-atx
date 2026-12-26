---
type: Manual
title: 導入
description: 本体で試す、常用する、更新する、純正に移る、取り除く手順と、起動しなくなったときの直し方
sources:
  - resource: https://wiki.sipeed.com/hardware/en/kvm/NanoKVM_Pro/faq.html#Image-Burning-Methods
    title: 公式の、イメージを書き込む手順
  - resource: https://github.com/ciniml/axdl-rs
---

# 導入

純正のシステムは消さない。eMMCの片側に残り、そこに戻れる。

## 要るもの

- **NanoKVM-ProのATX**(PCIeブラケットのもの)で、HDMIの変換チップがLT6911UXCの本体。違うものでは、何も書かずに断る。
- **純正のシステムに、rootのSSHで入れること。** 純正のページの設定で、SSHを有効にする。
- **LANのケーブル**と、本体のディスクに2.5GBの空き。
- **eMMC全体の控え。** 何も起動しなくなると、公式のイメージを書くしかなく、設定が消える。純正が動いている間に、PCで次を動かす。

```sh
ssh root@kvm 'dd if=/dev/mmcblk0 bs=1M | gzip -1' >kvm.img.gz
```

30GBほどを読むので、数十分かかる。動いているまま写すので、その間に書き換わったファイルは、控えの中で壊れていることがある。控えには、パスワードと鍵も入っている。

このリポジトリの前の版(`install.sh`で入れるもの)が入っているときは、先にその版の`install.sh remove`で取り除く。

## 試す

手元でビルドした場合は[開発](development.md#ビルド)の手順で試す。公開済みのリリースを使う場合は、純正のシステムにSSHで入り、次を動かす。

```sh
curl -fLO https://github.com/ponzu07/open-nanokvm-atx/releases/latest/download/open-nanokvm-atx
chmod +x open-nanokvm-atx
./open-nanokvm-atx try
```

130MBほどをダウンロードして展開し、終わると再起動する。**15分以内に、いつものページにログインする。** 開けなければ、何もしなくても15分で純正に戻る。電源を入れ直しても純正に戻る。本体の中の中継(Tailscaleの`serve`やcloudflared)を通したログインは数えない。

設定、パスワード、`/data`、Tailscaleは、そのまま使える。純正でaptから入れたもの、PiKVMを選んでいること、NanoKVM Adminの一覧は引き継がない。

やめるときと、途中で止めたときは、純正で`./open-nanokvm-atx remove`を動かす。動かさずにもう一度試すと、前に展開したDebianを、入れたものや変えた設定ごと使う。

本体がインターネットに出られないときは、[リリースのページ](https://github.com/ponzu07/open-nanokvm-atx/releases/latest)のファイルをPCから送り、`./open-nanokvm-atx try open-nanokvm-atx_*.tar.gz root.tar.xz`を動かす。

## 常用する

試しているシステムのページにログインしてから、SSHで入り、次を動かす。

```sh
open-nanokvm-atx install
```

数秒で再起動する。**この数秒は、電源を切らない。** KVMを挿しているPCの電源とコンセントにも触らない。ここで電源が切れると、[何も起動しなくなる](boot.md#電源を切ってはいけない一瞬)。

## 使う

| したいこと | すること |
|---|---|
| 更新する | ページの設定から。SSHなら`open-nanokvm-atx update` |
| 1つ前のリリースに戻す | `open-nanokvm-atx back` |
| 純正を起動する | `open-nanokvm-atx stock` |
| 純正から戻る | 電源を入れ直すか、純正で`/open-nanokvm-atx/open-nanokvm-atx install` |
| 前回の起動のログを見る | `open-nanokvm-atx log` |
| 純正に戻ってしまった理由を見る | 純正で`/open-nanokvm-atx/open-nanokvm-atx log` |

更新したリリースと、戻したリリースにも、15分以内にログインする。しなければ、前に動いていたものに戻る。ログインするまでは、次の更新もできない。

## 取り除く

`open-nanokvm-atx stock`で純正を起動し、そこで次を動かす。

```sh
/open-nanokvm-atx/open-nanokvm-atx remove
```

終わるまで数秒、電源を切らない。起動に使うイメージは、どれも入れる前と同じに戻る。その間に変えた設定は残る。

## 起動しなくなったとき

上から順に試す。

1. **電源を入れ直す。** 最後にログインできたリリースが起動する。
2. **そのまま16分待つ。** ページが応答しなければ、純正に移る。
3. **USRボタンを押しながら電源を入れ、5秒で離す。** 純正が起動する。ネットワークがつながらないときの逃げ道。
4. **純正にも入れないとき:** [公式の手順](https://wiki.sipeed.com/hardware/en/kvm/NanoKVM_Pro/faq.html#Image-Burning-Methods)の`USB Burning`で、eMMCをPCから書き直す。ボタンは、橙色のLEDが消えるまで押し続ける。このシステムにSSHで入れるなら、ボタンの代わりに`touch /boot/rec`と`open-nanokvm-atx stock`でもよい。書き直さずにやめるときは、電源を入れ直して`rm /boot/rec`。
5. **何も起動しないとき:** 同じページの`AXDL Burning`で書き直す。チップに焼き込まれた機能なので、eMMCの中身が壊れていても使える。公式の道具はWindows用で、Linuxで動く[axdl-rs](https://github.com/ciniml/axdl-rs)もある。

4と5で公式のイメージを書くと、設定も消えて、買ったときの状態になる。控えは、そのあと4の手順で現れたディスクに書き戻す。

```sh
gunzip -c kvm.img.gz | sudo dd of=/dev/sdX bs=4M conv=fsync    # sdXは、現れたディスク
```

3から5は、本体ではまだ確かめていない。
