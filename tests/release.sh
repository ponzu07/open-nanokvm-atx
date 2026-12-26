#!/bin/sh
# release.shとパッケージの形を、試験用の鍵と、中身のない部品で確かめる。
set -eu
cd "$(dirname "$0")/.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/repo"
cp -R build release.sh "$work/repo"
cd "$work/repo"

ok() { echo "ok $1"; }
fail() {
    echo "NG $1" >&2
    exit 1
}
# refuses 理由 版: 理由を言って断り、何も作らない
refuses() {
    if ./release.sh "$2" >"$work/log" 2>&1; then fail "$1: 断らない"; fi
    grep -qF "$1" "$work/log" || fail "$1: $(cat "$work/log")"
    [ ! -e out ] || fail "$1: out/ができている"
    ok "断る: $1"
}
commit() { git add -A && git -c user.name=test -c user.email=test@example.com commit -qm test; }

# コンテナーでのビルドの代わり
cat >build.sh <<'END'
#!/bin/sh
set -eu
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
. build/lib.sh
mkdir -p "$stage/boot" "$stage/bin" "$stage/kvmapp"
for file in boot/tf-a.img boot/dtb.img boot/kernel.img bin/open-nanokvm-atx base.deb kvmapp/page; do
    echo "$file" >"$stage/$file"
done
ln -s page "$stage/kvmapp/link"
echo "$RELEASE" >"$stage/version"
echo root >out/root.tar.xz
mkdir -p target/var/lib/dpkg target/debs
for name in old new; do
    printf 'Package: %s\nArchitecture: arm64\nVersion: 1:2.0-3\n\n' "$name"
    echo "$name" >"target/debs/${name}_1%3a2.0-3_arm64.deb"
done >target/var/lib/dpkg/status
tar -cf target/root.tar -C target ./var
. build/release.sh
END
chmod +x build.sh
mkdir root
echo old >root/released
printf 'out/\ntarget/\n' >.gitignore
ssh-keygen -q -t ed25519 -N '' -C '' -f "$work/key"
ssh-keygen -q -t ed25519 -N '' -C '' -f "$work/other"
echo "release namespaces=\"open-nanokvm-atx\" $(cat "$work/key.pub")" >signers
git init -q
commit

export SIGNING_KEY="$work/key"
for version in '' 1.2 v1.2.3 1.2.3+4 1.02.3 1.2.3-0 1.2.3-rc1 '1.2.3
1.2.3'; do refuses "の形にする" "$version"; done
touch new
refuses "コミットしていない" 1.2.3
rm new
SIGNING_KEY="$work/other" refuses "signersにない鍵" 1.2.3

# 1つの版から、いつも同じファイルができる
./release.sh 1.2.3 >"$work/log"
mv out "$work/first"
find . -exec touch -d 2001-01-01 {} +
umask 077
./release.sh 1.2.3 >"$work/log"
umask 022
diff -r out "$work/first" || fail "作るたびに違う"
ok "いつも同じものができる"

package=out/open-nanokvm-atx_1.2.3.tar.gz
[ "$(echo out/*)" = "out/open-nanokvm-atx out/open-nanokvm-atx.json $package out/root.tar.xz" ] || fail "ファイルが違う: $(echo out/*)"
python3 - "$package" "$work/unsigned.tar.gz" <<'END' || fail "一覧が違う"
import base64, hashlib, json, sys
package = open(sys.argv[1], 'rb').read()
assert json.load(open('out/open-nanokvm-atx.json')) == {
    'version': '1.2.3', 'name': 'open-nanokvm-atx_1.2.3.tar.gz', 'size': len(package),
    'sha512': base64.b64encode(hashlib.sha512(package).digest()).decode()}
open(sys.argv[2], 'wb').write(package[:package.rindex(b'-----BEGIN SSH SIGNATURE-----')])
END
ok "一覧とファイルが合う"

tar -tzf "$work/unsigned.tar.gz" >"$work/members"
[ "$(head -n 2 "$work/members" | xargs)" = "version root.sha256" ] || fail "先頭が違う"
grep -qx debs/new_1%3a2.0-3_arm64.deb "$work/members" || fail "足りないDebianのパッケージが入っていない"
if grep -q 'old_\|^\./' "$work/members"; then fail "余計なものが入っている"; fi
tar -xzOf "$work/unsigned.tar.gz" root.sha256 | (cd out && sha256sum -c --quiet) || fail "ルートのハッシュが違う"
ok "パッケージの中身"

./release.sh 1.2.3-1 >"$work/log"
[ -s out/open-nanokvm-atx_1.2.3-1.tar.gz ] || fail "プレビューができない"
ok "プレビュー"

sed -i 's| base.deb||' build.sh
commit
if ./release.sh 1.2.4 >"$work/log" 2>&1; then fail "base.debがないのに作れた"; fi
grep -q "base.debがない" "$work/log" || fail "$(cat "$work/log")"
[ -z "$(find out -name '*.tar.gz' -o -name '*.json')" ] || fail "足りないのに、パッケージがある"
ok "部品が足りなければ作らない"
