#!/usr/bin/python3
# 公式のサーバーが、この名前と場所で呼ぶ
import os
import signal
import sys

# 途中でサーバーが落ちても、/dataを外したまま終わらせない
for number in signal.SIGHUP, signal.SIGINT, signal.SIGTERM:
    signal.signal(number, signal.SIG_IGN)
os.execv('/usr/lib/nanokvm/usbdev', ['usbdev', 'disk', *sys.argv[1:]])
