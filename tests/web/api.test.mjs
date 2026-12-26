// サーバーのAPIを、1つ残らず呼ぶ。公式の次の版でAPIが増えると、最後のテストが失敗する。
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { readdirSync, readFileSync, rmSync } from 'node:fs';
import { before, test } from 'node:test';

import { edid } from './edid.mjs';
import { publish, publishTailscale } from './internet.mjs';
import {
  api,
  called,
  get,
  isActive,
  logIn,
  post,
  raw,
  rebooted,
  refused,
  reported,
  restartServer,
  sh,
  site,
  sleep,
  until,
  video
} from './kvm.mjs';

/** サーバーのコードにある、すべてのAPIの、方法と場所 */
const routes = readdirSync('/src/server/router').flatMap((file) => {
  const code = readFileSync(`/src/server/router/${file}`, 'utf8');
  const group = /Group\("([^"]+)"\)/.exec(code)?.[1];
  return [...code.matchAll(/\b(r|api)\.(GET|POST|DELETE|Any)\("([^"]+)"/g)].map(
    ([, on, method, path]) => [method, on === 'r' ? path : `${group}/${path}`.replace('//', '/')]
  );
});

const file = (name, content) => {
  const form = new FormData();
  form.append('file', new Blob([content]), name);
  return form;
};

/** 終わらない答えの、最初の部分 */
const beginning = async (path) => {
  const reader = (await raw('GET', path)).body.getReader();
  const { value } = await reader.read();
  await reader.cancel();
  return Buffer.from(value).toString('latin1');
};

before(() => logIn());

test('ログインしていないと、本体の中からも、どのAPIも使えない', async () => {
  const curl = 'nsenter --net=/proc/1/ns/net curl -sko /dev/null -w %{http_code}';
  const open = [];
  for (const [name, path] of routes) {
    const method = name.replace('Any', 'GET');
    const { status } = await fetch(site + path, { method, redirect: 'manual' });
    const inside = sh(`${curl} -X ${method} https://127.0.0.1${path}`);
    if (status !== 401 || inside !== '401') open.push(`${name} ${path} ${status} ${inside}`);
  }
  assert.deepEqual(open, [
    'Any /api/mcp 403 403',
    'POST /api/auth/login 200 200',
    'POST /api/network/wifi 200 200',
    'POST /api/network/wifi/verify 200 200',
    'GET /kvm 302 302'
  ]);
  // Wi-Fiのない機種なので、設定用のアクセスポイントにはならない
  for (const path of ['/network/wifi', '/network/wifi/verify']) {
    assert.equal(await refused(post(path, { ssid: 'a', password: 'b' })), 'invalid mode');
  }
});

test('ログイン', async () => {
  const start = Date.now();
  assert.equal(await refused(logIn('wrong')), 'invalid username or password');
  assert(Date.now() - start > 2000, '間違えても待たされない');
  await logIn();
  assert.deepEqual(await get('/auth/account'), { username: 'admin' });
  assert.deepEqual(await get('/auth/password'), { isUpdated: false });
});

test('パスワードを変えると、rootのパスワードも変わり、ほかの人のログインが切れる', async () => {
  const other = await logIn();
  await logIn();
  await post('/auth/password', { username: 'owner', password: 'Secret 1' });
  assert.equal(
    await refused(api('GET', '/auth/account', null, { Cookie: `nano-kvm-token=${other}` })),
    'HTTP 401'
  );
  assert.equal(await refused(logIn()), 'invalid username or password');
  await logIn('Secret 1', 'owner');
  assert.deepEqual(await get('/auth/password'), { isUpdated: true });
  const check = 'print crypt($ARGV[0], $ARGV[1]) eq $ARGV[1]';
  assert.equal(sh(`perl -e '${check}' 'Secret 1' "$(getent shadow root | cut -d: -f2)"`), '1');
  assert.equal(sh('stat -c %a /etc/kvm/pwd /etc/kvm/server.yaml'), '600\n600');

  await post('/auth/logout');
  assert.equal(await refused(get('/auth/account')), 'HTTP 401');
  rmSync('/etc/kvm/pwd');
  await logIn();
});

test('使えない証明書は、起動のときに作り直す', async () => {
  const both = () => sh('cd /etc/kvm; sha256sum server.key server.crt 2>&1 || :');
  const make = 'openssl req -x509 -nodes -subj /CN=own -keyout server.key -out server.crt -newkey';
  for (const [name, command, isKept] of [
    ['EC', `${make} ec -pkeyopt ec_paramgen_curve:P-256`, true],
    ['Ed25519', `${make} ed25519`, true],
    ['合わない鍵', 'openssl genrsa -out server.key', false],
    ['DERの証明書', 'openssl x509 -in server.crt -outform DER -out a; mv a server.crt', false],
    ['DERの鍵', 'openssl pkey -in server.key -outform DER -out a; mv a server.key', false],
    ['ファイルがない', 'rm server.key server.crt', false]
  ]) {
    sh(`cd /etc/kvm; ${command} 2>/dev/null`);
    const before = both();
    await restartServer();
    assert.equal(both() === before, isKept, name);
  }
  assert.equal(
    sh('cd /etc/kvm; stat -c "%n %a" server.*'),
    'server.crt 600\nserver.key 600\nserver.yaml 600'
  );
  await logIn();
});

test('ほかのサイトからの操作は断る', async () => {
  const from = (Origin) => refused(api('POST', '/hid/reset', null, { Origin }));
  assert.equal(await from('https://evil.example'), 'HTTP 403');
  assert.equal(await from('null'), 'HTTP 403');
});

test('本体の情報', async () => {
  assert.deepEqual(await get('/vm/info'), {
    ips: [{ name: 'eth0', addr: '192.0.2.1', version: 'IPv4', type: 'Wired' }],
    mdns: `${sh('hostname')}.local`,
    image: '0.5.0',
    application: '0.5.0',
    deviceKey: '0123456789abcdef',
    pn: '0123456789abcdef\n',
    arch: 'x86_64'
  });
  assert.deepEqual(await get('/vm/hardware'), { version: 'Pro' });
  assert.match(await (await raw('GET', '/../kvm')).text(), /<title>NanoKVM/);
});

test('電源ボタン', async () => {
  // コンテナーにGPIOはない。何がないのかを答える
  assert.equal(
    await refused(get('/vm/gpio')),
    'failed to read power led: find atx-power-led: not found'
  );
  assert.equal(
    await refused(post('/vm/gpio', { type: 'power', duration: 800 })),
    'operation failed: find atx-power: not found'
  );
  assert.equal(
    await refused(post('/vm/gpio', { type: 'reset', duration: 30001 })),
    'invalid arguments: pressed for too long'
  );
  assert.equal(await refused(post('/vm/gpio', { type: 'fan' })), 'invalid power event: fan');
});

test('スクリプト', async () => {
  const text = 'echo "$0" $((6 * 7)); touch /run/ran\n';
  assert.deepEqual(await post('/vm/script/upload', file('a.sh', text)), { file: 'a.sh' });
  assert.deepEqual(await get('/vm/script'), { files: ['a.sh'] });
  assert.deepEqual(await post('/vm/script/run', { name: 'a.sh', type: 'foreground' }), {
    log: '/etc/kvm/scripts/a.sh 42\n'
  });
  rmSync('/run/ran');
  await post('/vm/script/run', { name: 'a.sh', type: 'background' });
  await until(() => sh('ls /run').includes('ran'), 'スクリプトが動かない');
  await post('/vm/script/upload', file('a.sh', 'echo half; exit 3'));
  assert.equal(
    await refused(post('/vm/script/run', { name: 'a.sh', type: 'foreground' })),
    'half\nexit status 3'
  );
  await api('DELETE', '/vm/script', { name: 'a.sh' });
  assert.deepEqual(await get('/vm/script'), { files: null });
});

test('仮想デバイス', async () => {
  const none = {
    isNetworkEnabled: false,
    isMicEnabled: false,
    mountedDisk: '',
    isEmmcExist: false,
    isSdCardExist: false
  };
  assert.deepEqual(await get('/vm/device/virtual'), none);
  await post('/vm/device/virtual', { device: 'network' });
  await post('/vm/device/virtual', { device: 'mic' });
  await post('/vm/device/virtual', { device: 'disk', type: 'emmc' });
  const all = {
    isNetworkEnabled: true,
    isMicEnabled: true,
    mountedDisk: 'emmc',
    isEmmcExist: true,
    isSdCardExist: false
  };
  assert.deepEqual(await get('/vm/device/virtual'), all);
  await post('/vm/device/virtual/refresh', { device: 'emmc' });
  assert.match(sh('tail -n 1 /run/below/commands'), /^mount_emmc.py restart$/);
  await post('/vm/device/virtual', { device: 'network' });
  await post('/vm/device/virtual', { device: 'mic' });
  await post('/vm/device/virtual', { device: 'disk', type: 'emmc' });
  assert.deepEqual(await get('/vm/device/virtual'), { ...none, isEmmcExist: true });
  rmSync('/exfat.img');
  assert.equal(
    await refused(post('/vm/device/virtual', { device: 'printer' })),
    'invalid device: printer'
  );
});

test('本体の画面', async () => {
  assert.deepEqual(await get('/vm/oled'), { exist: true, type: 'ATX', sleep: 60 });
  await post('/vm/oled', { sleep: 300 });
  assert.deepEqual(await get('/vm/oled'), { exist: true, type: 'ATX', sleep: 300 });
  await post('/vm/lcd/time/format', { format: '12h' });
  assert.deepEqual(await get('/vm/lcd/time/format'), { format: '12h' });
  assert.equal(
    await refused(post('/vm/lcd/time/format', { format: '25h' })),
    'set time format failed'
  );
  await post('/vm/lcd/time/format', { format: '24h' });

  // この機種にない、大きな画面とLEDテープ
  assert.equal((await get('/vm/lcd/screen-off')).supported, false);
  assert.equal((await get('/vm/lcd/display-policy')).supportedModes, null);
  const schedule = { enabled: true, startMinute: 0, endMinute: 60 };
  assert.equal(
    await refused(post('/vm/lcd/screen-off', schedule)),
    'screen-off scheduling is only supported on Desk'
  );
  assert.equal(
    await refused(post('/vm/lcd/display-policy', { mode: 'alwaysOn' })),
    'LCD display policy is only supported on Desk'
  );
  assert.equal(await refused(get('/vm/ledstrip/get')), 'status code 404');
  assert.equal(await refused(post('/vm/ledstrip/set', { on: true })), 'failed to set led strip');
});

test('HDMIの取り込みと分配', async () => {
  for (const name of ['capture', 'passthrough']) {
    for (const enabled of [false, true]) {
      await post(`/vm/hdmi/${name}`, { enabled });
      await until(
        async () => (await get(`/vm/hdmi/${name}`)).enabled === enabled,
        `${name}が${enabled}にならない`
      );
    }
  }
});

test('EDID', async () => {
  await post('/vm/edid', { edid: 'E56-2560x1440-60Hz' }).catch(() => {});
  assert.deepEqual(await get('/vm/edid/custom'), { edidList: [] });
  assert.equal(
    await refused(post('/vm/edid/upload', file('bad.bin', 'nonsense'))),
    'invalid EDID file'
  );
  assert.deepEqual(await post('/vm/edid/upload', file('own.bin', edid(0x77))), { file: 'own.bin' });
  assert.deepEqual(await get('/vm/edid/custom'), { edidList: ['own.bin'] });
  await post('/vm/edid', { edid: 'own.bin' });
  assert.deepEqual(readFileSync('/run/below/lt6911_info/edid'), edid(0x77));
  assert.deepEqual(await get('/vm/edid'), { edid: 'own.bin' });
  await post('/vm/edid/delete', { edid: 'own.bin' });
  assert.deepEqual(await get('/vm/edid/custom'), { edidList: [] });
});

test('SSH、mDNS、省電力の入り切り', async () => {
  const switches = [
    ['/vm/ssh', 'ssh.service', (path, isOn) => post(`${path}/${isOn ? 'enable' : 'disable'}`)],
    [
      '/vm/mdns',
      'avahi-daemon.service',
      (path, isOn) => post(`${path}/${isOn ? 'enable' : 'disable'}`)
    ],
    ['/vm/low-power', 'kvm-sleep.service', (path, isOn) => post(path, { enable: isOn })]
  ];
  for (const [path, unit, set] of switches) {
    for (const isOn of [true, false, true]) {
      await set(path, isOn);
      assert.equal(isActive(unit), isOn, unit);
      assert.deepEqual(await get(path), { enabled: isOn });
    }
  }
  await post('/vm/low-power', { enable: false });
});

test('マウスを動かし続ける', async () => {
  await post('/vm/mouse-jiggler/', { enabled: true, mode: 'absolute' });
  assert.deepEqual(await get('/vm/mouse-jiggler'), { enabled: true, mode: 'absolute' });
  await post('/vm/mouse-jiggler/', { enabled: false, mode: 'relative' });
  assert.deepEqual(await get('/vm/mouse-jiggler'), { enabled: false, mode: 'relative' });
});

test('名前と見出し', async () => {
  const hostname = sh('hostname');
  await post('/vm/hostname', { hostname: 'kvm-1' });
  assert.deepEqual(await get('/vm/hostname'), { hostname: 'kvm-1' });
  assert.equal(sh('cat /etc/hostname; echo; cat /boot/hostname'), 'kvm-1\nkvm-1');
  assert.equal(await refused(post('/vm/hostname', { hostname: 'a b' })), 'invalid arguments');
  await post('/vm/hostname', { hostname });
  await post('/vm/web-title', { title: '書斎のKVM' });
  assert.deepEqual(await get('/vm/web-title'), { title: '書斎のKVM' });
  await post('/vm/web-title', { title: '' });
  await post('/vm/menubar', { disabledItems: ['wol'] });
  assert.deepEqual(await get('/vm/menubar'), { disabledItems: ['wol'] });
  await post('/vm/menubar', { disabledItems: [] });
});

test('時計', async () => {
  // Debianでtzdataから外された名前も、ページの一覧にある
  for (const timezone of ['America/Godthab', 'Asia/Rangoon', 'Asia/Tokyo', 'Etc/UTC']) {
    await post('/vm/timezone', { timezone });
    assert.deepEqual(await get('/vm/timezone'), { timezone });
  }
  assert.equal(await refused(post('/vm/timezone', { timezone: 'Mars/Base' })), 'invalid timezone');
  assert.equal(
    await refused(post('/vm/timezone', { timezone: '../../etc/passwd' })),
    'invalid timezone'
  );
  // 本体の時計は、つないでいる間、1秒ごとに届く
  const time = Number((await beginning('/vm/time')).replace(/\D/g, ''));
  assert(Math.abs(Date.now() - time) < 2000, time);
  await until(async () => (await get('/vm/time/status')).isSynchronized, '時計が合わない', 30);
  await post('/vm/time/sync');
});

test('再起動とPiKVMへの切り替え', async () => {
  await post('/vm/system/reboot');
  await rebooted();
  assert.equal(await refused(post('/vm/system/pikvm')), 'change the default password first');
  await post('/auth/password', { username: 'admin', password: 'admin' });
  await logIn();
  await post('/vm/system/pikvm');
  await rebooted();
  assert.equal(sh('cat /etc/open-nanokvm-atx/server.txt'), 'pikvm');
  // 起動し直すと、PiKVMに80番と443番のポートを譲る
  sh('systemctl restart nanokvm.service');
  assert(!isActive('nanokvm.service'));
  sh('rm /etc/open-nanokvm-atx/server.txt /etc/kvm/pwd; systemctl start nanokvm.service');
  await until(() => logIn().catch(() => ''), 'サーバーが起動しない');
});

test('ディスクイメージ', async () => {
  const upload = (name, content, chunkIndex = 0, totalChunks = 1) => {
    const form = file(name, content);
    for (const [key, value] of Object.entries({ chunkIndex, chunkSize: 4, totalChunks }))
      form.append(key, value);
    return post('/storage/image/upload', form);
  };
  assert.deepEqual(await get('/storage/image'), { files: null });
  await upload('a b(1).iso', '0123', 0, 2);
  // 途中までのイメージは、一覧に出ない
  assert.deepEqual(await get('/storage/image'), { files: null });
  await upload('a b(1).iso', '45', 1, 2);
  assert.equal(readFileSync('/data/a b_1_.iso', 'latin1'), '012345');
  assert.deepEqual(await get('/storage/image'), { files: ['/data/a b_1_.iso'] });
  const image = { file: '/data/a b_1_.iso' };
  assert.deepEqual(await post('/storage/image/checksum', { ...image, algorithm: 'md5' }), {
    ...image,
    algorithm: 'md5',
    checksum: 'd6a9a933c8aafc51e55ac0662b6e4d4a'
  });
  await post('/storage/image/mount', { ...image, cdrom: true });
  assert.deepEqual(await get('/storage/image/mounted'), { ...image, cdrom: true, readOnly: true });
  await post('/storage/image/mount', { ...image, readOnly: true });
  assert.deepEqual(await get('/storage/image/mounted'), { ...image, cdrom: false, readOnly: true });
  await post('/storage/image/mount', { file: '' });
  assert.deepEqual(await get('/storage/image/mounted'), {
    file: '',
    cdrom: false,
    readOnly: false
  });
  await post('/storage/image/delete', image);
  assert.equal(
    await refused(post('/storage/image/delete', { file: '/data/../etc/kvm/x.iso' })),
    'invalid arguments'
  );
  assert.equal(await refused(upload('notes.txt', '0')), 'not an image (.iso or .img)');
  assert.equal(await refused(upload('b.iso', '45', 1, 2)), 'File operation failed'); // 初めの部分がない
  assert.equal(sh('ls /data'), '');
});

test('イメージのダウンロード', async () => {
  assert.deepEqual(await get('/storage/download/image/enabled'), { enabled: true });
  publish('https://192.0.2.2/a.iso', 'image');
  await post('/storage/download/image', { file: 'https://192.0.2.2/a.iso' });
  await until(() => sh('ls /data') === 'a.iso', 'ダウンロードできない');
  assert.equal(readFileSync('/data/a.iso', 'latin1'), 'image');
  assert.equal((await get('/storage/download/image/status')).status, 'idle');
  await post('/storage/image/delete', { file: '/data/a.iso' });

  // イメージの代わりに断りのページが届いたら、残さない
  publish('https://192.0.2.2/b.iso', (request, response) =>
    response.writeHead(request.method === 'HEAD' ? 200 : 403).end('sign in first')
  );
  await post('/storage/download/image', { file: 'https://192.0.2.2/b.iso' });
  await until(
    async () => (await get('/storage/download/image/status')).status === 'failed',
    '失敗したとわからない'
  );
  assert.equal(sh('ls -A /data'), '');
});

test('ネットワーク', async () => {
  const mac = '02:00:00:00:00:0A';
  const packet = spawn('python3', [
    '-c',
    'import socket; s = socket.socket(17, 3, 0x4208); s.bind(("eth0", 0x842)); print(s.recv(200).hex())'
  ]);
  const magic = new Promise((resolve) =>
    packet.stdout.once('data', (data) => resolve(String(data).trim()))
  );
  await sleep(500);
  await post('/network/wol', { mac });
  assert.match(await magic, /^ffffffffffff.{12}0842f{12}(02000000000a){16}$/);
  assert.deepEqual((await get('/network/wol/mac')).macs, [mac, '']);
  await post('/network/wol/mac/name', { mac, name: '書斎の PC' });
  assert.deepEqual((await get('/network/wol/mac')).macs, [`${mac} 書斎の PC`, '']);
  await api('DELETE', '/network/wol/mac', { mac });
  assert.deepEqual((await get('/network/wol/mac')).macs, ['']);
  assert.equal(await refused(post('/network/wol', { mac: '$(reboot)' })), 'invalid MAC address');

  await post('/network/static-ip', { enabled: true, ip: '192.0.2.1/24' });
  assert.deepEqual(await get('/network/static-ip'), { enabled: true, ip: '192.0.2.1/24' });
  await post('/network/static-ip', { enabled: false, ip: '' });
  assert.deepEqual(await get('/network/static-ip'), { enabled: false, ip: '' });

  // この機種にWi-Fiはない
  assert.deepEqual(await get('/network/wifi'), {
    supported: false,
    apMode: false,
    connected: false,
    wifi: null
  });
  assert.equal(await refused(get('/network/wifi/scan')), 'scan wifi failed');
  assert.equal(
    await refused(post('/network/wifi/connect', { ssid: 'a', password: 'b' })),
    'set wifi failed'
  );
  await post('/network/wifi/disconnect');
});

test('キーボードとマウスの操作', async () => {
  assert.deepEqual(await reported(() => post('/hid/paste', { content: 'aB', langue: 'en' })), [
    ['keys', 0, 4],
    ['keys', 0],
    ['keys', 2, 5],
    ['keys', 0]
  ]);
  assert.equal(
    await refused(post('/hid/paste', { content: 'a'.repeat(1025) })),
    'content too long'
  );

  const keys = [{ code: 'F5', label: 'F5' }];
  await post('/hid/shortcut', { keys });
  const [{ id, ...shortcut }] = (await get('/hid/shortcuts')).shortcuts;
  assert.deepEqual(shortcut, { keys });
  await api('DELETE', '/hid/shortcut', { id });
  assert.deepEqual((await get('/hid/shortcuts')).shortcuts, []);
  await post('/hid/shortcut/leader-key', { key: 'ControlRight' });
  assert.deepEqual(await get('/hid/shortcut/leader-key'), { key: 'ControlRight' });
  await post('/hid/shortcut/leader-key', { key: '' });

  for (const mode of ['hid-only', 'normal']) {
    await post('/hid/mode', { mode });
    assert.deepEqual(await get('/hid/mode'), { mode });
  }
  await post('/hid/reset');
  assert.equal(
    sh('tail -n 3 /run/below/commands'),
    'usbdev.sh hid-only\nusbdev.sh restart\nusbdev.sh restart'
  );
});

test('映像の設定', async () => {
  await post('/stream/mode', { mode: 'mjpeg' });
  await post('/stream/rate-control', { mode: 'cbr' });
  await post('/stream/quality', { quality: 5000 });
  await post('/stream/quality', { quality: 60 });
  await post('/stream/gop', { gop: 60 });
  await post('/stream/fps', { fps: 20 });
  const { vbr, bitrate, quality, gop, fps } = video();
  assert.deepEqual([vbr, bitrate, quality, gop, fps], ['0', '5000', '60', '60', '20']);
  for (const [path, body] of [
    ['mode', { mode: 'av1' }],
    ['rate-control', { mode: 'best' }],
    ['quality', { quality: 20001 }],
    ['gop', { gop: 201 }],
    ['fps', { fps: 121 }]
  ]) {
    assert.equal(await refused(post(`/stream/${path}`, body)), 'invalid arguments', path);
  }
  await post('/stream/rate-control', { mode: 'vbr' });
  await post('/stream/fps', { fps: 0 });
});

test('映像', async () => {
  assert.match(await beginning('/stream/mjpeg'), /Content-Type: image\/jpeg/i);
  // ほかの映像と操作は、WebSocketでつなぐ。ブラウザーで確かめる
  for (const path of [
    'stream/h264/direct',
    'stream/h264/webrtc',
    'stream/h265/direct',
    'stream/h265/webrtc',
    'ws',
    'vm/terminal'
  ]) {
    assert.equal((await raw('GET', `/${path}`)).status, 400, path);
  }
  assert.equal(await refused(get('/vm/terminal/auth')), 'authentication failed');
  assert.equal((await (await raw('GET', '/streamer/local')).json()).ok, true);
});

test('通信の速さ', async () => {
  const headers = { 'X-Time': String(Date.now() * 1e6) };
  assert.equal((await (await raw('GET', '/speed/ping', null, headers)).json()).success, true);
  const data = await (await raw('GET', '/speed/download?size=1000', null, headers)).arrayBuffer();
  assert.equal(data.byteLength, 1000);
  assert.equal((await raw('POST', '/speed/upload', new Blob([data]), headers)).status, 200);
});

test('AIからの操作', async () => {
  assert.deepEqual(await get('/ai/config'), { mcpEnabled: false });
  assert.equal((await post('/ai/config', { mcpEnabled: true })).mcpEnabled, true);
  const { mcpApiKey } = await post('/ai/mcp/key');
  assert.deepEqual(await post('/ai/mcp/key/copy'), { mcpApiKey });
  assert.equal(sh('stat -c %a /etc/kvm/ai.json'), '600');
  const ask = async (key, method, params) => {
    const response = await raw(
      'POST',
      '/mcp',
      { jsonrpc: '2.0', id: 1, method, params },
      {
        Authorization: `Bearer ${key}`,
        Accept: 'application/json, text/event-stream',
        ...(session && { 'Mcp-Session-Id': session })
      }
    );
    session ??= response.headers.get('Mcp-Session-Id');
    return response.ok
      ? JSON.parse(/^data: (.*)$/m.exec(await response.text())[1]).result
      : response.status;
  };
  let session;
  assert.equal(await ask('wrong', 'initialize', {}), 401);
  const start = {
    protocolVersion: '2025-06-18',
    capabilities: {},
    clientInfo: { name: 'test', version: '1' }
  };
  assert.equal(
    (await ask(mcpApiKey, 'initialize', start)).serverInfo.name,
    'nanokvm-remote-control'
  );
  const { tools } = await ask(mcpApiKey, 'tools/list', {});
  assert.deepEqual(tools.map(({ name }) => name).sort(), [
    'click_mouse',
    'move_mouse',
    'press_keys',
    'screenshot',
    'scroll_mouse',
    'type_text'
  ]);
  const use = (name, values) => ask(mcpApiKey, 'tools/call', { name, arguments: values });
  assert.deepEqual(await reported(() => use('press_keys', { keys: ['ControlLeft', 'KeyC'] })), [
    ['keys', 1, 6],
    ['keys', 0]
  ]);
  assert.deepEqual(await reported(() => use('move_mouse', { mode: 'absolute', x: 0.5, y: 1 })), [
    ['point', 0, 16384, 32767, 0]
  ]);
  const { content } = await use('screenshot', {});
  assert.equal(content.find(({ type }) => type === 'image').mimeType, 'image/jpeg');

  await post('/ai/mcp/key/regenerate');
  assert.equal(await use('type_text', { text: 'a' }), 401);
  await post('/ai/config', { mcpEnabled: false });
});

test('Tailscale', async () => {
  const state = async () => (await get('/extensions/tailscale/status')).state;
  const run = (verb) => post(`/extensions/tailscale/${verb}`);
  assert.equal(await state(), 'notInstall');
  assert.equal(await refused(run('install')), 'install failed');
  publishTailscale();
  await run('install');
  await until(async () => (await state()) === 'notLogin', 'tailscaledが動かない');
  assert.deepEqual(await run('login'), { url: 'https://login.tailscale.com/a/0123' });
  await until(async () => (await state()) === 'running', 'ログインできない');
  assert.deepEqual(await get('/extensions/tailscale/status'), {
    state: 'running',
    name: 'kvm',
    ip: '100.64.0.1',
    account: 'example.com'
  });
  for (const [verb, next] of [
    ['down', 'stopped'],
    ['up', 'running'],
    ['stop', 'notRunning'],
    ['start', 'running'],
    ['restart', 'running'],
    ['logout', 'notLogin'],
    ['uninstall', 'notInstall']
  ]) {
    await run(verb);
    await until(async () => (await state()) === next, `${verb}のあと${next}にならない`);
  }
  assert.equal(sh('ls /etc/default/tailscaled /usr/sbin/tailscaled 2>/dev/null || :'), '');
});

test('NanoKVM Admin', async () => {
  const state = async () => (await get('/extensions/kvmadmin/status')).state;
  assert.equal(await state(), 'notInstall');
  for (const [verb, next] of [
    ['install', 'running'],
    ['stop', 'notRunning'],
    ['start', 'running'],
    ['uninstall', 'notInstall']
  ]) {
    await post(`/extensions/kvmadmin/${verb}`);
    await until(async () => (await state()) === next, `${verb}のあと${next}にならない`);
  }
});

test('更新', async () => {
  assert.deepEqual(await get('/application/version'), { current: '0.5.0', latest: '0.5.0' });
  assert.equal(await get('/application/update/status'), null);
  await post('/application/preview', { enable: true });
  assert.deepEqual(await get('/application/preview'), { enabled: true });
  await post('/application/preview', { enable: false });
  await post('/application/update-source', { url: 'https://192.0.2.2/releases/' });
  assert.deepEqual(await get('/application/update-source'), {
    url: 'https://192.0.2.2/releases',
    isOfficial: false,
    enabled: true
  });
  assert.equal(await refused(post('/application/update')), 'update server returned status 404');
  await post('/application/update-source/reset');
  assert.equal((await get('/application/update-source')).isOfficial, true);

  const release = JSON.stringify({ version: '0.6.0', expandedBytes: 1000 });
  const { id, ...job } = await post(
    '/application/update/manual/inspect',
    file('release.tar.gz', release)
  );
  assert.deepEqual(job, { version: '0.6.0', size: release.length, state: 'staged', progress: 0 });
  assert.equal((await get(`/application/update/manual/${id}`)).state, 'staged');
  await api('DELETE', `/application/update/manual/${id}`);
  assert.equal(
    await refused(post('/application/update/manual/confirm', { id })),
    'update job not found'
  );
});

test('AIアシスタント', async () => {
  assert.equal((await raw('GET', '/../assistant/')).status, 502);
  await post('/extensions/assistant/install');
  assert.equal(sh('cat /tmp/requirements.txt'), 'Flask\nFlask-SocketIO\nopenai');
  await post('/extensions/assistant/start');
  assert.equal((await raw('GET', '/../assistant/')).status, 200);
});

test('すべてのAPIを呼んだ', () => {
  const missing = routes.filter(([method, path]) => {
    const pattern = new RegExp(`^${method.replace('Any', '.*')} ${path.replace(/[:*]\w+/, '.*')}$`);
    return ![...called].some((call) => pattern.test(call));
  });
  assert.deepEqual(missing, []);
});
