// PCと本体の間に立つ。どのURLの接続かを見て、切ったり、黙らせたり、遅くしたりする
import { readFileSync } from 'node:fs';
import { connect, createServer } from 'node:tls';

export const origin = 'https://192.0.2.2:8443';
/** ページが求めたURLの場所。テストが空にしてよい */
export const requests = [];

const connections = new Set();
const matching = (pattern) => [...connections].filter(({ path }) => pattern.test(path));

/** 開いている接続の数 */
export const count = (pattern) => matching(pattern).length;
export const cut = (pattern) => matching(pattern).forEach(({ browser }) => browser.destroy());
/** 今の接続が、閉じないまま何も届けなくなる。PCのネットワークが変わった時と同じ */
export const silence = (pattern) =>
  matching(pattern).forEach((connection) => (connection.isSilent = true));

let limit = { pattern: /^$/ };
/** patternの接続を、1秒にrateバイトまでにする。 */
export const slowDown = (pattern, rate) => (limit = { pattern, rate });

createServer(
  {
    key: readFileSync('/run/below/internet.key'),
    cert: readFileSync('/run/below/internet.crt')
  },
  (browser) => {
    const server = connect({ host: '192.0.2.1', port: 443 });
    const connection = { browser, path: '', isSilent: false };
    connections.add(connection);
    browser.on('data', (data) => {
      const path = /^[A-Z]+ (\S+) HTTP/.exec(data.toString('latin1', 0, 300))?.[1];
      if (path) requests.push((connection.path = path));
      if (!connection.isSilent) server.write(data);
    });
    server.on('data', (data) => {
      if (connection.isSilent) return;
      browser.write(data);
      if (!limit.pattern.test(connection.path)) return;
      server.pause();
      setTimeout(() => server.resume(), (data.length / limit.rate) * 1000);
    });
    for (const [one, other] of [
      [browser, server],
      [server, browser]
    ]) {
      one.on('error', () => {});
      one.on('close', () => {
        connections.delete(connection);
        other.destroy();
      });
    }
  }
).listen(8443, '192.0.2.2');
