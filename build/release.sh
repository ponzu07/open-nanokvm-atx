# 配るパッケージ(out/open-nanokvm-atx_版.tar.gz)。ほかの部品がそろってから作る。署名はrelease.shが付ける
for file in version boot/tf-a.img boot/dtb.img boot/kernel.img bin/open-nanokvm-atx base.deb; do
    if [ ! -s "$stage/$file" ]; then
        echo "$fileがない。先に、ほかの部品を作る" >&2
        exit 1
    fi
done
package="open-nanokvm-atx_$(cat "$stage/version").tar.gz"
cp "$stage/bin/open-nanokvm-atx" out/
(cd out && sha256sum root.tar.xz) >"$stage/root.sha256"

# 更新ではルートを入れ替えない。最初に配ったルートになかったDebianのパッケージは、一緒に運ぶ
rm -rf "$stage/debs"
if [ -e root/released ]; then
    mkdir "$stage/debs"
    tar -xOf target/root.tar ./var/lib/dpkg/status >target/status
    awk 'FILENAME == ARGV[1] { released[$1]; next }
        /^Package:/ { name = $2 }
        /^Version:/ { version = $2; gsub(":", "%3a", version) }
        /^Architecture:/ { architecture = $2 }
        /^$/ && !(name in released) { print name "_" version "_" architecture ".deb" }' \
        root/released target/status >target/new-packages
    while read -r deb; do cp "target/debs/$deb" "$stage/debs/"; done <target/new-packages
fi

# 版とルートのハッシュは、全体を展開せずに読めるように先頭に置く。同じ中身からは、同じファイルができる
others=$(cd "$stage" && find . -mindepth 1 -maxdepth 1 ! -name version ! -name root.sha256 -printf '%P\n' | LC_ALL=C sort)
# shellcheck disable=SC2086  # 名前に空白はない
tar --format=gnu --sort=name --owner=0 --group=0 --numeric-owner --mode=u+w,go-w,a+rX --mtime="@$SOURCE_DATE_EPOCH" \
    -C "$stage" -cf target/release.tar version root.sha256 $others
gzip -9nc target/release.tar >"out/$package"
rm target/release.tar
