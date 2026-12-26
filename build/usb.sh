# 公式のサーバーが純正の場所で探すスクリプト。どちらもusbdevを呼ぶ
install -Dt "$stage/kvmapp/scripts" crates/usbdev/scripts/usbdev.sh
install -Dt "$stage/kvmcomm/scripts" crates/usbdev/scripts/mount_emmc.py
