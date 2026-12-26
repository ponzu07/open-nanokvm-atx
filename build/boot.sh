# TF-Aと、その中に入れるboot
cargo build --release --locked --target aarch64-unknown-none-softfloat -p boot
aarch64-linux-gnu-objcopy -O binary target/aarch64-unknown-none-softfloat/release/boot target/boot.bin

tf_a_version=2.16.0
tf_a_sha256=c6b64929bc41877f657699f054cb3ead81c546a1221b691e448e506665eec9dd
tf_a=arm-trusted-firmware-$tf_a_version
unpack "$tf_a.tar.gz" "https://github.com/ARM-software/arm-trusted-firmware/archive/refs/tags/v$tf_a_version.tar.gz" "$tf_a_sha256"

cp -a tf-a/plat "target/$tf_a"
# 日時が入ると、中身が同じでもコミットのたびに書き直すことになる
make -s -C "target/$tf_a" -j"$jobs" PLAT=ax630c LOADER="$PWD/target/boot.bin" BUILD_MESSAGE_TIMESTAMP='""' bl31
bootimg "target/$tf_a/build/ax630c/release/bl31.bin" tf-a
