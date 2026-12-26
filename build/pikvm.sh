# PiKVMのモード: kvmdと、それが使うustreamer、janus、ttyd
unpack kvmd-4.234.tar.gz https://github.com/pikvm/kvmd/archive/refs/tags/v4.234.tar.gz \
    e73b07fd6ae89cbaede1c06e60b301ae402c1f0cebd105f7fb5e0f7daadc0ef0
unpack ustreamer-6.67.tar.gz https://github.com/pikvm/ustreamer/archive/refs/tags/v6.67.tar.gz \
    6ebdb8776e983ec6d5312a3f44eb34eec23ba5fc90a5a5fba6d5fb49a2c08044
unpack ttyd-1.7.7.tar.gz https://github.com/tsl0922/ttyd/archive/refs/tags/1.7.7.tar.gz \
    039dd995229377caee919898b7bd54484accec3bba49c118e2d5cd6ec51e3650
# PiKVMのパッケージと同じコミット。最後のリリースより新しい
janus_commit=53b4173b1e429c371db10dd9d40cad981812063c
unpack "janus-gateway-$janus_commit.tar.gz" \
    "https://github.com/meetecho/janus-gateway/archive/$janus_commit.tar.gz" \
    b77138907713af46b4c0eba29d3489ebcde37a684811be68ab6ce0fb47ae8529
fetch webrtc-adapter-9.0.6.tgz https://registry.npmjs.org/webrtc-adapter/-/webrtc-adapter-9.0.6.tgz \
    361e50645a020ab2f598b5ea740ab81e49db32a22e1c588ecfde36ce874b428e
kvmd=target/kvmd-4.234
ustreamer=target/ustreamer-6.67
ttyd=target/ttyd-1.7.7
janus=target/janus-gateway-$janus_commit

pikvm="$stage/pikvm"
rm -rf "$pikvm"
mkdir -p "$pikvm/bin" "$pikvm/python" "$pikvm/share/janus"
cp pikvm/main.yaml pikvm/command pikvm/kvmd-nanokvm pikvm/prepare pikvm/sudoers \
    pikvm/sysusers.conf pikvm/tmpfiles.conf pikvm/udev.rules "$kvmd/configs/os/sysctl.conf" "$pikvm/"

# kvmd。リリースは後から変えないので、読み込みを速くする中間コードもここで作る
cat pikvm/patches/kvmd/*.patch | patch -d "$kvmd" -p1 -s
cp -R pikvm/plugins "$kvmd/kvmd/"
cp -R "$kvmd/kvmd" "$pikvm/python/"
python3 -m compileall -q --invalidation-mode unchecked-hash "$pikvm/python/kvmd"
cp -R "$kvmd/web" "$kvmd/extras" "$kvmd/contrib/keymaps" "$kvmd/configs/nginx" pikvm/extras "$pikvm/share/"
find "$pikvm/share/web" -name '*.pug' -delete
cp pikvm/webterm.svg "$pikvm/share/web/share/svg/"
# ネットワークの先のイメージをつなぐkvmd-nbdは、純正と同じで動かさない。押しても失敗するボタンは出さない
echo '#msd-remote-select-button { display: none; }' >> "$pikvm/share/web/share/css/kvm/msd.css"
cp pikvm/nginx/ssl.conf "$pikvm/share/nginx/"
echo 'error_page 500 502 = @starting;' >> "$pikvm/share/nginx/loc-login.conf"
sed -i -e 's|/etc/kvmd/nginx/|/usr/share/kvmd/nginx/|' -e 's|/tmp/kvmd-nginx/|/run/kvmd-nginx/|' \
    -e 's|/usr/share/janus/javascript/|/usr/share/kvmd/janus/|' "$pikvm"/share/nginx/*

# ほかの部品のビルドに残らないように、環境変数はここだけで変える
(
    cross=aarch64-linux-gnu
    export CC=$cross-gcc PKG_CONFIG_PATH='' PKG_CONFIG_LIBDIR=/usr/lib/$cross/pkgconfig:/usr/share/pkgconfig
    # janusとttydが、このリポジトリのコミットを自分の版として埋め込まないようにする
    export GIT_DIR=/nonexistent
    exec 3>&2 > target/pikvm.log 2>&1
    trap '[ $? = 0 ] || tail -40 target/pikvm.log >&3' EXIT

    patch -d "$ustreamer" -p1 -s < pikvm/patches/ustreamer.patch
    cp pikvm/kvmipc.[ch] "$ustreamer/src/ustreamer/"
    make -C "$ustreamer" -j"$jobs" apps CFLAGS="-O2 -Werror"
    cp "$ustreamer/src/ustreamer.bin" "$pikvm/bin/ustreamer"
    cp "$ustreamer/src/ustreamer-dump.bin" "$pikvm/bin/ustreamer-dump"
    include="$(python3 -c 'import sysconfig; print(sysconfig.get_path("include"))')"
    # shellcheck disable=SC2046
    $CC -shared -fPIC -O2 -std=c17 -D_GNU_SOURCE '-DUS_FEATURES=""' \
        "-I$include" "-I/usr/include/$cross/$(basename "$include")" \
        $(find "$ustreamer/python/src" -name '*.c') -o "$pikvm/python/ustreamer.so" -lrt -lm -pthread

    patch -d "$janus" -p1 -s < pikvm/patches/janus.patch
    (
        cd "$janus" || exit
        sh autogen.sh
        # 使うのは、ページとつなぐWebSocketと、ustreamerのプラグインだけ
        ./configure --host=$cross --prefix=/usr/lib/kvmd --libdir=/usr/lib/kvmd --sysconfdir=/usr/lib/kvmd \
            --disable-docs --disable-data-channels --disable-turn-rest-api --disable-all-plugins \
            --disable-all-loggers --disable-all-transports --enable-websockets --disable-sample-event-handler \
            --disable-websockets-event-handler --disable-gelf-event-handler
        make -j"$jobs"
        make install DESTDIR="$PWD/install"
    )
    installed="$PWD/$janus/install/usr/lib/kvmd"
    make -C "$ustreamer/janus" PKG_CONFIG_PATH="$installed/pkgconfig" \
        CFLAGS="-O2 -Werror -I$installed/include -I$installed/include/janus"
    cp "$installed/bin/janus" "$pikvm/bin/"
    mkdir -p "$pikvm/janus/plugins" "$pikvm/janus/transports"
    cp "$ustreamer/janus/libjanus_ustreamer.so" "$pikvm/janus/plugins/"
    cp -L "$installed/janus/transports/libjanus_websockets.so" "$pikvm/janus/transports/"
    cp "$kvmd"/configs/janus/*.jcfg "$pikvm/janus/"
    cp pikvm/janus/*.jcfg "$pikvm/janus/"
    cp "$janus/html/demos/janus.js" "$pikvm/share/janus/"
    tar -xOf target/webrtc-adapter-9.0.6.tgz package/out/adapter.js > "$pikvm/share/janus/adapter.js"

    cmake -S "$ttyd" -B "$ttyd/build" -DCMAKE_BUILD_TYPE=MINSIZEREL -DCMAKE_SYSTEM_NAME=Linux \
        -DCMAKE_SYSTEM_PROCESSOR=aarch64 -DCMAKE_LIBRARY_ARCHITECTURE=$cross -DCMAKE_FIND_ROOT_PATH=/usr/$cross
    make -C "$ttyd/build" -j"$jobs"
    cp "$ttyd/build/ttyd" "$pikvm/bin/"

    $cross-strip "$pikvm"/bin/* "$pikvm"/janus/*/*.so "$pikvm/python/ustreamer.so"
)

mkdir -p "$stage/licenses"
{
    echo "# PiKVM"
    echo
    echo "https://github.com/pikvm/kvmd 4.234, https://github.com/pikvm/ustreamer 6.67,"
    echo "https://github.com/meetecho/janus-gateway $janus_commit and"
    echo "https://github.com/tsl0922/ttyd 1.7.7, all but ttyd changed as in pikvm/patches of this repository."
    for file in "$kvmd/LICENSE" "$ustreamer/LICENSE" "$janus/COPYING" "$ttyd/LICENSE" pikvm/ttyd-page-licenses.md; do
        printf '\n## %s\n\n' "${file#target/}"
        cat "$file"
    done
    printf '\n## webrtc-adapter 9.0.6\n\n'
    tar -xOf target/webrtc-adapter-9.0.6.tgz package/LICENSE.md
} > "$stage/licenses/pikvm.md"
