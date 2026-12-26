// インターネットの代わり。PCの側で、github.comとpkgs.tailscale.comのふりをする
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { createServer } from 'node:https';

const files = new Map();
/** URLの中身を決める。関数なら、要求のたびに呼ぶ。 */
export const publish = (url, content) => files.set(url, content);
/** Tailscaleの代わりの入ったファイル */
export const publishTailscale = () =>
  publish(
    'https://pkgs.tailscale.com/stable/tailscale_latest_x86_64.tgz',
    execFileSync('tar', ['-cz', '-C', '/src/tests/web', 'tailscale'])
  );

const server = createServer(
  {
    key: readFileSync('/run/below/internet.key'),
    cert: readFileSync('/run/below/internet.crt')
  },
  (request, response) => {
    const content = files.get(`https://${request.headers.host}${request.url.replace(/\?.*/, '')}`);
    if (content === undefined) response.writeHead(404);
    if (typeof content === 'function') content(request, response);
    else response.end(content);
  }
);
server.listen(443, '192.0.2.2');
