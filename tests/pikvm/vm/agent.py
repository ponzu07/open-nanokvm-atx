#!/usr/bin/python3
"""本体の中で、test.pyから届いた関数を動かして、結果を返す。"""

import json
import socketserver
import traceback

state = {}

class Handler(socketserver.StreamRequestHandler):
    def handle(self):
        request = json.loads(self.rfile.readline())
        names = {'state': state}
        try:
            exec(request['source'], names)
            reply = {'result': names[request['name']](*request['arguments'], **request['options'])}
        except Exception:
            reply = {'error': traceback.format_exc()}
        self.wfile.write(json.dumps(reply).encode() + b'\n')


class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = True
    daemon_threads = True


Server(('', 1), Handler).serve_forever()
