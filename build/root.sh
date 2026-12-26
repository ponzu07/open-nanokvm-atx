# Debianのルート(out/root.tar.xz)。土台のパッケージ($stage/base.deb)が入っている
#
# Debianの版は日時で決まる。変えると、すべてのパッケージの版がまとめて変わる
snapshot=20261225T025652Z

# arm64のプログラムを動かす登録。Linux 6.7からは利用者名前空間ごとに持てるので、ホストの設定は変わらない
if ! arch-test arm64 > /dev/null; then
    mount -t binfmt_misc binfmt_misc /proc/sys/fs/binfmt_misc
    printf '%s' ':qemu-aarch64:M::\x7fELF\x02\x01\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x02\x00\xb7\x00:\xff\xff\xff\xff\xff\xff\xff\x00\xff\xff\xff\xff\xff\xff\xff\xff\xfe\xff\xff\xff:/usr/bin/qemu-aarch64:OCPF' > /proc/sys/fs/binfmt_misc/register
fi

debs="$PWD/target/debs"
mkdir -p "$debs"
mirror=http://snapshot.debian.org/archive
# TAR_OPTIONS: コンテナーのSELinuxのラベルは毎回変わるので入れない
# shellcheck disable=SC2016  # $1は、mmdebstrapが渡すルート
TAR_OPTIONS=--xattrs-exclude=security.selinux \
mmdebstrap --mode=root --architecture=arm64 --variant=minbase --format=tar \
    --keyring=/usr/share/keyrings/debian-archive-keyring.gpg \
    --include="$(sed 's/#.*//' root/packages | xargs | tr ' ' ,)" \
    --aptopt='Acquire::Check-Valid-Until "false"' \
    --aptopt='Acquire::Retries "5"' \
    --dpkgopt='path-exclude=/usr/share/man/*' \
    --dpkgopt='path-exclude=/usr/share/doc/*' \
    --dpkgopt='path-include=/usr/share/doc/*/copyright' \
    --dpkgopt='path-exclude=/usr/share/info/*' \
    --dpkgopt='path-exclude=/usr/share/locale/*' \
    --dpkgopt='path-include=/usr/share/locale/locale.alias' \
    --skip=essential/unlink,output/dev \
    --setup-hook='mkdir -p "$1/var/cache/apt/archives"' \
    --setup-hook="sync-in $debs /var/cache/apt/archives/" \
    --customize-hook="copy-in $stage/base.deb /tmp" \
    --customize-hook='chroot "$1" apt-get install -y --no-install-recommends /tmp/base.deb' \
    --customize-hook='rm "$1/tmp/base.deb"' \
    --customize-hook="sync-out /var/cache/apt/archives $debs" \
    --customize-hook="rm -r $debs/partial" \
    --customize-hook="$PWD/root/customize.sh" \
    trixie target/root.tar \
    "deb $mirror/debian/$snapshot/ trixie main" \
    "deb $mirror/debian/$snapshot/ trixie-updates main" \
    "deb $mirror/debian-security/$snapshot/ trixie-security main"
# +: スレッドが1つのときも、いくつのときとも同じ結果にする
xz -6 -T"+$jobs" -c target/root.tar > out/root.tar.xz
