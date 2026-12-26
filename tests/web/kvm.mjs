// テストの道具。テストはPCの側で動き、本体とはネットワークでつながる。
// 本体の中のことは、同じコンテナーの中のファイルとコマンドで確かめる。
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { existsSync, openSync, readFileSync } from 'node:fs';
import { Socket } from 'node:net';

export const site = 'https://192.0.2.1';
process.env.NODE_TLS_REJECT_UNAUTHORIZED = '0'; // 本体の証明書は、自分で作ったもの

export const sh = (command) => execFileSync('sh', ['-ec', command], { encoding: 'utf8' }).trimEnd();
export const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

/** ファイルの中身。ないときは空 */
export const read = (path) => (existsSync(path) ? readFileSync(path, 'utf8').trim() : '');
export const isActive = (unit) => sh(`systemctl is-active ${unit} || :`) === 'active';

/** checkが真になるまで待ち、その値を返す。 */
export async function until(check, what, seconds = 15) {
  const end = Date.now() + seconds * 1000;
  for (;;) {
    const value = await check();
    if (value) return value;
    assert(Date.now() < end, `${seconds}秒待っても、${what}`);
    await sleep(50);
  }
}

export async function restartServer() {
  sh('systemctl restart nanokvm.service');
  await until(() => fetch(site).catch(() => false), 'サーバーが起動しない');
}

/** サーバーが再起動を頼むまで待つ。 */
export const rebooted = async () => {
  await until(() => isActive('reboot.target'), '再起動しない');
  sh('systemctl stop reboot.target');
};

/** 映像のプログラムに伝わった設定 */
export const video = () =>
  Object.fromEntries(
    read('/run/below/video')
      .split('\n')
      .map((line) => line.split(' '))
  );

/** PCに届いたUSBのレポート。[機器, 値...]の形で、届いた順に入る。 */
const reports = [];
let lastReport = 0;
let lastKeys = 'keys,0';
const devices = [
  ['keys', 8, (data) => [...data].filter((value, index) => index === 0 || value)],
  ['move', 4, (data) => [data[0], data.readInt8(1), data.readInt8(2), data.readInt8(3)]],
  ['point', 6, (data) => [data[0], data.readUInt16LE(1), data.readUInt16LE(3), data.readInt8(5)]]
];
devices.forEach(([name, size, decode], number) => {
  const pipe = new Socket({ fd: openSync(`/dev/hidg${number}`, 'r+'), writable: false });
  let rest = Buffer.alloc(0);
  pipe.on('data', (data) => {
    for (rest = Buffer.concat([rest, data]); rest.length >= size; rest = rest.subarray(size)) {
      const report = [name, ...decode(rest.subarray(0, size))];
      lastReport = performance.now();
      // 離したままのキーボードをもう一度離しても、PCでは何も起きない
      if (name === 'keys' && report.length === 2 && report.join() === lastKeys) continue;
      if (name === 'keys') lastKeys = report.join();
      reports.push(report);
    }
  });
});

/** 操作をして、そのためにPCに届いたレポートを返す。 */
export async function reported(action, quiet = 200) {
  reports.length = 0;
  await action();
  lastReport = Math.max(lastReport, performance.now());
  while (performance.now() - lastReport < quiet) await sleep(20);
  return reports.slice();
}

let token = '';
/** 呼んだAPI */
export const called = new Set();

/** APIを呼び、答えをそのまま返す。pathは、/api/からの場所。 */
export function raw(method, path, body, headers) {
  const url = new URL(`.${path}`, `${site}/api/`);
  called.add(`${method} ${url.pathname}`);
  const isJson = body && !(body instanceof FormData || body instanceof Blob);
  return fetch(url, {
    method,
    headers: {
      Cookie: `nano-kvm-token=${token}`,
      ...(isJson && { 'Content-Type': 'application/json' }),
      ...headers
    },
    body: isJson ? JSON.stringify(body) : body
  });
}

/** APIを呼び、答えのdataを返す。断られたら、その理由のエラーになる。 */
export async function api(method, path, body, headers) {
  const response = await raw(method, path, body, headers);
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  const answer = await response.json();
  if (answer.code !== 0) throw new Error(answer.msg);
  return answer.data;
}
export const get = (path) => api('GET', path);
export const post = (path, body) => api('POST', path, body);

/** 断られた理由を返す。 */
export const refused = (request) =>
  request.then(
    () => '断られなかった',
    (error) => error.message
  );

export async function logIn(password = 'admin', username = 'admin') {
  ({ token } = await post('/auth/login', { username, password }));
  return token;
}
