---
type: Manual
title: リリース
description: 署名の鍵の用意、リリースの作り方と配り方、更新で届かないもの
---

# リリース

## 最初に一度だけ

署名の鍵を作り、公開鍵を`signers`に書いてコミットする。

```sh
ssh-keygen -t ed25519 -C '' -f ~/.ssh/open-nanokvm-atx
echo "release namespaces=\"open-nanokvm-atx\" $(cat ~/.ssh/open-nanokvm-atx.pub)" >signers
```

- 本体は、動いているリリースに入っている`signers`で、次のパッケージを確かめる。鍵を替えるときは、新しい公開鍵を加えたリリースを先に配り、その次から新しい鍵で署名する。
- 鍵をなくすと、配った本体に更新を届けられなくなる。控えを、別の場所に取っておく。

最初のリリースを配ったら、そのルートに入っていたパッケージの一覧を作ってコミットする。

```sh
tar -xOf target/root.tar ./var/lib/dpkg/status | sed -n 's/^Package: //p' >root/released
```

更新ではDebianのルートを入れ替えない。あとからルートに足したパッケージは、この一覧にないので、更新のパッケージと一緒に届く。`build/root.sh`の日付を進めたリリースは、前のリリースからの更新を必ず本体で試す。足したパッケージが、前のルートにあるものより新しいライブラリーを求めると、更新できない。

## 作る

```sh
SIGNING_KEY=~/.ssh/open-nanokvm-atx ./release.sh 1.2.3
```

鍵にパスフレーズを付けたときは、`ssh-add`してから、`SIGNING_KEY`に`.pub`のほうを渡す。長いビルドのあとで聞かれなくなる。

版は、安定版なら`1.2.3`、その前に配るプレビューなら`1.2.3-1`、`1.2.3-2`の形にする。中の土台のパッケージの版は、コミットの時刻になる。前のリリースより古いコミットから作ると、入れ替わらない。

`out/`に4つのファイルができる。

| ファイル | 中身 |
|---|---|
| `open-nanokvm-atx` | 純正のシステムで最初に動かすプログラム |
| `open-nanokvm-atx_1.2.3.tar.gz` | 署名の付いたパッケージ |
| `open-nanokvm-atx.json` | 一覧。いちばん新しいパッケージの版、名前、大きさ、ハッシュ |
| `root.tar.xz` | Debianのルート。最初に試すときだけ使う。ハッシュがパッケージの中にある |

配る前に、本体で`open-nanokvm-atx update パッケージ`を試す。署名はファイルの後ろに足してあるので、手で展開するとtarが終わりに文句を言うが、中身は出ている。

## 配る

リリースの説明(`out/notes.md`)には、変更点のほかに、いつも次の1行を入れる。

> `root.tar.xz`に入っているDebianのパッケージは変更していない。ソースは https://snapshot.debian.org/ の、`build/root.sh`にある日時のもの。

安定版は、コミットをプッシュし、ファイルをそろえてから公開する。

```sh
cd out
gh release create v1.2.3 --draft --target "$(git rev-parse HEAD)" --title 1.2.3 --notes-file notes.md \
    open-nanokvm-atx open-nanokvm-atx_1.2.3.tar.gz root.tar.xz open-nanokvm-atx.json
gh release edit v1.2.3 --draft=false --latest
```

プレビューは、いつも同じ`preview`というリリースに置く。最初の1回だけ`gh release create preview --prerelease --title プレビュー --notes-file notes.md`で作る。一覧は、ほかのファイルのあとに置く。

```sh
gh release upload preview --clobber open-nanokvm-atx open-nanokvm-atx_1.2.3-1.tar.gz root.tar.xz
gh release upload preview --clobber open-nanokvm-atx.json
```

安定版を出したら、同じファイルを`preview`にも置く。プレビューを選んでいる本体は、そこしか見ない。

## 更新で届かないもの

- **TF-Aとboot。** 起動に使う区画を書くのは危ない一瞬なので、更新では書き換えない。`stock`、`remove --keep-files`、`try`、`install`をやり直した本体だけで新しくなる。だから、新しいカーネルは、これまでに配ったTF-Aとbootからも起動できなければならない。
- **Debianのルート。** 更新で届くのは、土台のパッケージ(`root/package/`と`root/links`)と、あとから足したDebianのパッケージだけ。前からあるパッケージの新しい版は、使う人が`apt full-upgrade`で入れる。`root/customize.sh`で変えたファイルは、`remove`から`try`をやり直した本体だけで新しくなる。
