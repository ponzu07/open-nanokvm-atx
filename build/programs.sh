# 本体で動くRustのプログラム。1行に1つ、crateの名前と、できたプログラムを置く場所を書く
# 公式のサーバーにリンクするlibkvm.a
cargo build --release --locked --target aarch64-unknown-linux-gnu -p kvm

while read -r crate directory; do
    cargo build --release --locked --target aarch64-unknown-linux-gnu -p "$crate"
    install -Dt "$stage/$directory" "$rust/$crate"
done <<END
nanokvm-video lib
usbdev lib
nanokvm-ui lib
kvmadmin lib
nanokvm-host lib
open-nanokvm-atx bin
END
