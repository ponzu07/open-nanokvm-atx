"""項目を動かし、結果を1行ずつ書く。run.shが使う。

使い方: check.py プログラムのあるディレクトリー [項目の名前...]
"""

import os
import sys
import traceback
from concurrent.futures import ThreadPoolExecutor, as_completed

import program
import server
from board import Board


def prepare(check):
    if check in server.CHECKS:
        return server.ServedBoard()
    mode = (0, 0, 0) if check is program.signals else (1920, 1080, 60)
    return Board(f"/tmp/{check.__name__}", mode)


def run(check):
    log = ""
    try:
        board = prepare(check)
        try:
            check(board)
            assert "panic" not in board.log()
        finally:
            log = board.log()
            board.stop()
        return f"ok {check.__name__}: {check.__doc__}"
    except Exception:
        return f"NG {check.__name__}: {check.__doc__}\n{traceback.format_exc()}{log[-3000:]}"


wanted = sys.argv[2:]
failed = False
with ThreadPoolExecutor(5) as many, ThreadPoolExecutor(1) as single:
    runs = [
        runner.submit(run, check)
        for runner, checks in ((single, server.CHECKS), (many, program.CHECKS))
        for check in checks if not wanted or check.__name__ in wanted]
    for done in as_completed(runs):
        print(done.result(), flush=True)
        failed |= not done.result().startswith("ok")
os._exit(failed)
