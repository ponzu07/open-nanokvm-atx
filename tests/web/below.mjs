// サーバーの下で動くものの代わり。HDMI受信チップのドライバー、画面のプログラム、画面の写しを渡すプログラム
import { openSync, readFileSync, watch, writeFileSync } from 'node:fs';
import { createServer } from 'node:http';
import { createServer as createSocket } from 'node:net';

import { edid } from './edid.mjs';

// 誰も読まないと、サーバーがUSBの機器を開けない
for (const n of [0, 1, 2]) openSync(`/dev/hidg${n}`, 'r+');

for (const [name, mark] of [
  ['3840x2160-30', 0x12],
  ['3840x2160-39', 0x30],
  ['1920x1080-60', 0x36],
  ['3440x1440-60', 0x3f],
  ['2560x1440-60', 0x39]
]) {
  writeFileSync(`/kvmcomm/edid/nanokvm-pro-${name}.bin`, edid(mark));
}

// ドライバーは、1と書いてもonと答える
const chip = '/run/below/lt6911_info/';
writeFileSync(chip + 'edid', edid(0x39));
watch(chip, (event, name) => {
  const word = { 1: 'on\n', 0: 'off\n' }[readFileSync(chip + name, 'latin1')];
  if (word) writeFileSync(chip + name, word);
});

const display = { sleep_s: 60, sleep: false, dir: true, ui_type: '0.91 OLED' };
const clock = { format: '24h' };
createServer(async (request, response) => {
  let body = '';
  for await (const part of request) body += part;
  const [, , target, verb] = request.url.split('/');
  const state = { ui: display, lvtime: clock }[target];
  if (!state) return response.writeHead(404).end();
  if (verb === 'set') Object.assign(state, JSON.parse(body));
  response.end(JSON.stringify(verb === 'set' ? { status: 'ok' } : state));
}).listen(65501, '127.0.0.1');

createSocket((socket) => {
  socket.on('error', () => {});
  socket.once('data', () => {
    const picture = readFileSync('/usr/share/pictures/1.jpg');
    const header = {
      version: 1,
      ok: true,
      ret_code: 0,
      session_id: 'test',
      sequence: 1,
      capture_id: 'test-1',
      captured_at: new Date().toISOString(),
      source: 'fresh',
      width: 1280,
      height: 720,
      size: picture.length
    };
    socket.end(Buffer.concat([Buffer.from(JSON.stringify(header) + '\n'), picture]));
  });
}).listen('/run/kvm/vin_snapshot.sock');
