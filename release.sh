#!/bin/sh
# 配るものをすべて作り、署名する。手順はdocs/release.mdにある。
# SIGNING_KEY=署名の鍵 ./release.sh 版
set -eu
: "${SIGNING_KEY:?署名に使うSSHの鍵を渡す}"
key=$(realpath "$SIGNING_KEY")
cd "$(dirname "$0")"

fail() {
    echo "$1" >&2
    exit 1
}
sign() { ssh-keygen -q -Y sign -n open-nanokvm-atx -f "$key" <"$1" >"$1.sig"; }
# 本体と同じ確かめ方
verify() { ssh-keygen -q -Y verify -n open-nanokvm-atx -I release -f signers -s "$1.sig" <"$1"; }

version=${1-}
number='(0|[1-9][0-9]*)'
printf '%s' "$version" | grep -qzxE "$number\.$number\.$number(-[1-9][0-9]*)?" ||
    fail "版は、安定版なら1.2.3、プレビューなら1.2.3-1の形にする"
[ -z "$(git status --porcelain)" ] || fail "コミットしていない変更がある"
# 長いビルドの前に、本体が受け入れる鍵かを確かめる
mkdir -p target
echo "$version" >target/signed
sign target/signed
verify target/signed || fail "signersにない鍵。先に公開鍵を加える"

rm -rf out target/stage
RELEASE="$version" ./build.sh

name="open-nanokvm-atx_$version.tar.gz"
package="out/$name"
sign "$package"
verify "$package"
cat "$package.sig" >>"$package"
rm "$package.sig"
hash=$(sha512sum "$package" | cut -c-128 | tr a-f A-F | basenc -d --base16 | base64 -w0)
cat >out/open-nanokvm-atx.json <<END
{"version": "$version", "name": "$name", "sha512": "$hash", "size": $(stat -c %s "$package")}
END
echo "out/にできた。配り方はdocs/release.mdにある"
