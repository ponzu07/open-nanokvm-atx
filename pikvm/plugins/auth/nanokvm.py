"""NanoKVMのページのアカウントで、kvmdにログインする。"""

import asyncio
import hmac
import json
import os
import socket

import bcrypt

from ...crypto import KvmdHtpasswdFile
from ...logging import get_logger

from . import BaseAuthService


class Plugin(BaseAuthService):
    async def authorize(self, user: str, passwd: str) -> bool:
        return (await asyncio.to_thread(self.__check, user, passwd))

    def __check(self, user: str, passwd: str) -> bool:
        try:
            added = KvmdHtpasswdFile("/etc/kvmd/htpasswd")
        except Exception as ex:
            get_logger(0).error("/etc/kvmd/htpasswd is broken: %r", ex)
        else:
            # kvmd-htpasswdで足した人。NanoKVMと同じ名前なら、こちらのパスワードになる
            if user in added.users():
                return bool(added.check_password(user, passwd))

        # /etc/kvm/pwdはrootだけが読めるので、systemdが渡す写しを読む(kvmd.service)
        try:
            with open(os.path.join(os.environ["CREDENTIALS_DIRECTORY"], "pwd"), encoding="utf-8") as file:
                account = json.load(file)
            # 答えるまでの時間から名前を当てられないよう、名前が違ってもパスワードを計算する
            ok = bcrypt.checkpw(passwd.encode(), account["password"].encode())
            return (ok and hmac.compare_digest(user.encode(), account["username"].encode()))
        except Exception as ex:
            get_logger(0).error("/etc/kvm/pwd is broken: %r", ex)
            return False


def mark_login(client: str) -> None:
    """ネットワーク越しにログインできたことを、open-nanokvm-atx guardに知らせる。

    新しいリリースは、これが15分間なければ前のリリースに戻る。
    """
    family = (socket.AF_INET6 if ":" in client else socket.AF_INET)
    with socket.socket(family, socket.SOCK_DGRAM) as sock:
        try:
            sock.bind((client, 0))
            return  # 使えるのは本体のアドレスだけなので、本体の中からのログイン
        except OSError:
            pass
    try:
        with open("/run/open-nanokvm-atx/login", "r+", encoding="utf-8") as file:
            file.write("1")
    except OSError as ex:
        get_logger(0).error("Can't tell the guard about the login: %s", ex)
