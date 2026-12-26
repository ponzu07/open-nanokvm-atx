# 土台のパッケージ($stage/base.deb)。Debianのルートにも、あとから更新するリリースにも入る。
# 版は、コミットの時刻。リリースの版だと、dpkgは1.2.3-1を1.2.3より新しいとみなし、更新で入れ替わらない
package=target/base
rm -rf "$package"
mkdir "$package"
cp -R --no-preserve=mode,ownership,timestamps root/package/. "$package"
sed -i "s/@VERSION@/$SOURCE_DATE_EPOCH/; s/@DEPENDS@/$(sed 's/#.*//' root/depends | xargs | tr ' ' ,)/" "$package/DEBIAN/control"
chmod 755 "$package/DEBIAN/postinst"
mkdir "$package/stock" "$package/data" "$package/sdcard" "$package/etc/kvm"  # マウントする場所
sed '/^#/d' root/links | while read -r link target; do
    mkdir -p "$(dirname "$package$link")"
    ln -s "/run/open-nanokvm-atx/release/$target" "$package$link"
done
dpkg-deb --root-owner-group -Zxz --build "$package" "$stage/base.deb"
