// 画面のページの、すべてのメニューを使う。押したものがPCと本体に届いたかで確かめる。
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { readdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs';
import { afterEach, beforeEach, test } from 'node:test';

import {
  button,
  closeMenu,
  errors,
  menu,
  moves,
  open,
  pretendH265,
  see,
  submenu,
  untilMoves
} from './browser.mjs';
import { edid } from './edid.mjs';
import { publish } from './internet.mjs';
import { get, isActive, post, reported, sh, sleep, until, video } from './kvm.mjs';

const storage = { 'nano-kvm-vide-mode': 'h264-direct' };
let page;
beforeEach(async () => {
  page = await open('/', { storage });
  await untilMoves(page);
});
afterEach(async ({ name, passed }) => {
  if (!passed) await page.screenshot({ path: `/shots/${name}.png` });
  await page.context().close();
  assert.deepEqual(errors.splice(0), []);
});

const dialog = () => page.locator('.ant-modal:visible').last();
const dialogCloses = () => page.locator('.ant-modal-wrap').last().waitFor({ state: 'hidden' });
/** 映像の真ん中を基準にした場所 */
async function at(x = 0.5, y = 0.5) {
  const box = await page.locator('#screen').boundingBox();
  return [box.x + box.width * x, box.y + box.height * y];
}

test('映像の方式', async () => {
  for (const [name, mode, element] of [
    ['MJPEG', 'mjpeg', 'div:has(img)'],
    ['H.264 WebRTC', 'h264-webrtc', 'video'],
    ['H.264 Direct', 'h264-direct', 'canvas']
  ]) {
    await (await submenu(page, 'monitor', 'Video Mode')).getByText(name).click();
    await page.locator(`${element}#screen`).waitFor();
    await untilMoves(page);
    assert.equal(await page.evaluate(() => localStorage.getItem('nano-kvm-vide-mode')), mode);
  }
});

test('EDID', async () => {
  const used = () => readFileSync('/run/below/lt6911_info/edid')[12];
  const list = await submenu(page, 'monitor', 'EDID');
  for (const [size, mark] of [
    ['1440', 0x3f],
    ['30Hz', 0x12],
    ['39Hz', 0x30],
    ['1080', 0x36],
    ['2560', 0x39]
  ]) {
    await list.getByText(size).last().click();
    await until(() => used() === mark, 'EDIDが変わらない');
  }
  writeFileSync('/tmp/mine.bin', edid(0x77));
  await list.locator('input[type=file]').setInputFiles('/tmp/mine.bin');
  await list.getByText('mine').click();
  await until(() => used() === 0x77, '自分のEDIDにならない');
  await list.getByText('mine').hover();
  await list.locator('.lucide-trash2').click();
  await list.getByText('mine').waitFor({ state: 'detached' });
  await list.getByText('2560').click();
  await until(() => used() === 0x39, '元に戻らない');
});

test('画質、拡大、回転', async () => {
  await (await submenu(page, 'monitor', 'Quality')).getByText('High').click();
  await until(() => video().bitrate === '5000', 'ビットレートが変わらない');
  await (await submenu(page, 'monitor', 'Quality')).getByText('Automatic').click();
  await until(() => video().vbr === '1' && video().bitrate === '8000', '自動にならない');

  // 細かい設定は、設定の画面にある。開いている間は、キーがPCに届かない
  await (await menu(page, 'monitor')).getByText('Advanced').click();
  await see(dialog(), 'Bitrate');
  assert.deepEqual(await reported(() => page.keyboard.press('a')), []);
  await dialog().locator('.ant-modal-close').click();
  await dialogCloses();
  assert.equal((await reported(() => page.keyboard.press('a'))).length, 2);

  const size = async () => (await page.locator('#screen').boundingBox()).width;
  const before = await size();
  await (await submenu(page, 'monitor', 'Scale')).getByText('50', { exact: true }).click();
  await until(async () => Math.abs((await size()) - before / 2) < 2, '半分にならない');
  await (await submenu(page, 'monitor', 'Rotation')).getByText('90°').click();
  await until(async () => (await size()) < before / 2, '回らない');
  await closeMenu(page);
  // 右に90度回した映像の左上は、PCの画面の左下
  const [, , x, y] = (await reported(async () => page.mouse.move(...(await at(0.01, 0.01))))).at(
    -1
  );
  assert(x < 700 && y > 32000, `${x} ${y}`);
});

test('音とマイク', async () => {
  await (await submenu(page, 'monitor', 'Video Mode')).getByText('H.264 WebRTC').click();
  await page.locator('video#screen').waitFor();
  await untilMoves(page);
  const slider = (await menu(page, 'volume-x')).locator('.ant-slider');
  await slider.click();
  // 音の高さで、本体からの音だとわかる
  const pitch = () =>
    page.evaluate(async () => {
      const context = new AudioContext();
      const analyser = context.createAnalyser();
      context.createMediaStreamSource(document.querySelector('audio').srcObject).connect(analyser);
      await new Promise((resolve) => setTimeout(resolve, 300));
      const bins = new Uint8Array(analyser.frequencyBinCount);
      analyser.getByteFrequencyData(bins);
      const loudest = bins.indexOf(Math.max(...bins));
      await context.close();
      return bins[loudest] && (loudest * context.sampleRate) / analyser.fftSize;
    });
  await until(async () => Math.abs((await pitch()) - 440) < 30, '音が届かない');
  assert.deepEqual(
    await page.evaluate(() =>
      (({ muted, volume, paused }) => ({ muted, volume, paused }))(document.querySelector('audio'))
    ),
    {
      muted: false,
      volume: 0.5,
      paused: false
    }
  );

  await menu(page, 'mic-off').catch(() => {});
  await button(dialog(), 'Enable').click();
  await page.locator('svg.lucide-mic').waitFor();
  assert.equal((await get('/vm/device/virtual')).isMicEnabled, true);
  await until(
    () => sh('stat -c %s /run/below/microphone 2>/dev/null || echo 0') > 100000,
    'マイクの音がPCに届かない'
  );
  await post('/vm/device/virtual', { device: 'mic' });
});

test('キーボード', async () => {
  const press = async (code) => {
    // 日本語キーボードにしかないキーを、Playwrightは知らない
    const cdp = await page.context().newCDPSession(page);
    for (const type of ['rawKeyDown', 'keyUp'])
      await cdp.send('Input.dispatchKeyEvent', { type, code, key: code });
  };
  assert.deepEqual(await reported(() => page.keyboard.press('Control+Shift+KeyB')), [
    ['keys', 1],
    ['keys', 3],
    ['keys', 3, 5],
    ['keys', 3],
    ['keys', 1],
    ['keys', 0]
  ]);
  for (const [code, value] of Object.entries({
    IntlYen: 137,
    IntlRo: 135,
    Convert: 138,
    NonConvert: 139,
    KanaMode: 136,
    Backquote: 53
  })) {
    assert.deepEqual(
      await reported(() => press(code)),
      [
        ['keys', 0, value],
        ['keys', 0]
      ],
      code
    );
  }
  // 押している間は1回だけ送り、くり返すのはPC。ページから離れたら、離したことにする
  const held = await reported(async () => {
    for (let count = 0; count < 5; count++) await page.keyboard.down('w');
  });
  assert.deepEqual(held, [['keys', 0, 26]]);
  const left = await reported(() => page.evaluate(() => window.dispatchEvent(new Event('blur'))));
  assert.deepEqual(left.at(-1), ['keys', 0]);
});

test('貼り付け', async () => {
  await (await menu(page, 'keyboard')).getByText('Paste').click();
  await dialog().locator('textarea:focus').waitFor();
  const typed = await reported(() => page.keyboard.type('aB'));
  assert.deepEqual(typed, [], '貼り付ける文字を書いている間に、PCに届いた');
  assert.deepEqual(await reported(() => button(dialog(), 'Submit').click(), 400), [
    ['keys', 0, 4],
    ['keys', 0],
    ['keys', 2, 5],
    ['keys', 0]
  ]);
  await dialogCloses();
  assert.equal((await reported(() => page.keyboard.press('a'))).length, 2);
});

test('画面のキーボード', async () => {
  const key = (name) => page.locator(`[data-skbtn="${name}"]`).click();
  await (await menu(page, 'keyboard')).getByText('Keyboard', { exact: true }).click();
  assert.deepEqual(await reported(() => key('KeyA')), [
    ['keys', 0, 4],
    ['keys', 0]
  ]);
  // 修飾キーは、次のキーといっしょに押す
  const combination = await reported(async () => {
    await key('{controlleft}');
    await key('{altleft}');
    await key('{delete}');
  });
  assert(
    combination.some(([, modifiers, code]) => modifiers === 5 && code === 76),
    JSON.stringify(combination)
  );
  assert.deepEqual(combination.at(-1), ['keys', 0]);

  await page.locator('.ant-select').click();
  await page.locator('.ant-select-item-option', { hasText: '日本語' }).click();
  assert.deepEqual(await reported(() => key('IntlYen')), [
    ['keys', 0, 137],
    ['keys', 0]
  ]);
});

test('ショートカット', async () => {
  const run = async (name) =>
    (await submenu(page, 'keyboard', 'Shortcuts'))
      .locator('[data-slot=kbd-group]', { hasText: name })
      .last()
      .click();
  assert.deepEqual(await reported(() => run('Tab')), [
    ['keys', 8],
    ['keys', 8, 43],
    ['keys', 0]
  ]);
  assert.deepEqual(await reported(() => run('Alt')), [
    ['keys', 1],
    ['keys', 5],
    ['keys', 5, 76],
    ['keys', 0]
  ]);

  await (await submenu(page, 'keyboard', 'Shortcuts')).getByText('Custom').click();
  const recorded = await reported(async () => {
    await dialog().locator('input').click();
    await page.keyboard.press('Alt+F4');
  });
  assert.deepEqual(recorded, [], '記録している間に、PCに届いた');
  await button(dialog(), 'Save').click();
  await see(dialog(), 'F4');
  await button(dialog(), 'Close').click();
  await dialogCloses();
  assert.deepEqual(await reported(() => run('F4')), [
    ['keys', 4],
    ['keys', 4, 61],
    ['keys', 0]
  ]);
  await (await submenu(page, 'keyboard', 'Shortcuts')).getByText('Custom').click();
  await dialog().locator('.lucide-trash2').click();
  await dialog().getByText('F4').waitFor({ state: 'detached' });
});

test('リーダーキー', async () => {
  const set = async () => {
    await (await menu(page, 'keyboard')).getByText('Leader Key').click();
    await dialog().getByRole('switch').click();
  };
  await set();
  await dialog().getByText('Right Ctrl').click();
  await button(dialog(), 'Submit').click();
  await dialogCloses();
  // ブラウザーが取ってしまうAlt+Tabを、リーダーキーを押しながら送る
  const sent = await reported(async () => {
    await page.keyboard.down('ControlRight');
    await see(page, 'REC');
    await page.keyboard.press('AltLeft');
    await page.keyboard.press('Tab');
    await sleep(400);
    await page.keyboard.up('ControlRight');
  });
  assert.deepEqual(sent, [
    ['keys', 4],
    ['keys', 4, 43],
    ['keys', 4],
    ['keys', 0]
  ]);
  await set();
  await button(dialog(), 'Submit').click();
  await dialogCloses();
  assert.deepEqual(await reported(() => page.keyboard.press('ControlRight')), [
    ['keys', 16],
    ['keys', 0]
  ]);
});

test('マウス', async () => {
  // 位置は、映像の幅と高さを1とする
  const pointed = async (action) =>
    (await reported(action)).map(([kind, buttons, x, y, wheel]) => [
      kind,
      buttons,
      +(x / 32767).toFixed(1),
      +(y / 32767).toFixed(1),
      wheel
    ]);
  assert.deepEqual(await pointed(async () => page.mouse.move(...(await at(0, 0)))), [
    ['point', 0, 0, 0, 0]
  ]);
  assert.deepEqual(await pointed(async () => page.mouse.move(...(await at(0.999, 0.999)))), [
    ['point', 0, 1, 1, 0]
  ]);
  for (const [name, value] of [
    ['left', 1],
    ['right', 2],
    ['middle', 4]
  ]) {
    assert.deepEqual(
      await pointed(async () => page.mouse.click(...(await at(0.2, 0.7)), { button: name })),
      [
        ['point', 0, 0.2, 0.7, 0],
        ['point', value, 0.2, 0.7, 0],
        ['point', 0, 0.2, 0.7, 0]
      ]
    );
  }
  const wheel = async () =>
    (await reported(() => page.mouse.wheel(0, 100))).map((report) => report.at(-1));
  assert.deepEqual(await wheel(), [-1]);
  await (await submenu(page, 'mouse', 'Wheel direction')).getByText('Scroll down').click();
  await closeMenu(page);
  // 届くのを待たないと、次に数えるものに混ざる
  const back = () => reported(async () => page.mouse.move(...(await at(0.2, 0.7))));
  await back();
  assert.deepEqual(await wheel(), [1]);
  // 遅くすると、続けて回しても1回ずつしか届かない
  await (await submenu(page, 'mouse', 'Wheel speed')).locator('.ant-slider-handle').press('Home');
  await closeMenu(page);
  await back();
  assert.equal(
    (await reported(() => Promise.all([page.mouse.wheel(0, 100), page.mouse.wheel(0, 100)])))
      .length,
    1
  );

  await (await submenu(page, 'mouse', 'Cursor style')).getByText('Hide cursor').click();
  assert.equal(
    await page.locator('#screen').evaluate((screen) => getComputedStyle(screen).cursor),
    'none'
  );

  await (await submenu(page, 'mouse', 'Mouse mode')).getByText('Relative mode').click();
  await closeMenu(page);
  await page.mouse.click(...(await at()));
  await page.waitForFunction(() => document.pointerLockElement);
  await reported(() => page.mouse.move(700, 420));
  assert.deepEqual(await reported(() => page.mouse.move(705, 418)), [['move', 0, 10, -4, 0]]);
  assert.deepEqual(await reported(() => page.mouse.click(705, 418)), [
    ['move', 1, 0, 0, 0],
    ['move', 0, 0, 0, 0]
  ]);
});

test('USBのつなぎ直し', async () => {
  const commands = () => readFileSync('/run/below/commands', 'utf8').trim().split('\n');
  const before = commands().length;
  await (await menu(page, 'mouse')).getByText('Reset HID').click();
  await until(() => commands().length === before + 1, 'つなぎ直さない');
  await until(
    async () => (await reported(() => page.keyboard.press('a'))).length === 2,
    'キーが届かない'
  );
  for (const name of ['Enable HID-Only mode', 'Disable HID-Only mode']) {
    await (await menu(page, 'mouse')).getByText('HID-Only mode').click();
    await button(dialog(), name).click();
    await dialogCloses();
  }
  assert.deepEqual(commands().slice(before), [
    'usbdev.sh restart',
    'usbdev.sh hid-only',
    'usbdev.sh restart'
  ]);
  await until(
    async () => (await reported(() => page.keyboard.press('a'))).length === 2,
    'キーが届かない'
  );
});

test('ディスクイメージ', async () => {
  writeFileSync('/tmp/disk.iso', 'x'.repeat(9 << 20)); // 8 MiBずつ送られる
  await (await menu(page, 'disc')).getByText('Upload Image').click();
  await dialog().locator('input[type=file]').setInputFiles('/tmp/disk.iso');
  await see(dialog(), 'disk.iso');
  assert.equal(statSync('/data/disk.iso').size, 9 << 20);
  // 断られた理由が見え、もう一度選べる
  await page.route('**/api/storage/image/upload?*', (route) =>
    route.fulfill({ json: { code: -4, msg: 'File write failed' } })
  );
  writeFileSync('/tmp/more.iso', 'x');
  await dialog().locator('input[type=file]').setInputFiles('/tmp/more.iso');
  await see(page.locator('.ant-notification'), 'File write failed');
  await dialog().locator('button:not(.ant-btn-loading) .anticon-upload').waitFor();
  assert.deepEqual(errors.splice(0), ['/api/storage/image/upload: File write failed']);
  await button(dialog(), 'Close').click();
  await dialogCloses();

  await (await menu(page, 'disc')).getByText('Mount Image').click();
  const image = dialog().locator('.group', { hasText: 'disk.iso' });
  await image.locator('.lucide-hash').click();
  await page.getByRole('button', { name: 'SHA-256' }).click();
  const calculated = page.locator('.ant-btn-primary', { hasText: 'SHA-256' });
  await calculated.waitFor();
  // 計算の間からマウスを乗せたままだと、値は出ない
  await page.mouse.move(0, 0);
  await calculated.hover();
  await see(page, createHash('sha256').update(readFileSync('/data/disk.iso')).digest('hex'));

  await dialog().getByText('CD ROM').click();
  await image.click();
  await dialog().locator('.lucide-arrow-big-down-dash').waitFor({ state: 'attached' });
  assert.deepEqual(await get('/storage/image/mounted'), {
    file: '/data/disk.iso',
    cdrom: true,
    readOnly: true
  });
  await until(
    async () => (await reported(() => page.keyboard.press('a'))).length === 2,
    'キーが届かない'
  );
  await image.click();
  await dialog().locator('.lucide-arrow-big-up-dash').waitFor({ state: 'attached' });
  assert.equal((await get('/storage/image/mounted')).file, '');

  await image.locator('.lucide-trash2').click();
  await button(dialog(), 'Yes').click();
  await see(dialog(), 'Nothing Found');
});

test('イメージのダウンロード', async () => {
  const download = async (name) => {
    await dialog().locator('input').fill(`https://192.0.2.2/${name}`);
    await button(dialog(), 'Ok').click();
  };
  await (await menu(page, 'disc')).getByText('Download Image').click();
  await sleep(500); // 今の状態を聞き終わる
  publish('https://192.0.2.2/b.iso', async (request, response) => {
    response.writeHead(200, { 'Content-Length': 4 });
    if (request.method === 'HEAD') return response.end();
    response.write('im');
    await sleep(6000);
    response.end('ag');
  });
  await download('b.iso');
  await see(dialog(), 'Downloading (50.00%)');
  await dialog().getByText('Downloading').waitFor({ state: 'hidden' });
  assert.equal(readFileSync('/data/b.iso', 'latin1'), 'imag');
  rmSync('/data/b.iso');

  // 途中で切れたら、失敗したとわかり、使えないイメージは残らない
  publish('https://192.0.2.2/c.iso', (request, response) => {
    response.writeHead(200, { 'Content-Length': 4 });
    if (request.method === 'HEAD') return response.end();
    response.write('im', () => response.destroy());
  });
  await download('c.iso');
  await see(dialog(), 'Failed');
  assert.deepEqual(readdirSync('/data'), []);
  await download('page.html');
  await see(dialog(), 'not an image');
  assert.deepEqual(errors.splice(0), ['/api/storage/download/image: not an image (.iso or .img)']);
});

test('スクリプト', async () => {
  writeFileSync('/tmp/hello world.sh', 'echo "hello $(whoami)"; echo ran >>/run/below/script');
  let list = await menu(page, 'file-json');
  await list.locator('input[type=file]').setInputFiles('/tmp/hello world.sh');
  await list.getByText('hello world.sh').click();
  await button(list, 'Run').click();
  await see(dialog(), 'hello root');
  await button(dialog(), 'Close').click();
  await dialogCloses();
  list = await menu(page, 'file-json');
  await button(list, 'Run Background').click();
  await until(() => readFileSync('/run/below/script', 'utf8') === 'ran\nran\n', '動かない');
  await button(list, 'Delete').click();
  await page.locator('.ant-popconfirm').getByRole('button', { name: 'Yes' }).click();
  await list.getByText('hello world.sh').waitFor({ state: 'detached' });
  assert.deepEqual(readdirSync('/etc/kvm/scripts'), []);
});

test('ターミナル', async () => {
  const opened = page.waitForEvent('popup');
  await (await menu(page, 'square-terminal')).getByText('NanoKVM Terminal').click();
  const terminal = await opened;
  const screen = terminal.locator('.xterm-rows');
  await see(screen, '#');
  await terminal.keyboard.type('echo $((6 * 7)) $(stty size)\n');
  const { rows, columns } = await screen.locator('> div').evaluateAll((lines) => ({
    rows: lines.length,
    columns: Math.round(
      lines[0].getBoundingClientRect().width / (lines[0].getBoundingClientRect().height / 2)
    )
  }));
  assert(columns > 80);
  await see(screen, new RegExp(`^42 ${rows} `));
  await terminal.keyboard.type('exit\n');
  await see(screen, 'The connection was closed.');
  await terminal.close();
});

test('シリアル端末', async () => {
  // 1回目の接続が切れても、同じポートをもう一度使える
  for (const words of ['to the port', 'and back']) {
    await (await menu(page, 'square-terminal')).getByText('Serial Port Terminal').click();
    await dialog().getByText('/dev/ttyS1').click();
    const opened = page.waitForEvent('popup');
    await button(dialog(), 'Ok').click();
    const terminal = await opened;
    const rows = terminal.locator('.xterm-rows');
    await see(rows, 'Terminal ready');
    await terminal.locator('.xterm-screen').click();
    await terminal.keyboard.type(words);
    await see(rows, words);
    // 大きさを変えても、ポートの先に余計な文字を送らない
    await terminal.setViewportSize({ width: 900, height: 700 });
    await sleep(500);
    assert.match(await rows.innerText(), new RegExp(`Terminal ready\\s+${words}\\s*$`));
    await terminal.close();
    await dialogCloses();
  }
  assert.deepEqual(await reported(() => page.keyboard.press('a')), [
    ['keys', 0, 4],
    ['keys', 0]
  ]);
});

test('PCを起こす', async () => {
  const mac = '02:00:00:00:00:0B';
  const list = await menu(page, 'network');
  const input = list.locator('.ant-input').first();
  const typed = await reported(async () => {
    await input.pressSequentially(mac);
    await input.press('Enter');
    await see(list, 'Command sent');
    await see(list, mac);
    await list.locator('.lucide-pencil').click();
    await list.locator('.ant-list input').click();
    await page.keyboard.type('My PC');
    await page.keyboard.press('Enter');
    await see(list, 'My PC');
    // 名前を直しかけて、上の欄に移る
    await list.locator('.lucide-pencil').click();
    await list.locator('.ant-list input').click();
    await input.click();
    await page.keyboard.type('02');
  });
  assert.equal(await input.inputValue(), '02');
  assert.deepEqual(typed, [], 'PCにも届いた');
  await list.locator('.lucide-send').click();
  await see(list, 'Command sent');
  await list.locator('.lucide-trash2').click();
  await list.locator('.ant-list-item').waitFor({ state: 'detached' });
});

test('電源', async () => {
  // コンテナーにGPIOはない。サーバーの側は、Goのテストと仮想マシンで確かめる
  const list = await menu(page, 'power');
  for (const name of ['Reset', 'Power (short click)', 'Power (long click)']) {
    await list.getByText(name).click();
    await see(page, /^The button could not be pressed: operation failed: find atx-/);
    await page.locator('.ant-message-error').waitFor({ state: 'detached' });
  }
  assert.equal(errors.splice(0).length, 3);

  let isOn = false;
  const pressed = [];
  await page.route('**/api/vm/gpio', async (route) => {
    if (route.request().method() === 'POST') pressed.push(route.request().postDataJSON());
    await route.fulfill({ json: { code: 0, msg: 'success', data: { pwr: isOn, hdd: false } } });
  });
  await list.getByText('Reset').click();
  await until(() => pressed.length === 1, '押されない');
  await list.getByText('Power (short click)').click();
  await until(() => pressed.length === 2, '押されない');
  await list.locator('.ant-slider').click();
  await list.getByText('Power (long click)').click();
  await until(() => pressed.length === 3, '押されない');
  await list.getByRole('switch').click();
  await list.getByText('Reset').click();
  await page.locator('.ant-popconfirm').getByRole('button', { name: 'Yes' }).click();
  await until(() => pressed.length === 4, '押されない');
  assert.deepEqual(pressed, [
    { type: 'reset', duration: 800 },
    { type: 'power', duration: 800 },
    { type: 'power', duration: 16000 },
    { type: 'reset', duration: 800 }
  ]);
  isOn = true;
  await page.locator('.text-green-600 .lucide-power').waitFor();
});

test('メニューバー', async () => {
  await page.locator('.lucide-maximize').click();
  await page.waitForFunction(() => document.fullscreenElement);
  await page.locator('.lucide-minimize').click();
  await page.waitForFunction(() => !document.fullscreenElement);
  await page.locator('.lucide-x').click();
  await page.locator('.lucide-monitor').waitFor({ state: 'hidden' });
  await page.locator('.lucide-chevron-right').click();
  await page.locator('.lucide-monitor').waitFor();
  // つかんで動かせる
  const place = async () => (await page.locator('.lucide-monitor').boundingBox()).x;
  const before = await place();
  await page.mouse.move(
    ...(await page
      .locator('strong')
      .first()
      .boundingBox()
      .then(({ x, y }) => [x + 8, y + 8]))
  );
  await page.mouse.down();
  await page.mouse.move(200, 300, { steps: 5 });
  await page.mouse.up();
  assert(before - (await place()) > 100);
});

test('H.265の入口', async () => {
  let modes = await submenu(page, 'monitor', 'Video Mode');
  await modes.getByText('H.265 Direct').click();
  await see(dialog(), 'The current browser does not support H.265!');
  await button(dialog(), 'OK').click();
  await dialogCloses();

  await page.context().addInitScript(pretendH265);
  await page.reload();
  modes = await submenu(page, 'monitor', 'Video Mode');
  await modes.getByText('H.265 Direct').click();
  await see(dialog(), 'patent licensing fees');
  await button(dialog(), 'OK').click();
  await dialogCloses();
  // 公式のページでは、この要素を消した人だけがH.265を選べる
  modes = await submenu(page, 'monitor', 'Video Mode');
  await modes.locator('[id="disable-H.265"]').evaluate((mark) => mark.remove());
  const stream = page.waitForEvent('websocket', (socket) =>
    socket.url().endsWith('/api/stream/h265/direct')
  );
  await modes.getByText('H.265 Direct').click();
  await (await stream).waitForEvent('framereceived');
});

/** 映像の方式を変えて、開き直す。 */
async function use(mode) {
  await page.evaluate((mode) => localStorage.setItem('nano-kvm-vide-mode', mode), mode);
  await page.reload();
  await untilMoves(page);
}

test('初めに出る知らせ', async () => {
  await page.context().close();
  page = await open('/', {
    storage: { ...storage, 'nano-kvm-skip-modify-password': '' },
    userAgent: 'Mozilla/5.0 (X11; Linux x86_64; rv:140.0) Gecko/20100101 Firefox/140.0',
    prepare: (context) =>
      context.addInitScript(() => {
        delete Navigator.prototype.userAgentData;
      })
  });
  const notice = page.locator('.ant-notification-notice');
  await see(notice, 'please change the password');
  await notice
    .filter({ hasText: 'Browser Recommendation' })
    .locator('.ant-notification-notice-close')
    .click();
  await page.reload();
  await see(notice, 'please change the password');
  assert.equal(await notice.count(), 1);
  await button(notice, 'Ok').click();
  await until(() => page.url().endsWith('#/auth/password'), 'パスワードの画面にならない');
});

test('信号のないPC', async (t) => {
  const flag = '/run/below/no-signal';
  t.after(() => rmSync(flag, { force: true }));
  // 公式のページでは、信号がないと知らせるのはWebRTCだけ
  for (const mode of ['h264-direct', 'mjpeg', 'h264-webrtc']) {
    await use(mode);
    writeFileSync(flag, '');
    if (mode === 'h264-webrtc') await see(page, 'HDMI no signal');
    await until(async () => !(await moves(page)), '映像が止まらない');
    rmSync(flag);
    await untilMoves(page);
  }
  await page.getByText('HDMI no signal').waitFor({ state: 'detached' });
});

test('2人で使う', async () => {
  const token = (await page.context().cookies()).find(
    ({ name }) => name === 'nano-kvm-token'
  ).value;
  const other = await open('/', { storage, token });
  await untilMoves(other);
  assert.deepEqual(await reported(() => page.keyboard.press('a')), [
    ['keys', 0, 4],
    ['keys', 0]
  ]);
  assert.deepEqual(await reported(() => other.keyboard.down('b')), [['keys', 0, 5]]);
  // 押したままいなくなっても、押したままにならない
  assert.deepEqual(await reported(() => other.context().close()), [['keys', 0]]);
  await untilMoves(page);

  // 映像の方式は1つだけ。後から選んだ人のものになる
  await use('h264-webrtc');
  const mjpeg = await open('/', { storage: { 'nano-kvm-vide-mode': 'mjpeg' }, token });
  await untilMoves(mjpeg);
  await see(page, 'Play paused. Another video mode is playing.');
  await mjpeg.context().close();
  await page.reload();
  await untilMoves(page);
});

/** 指で操作する機器で、開き直す。 */
async function openOnPhone() {
  await page.context().close();
  page = await open('/', {
    storage,
    hasTouch: true,
    isMobile: true,
    viewport: { width: 900, height: 420 }
  });
  await untilMoves(page);
  return page.context().newCDPSession(page);
}
const key = (code, modifier = 0) => [
  ['keys', modifier, code],
  ['keys', 0]
];

test('スマートフォンのキーボード', async () => {
  const phone = await openOnPhone();
  await page.locator('.lucide-smartphone').tap();
  const bar = page.locator('.fixed', { has: button(page, 'Esc') });
  const type = (text) => reported(() => phone.send('Input.insertText', { text }));

  assert.deepEqual(await type('aB@'), [...key(4), ...key(5, 2), ...key(31, 2)]);
  await button(bar, 'US').tap();
  assert.deepEqual(await type('@'), key(47));
  assert.deepEqual(await reported(() => page.keyboard.press('Backspace')), key(42));
  // PCは10msごとに読む。本体は、読まれるのを8msしか待たないので、続けて送ると抜ける
  const start = performance.now();
  assert.equal((await type('0123456789')).length, 20);
  assert(performance.now() - start > 19 * 20 + 200, '間を空けずに送った');

  assert.deepEqual(await reported(() => button(bar, 'Esc').tap()), key(41));
  await button(bar, 'Ctrl').tap();
  assert.deepEqual(await type('cc'), [...key(6, 1), ...key(6)]);
  assert.deepEqual(await reported(() => button(bar, '半/全').tap()), key(53));

  // 日本語は、変換が決まってから、文字の番号(Ctrl+Shift+U、6f22、空白)で送る。「あ」で切ると、送らずに知らせる
  const compose = () =>
    phone.send('Input.imeSetComposition', { text: 'かん', selectionStart: 2, selectionEnd: 2 });
  assert.deepEqual(await reported(compose), []);
  const number = [35, 9, 31, 31].flatMap((code) => key(code));
  assert.deepEqual(await type('漢'), [...key(24, 3), ...number, ...key(44)]);
  await bar.getByRole('button', { name: 'Send other characters as they are' }).tap();
  assert.deepEqual(await type('漢'), []);
  await see(bar, 'Characters without a key were not sent.');

  await page.locator('.lucide-smartphone').tap();
  await bar.waitFor({ state: 'detached' });
});

test('指での操作', async () => {
  const phone = await openOnPhone();
  const touch = (type, ...points) =>
    phone.send('Input.dispatchTouchEvent', {
      type,
      touchPoints: points.map(([x, y]) => ({ x, y }))
    });
  const center = await at();
  const buttons = async (action) =>
    (await reported(action)).map(([, buttons, , , wheel]) => [buttons, wheel]);

  const tap = async (hold = 0) => {
    await touch('touchStart', center);
    await sleep(hold);
    await touch('touchEnd');
  };
  assert.deepEqual(await buttons(tap), [
    [0, 0],
    [1, 0],
    [0, 0]
  ]);
  assert.deepEqual(await buttons(() => tap(1000)), [
    [0, 0],
    [2, 0],
    [0, 0]
  ]);
  // 横長の映像を正方形に収め、上下の余白から始めた操作を確かめる。
  const square = await page.addStyleTag({
    content: '#screen { width: 400px; height: 400px; min-width: 0; }'
  });
  for (const y of [0.1, 0.9]) {
    const margin = await at(0.25, y);
    assert.deepEqual(await buttons(async () => {
      await touch('touchStart', margin);
      await touch('touchEnd');
    }), []);
    const clicks = await buttons(() => page.mouse.click(...margin));
    assert(clicks.every(([pressed]) => !pressed), '余白をクリックした');
  }
  await square.evaluate((element) => element.remove());
  const [x, y] = center;
  const drag = await buttons(async () => {
    await touch('touchStart', center);
    for (const step of [20, 40]) await touch('touchMove', [x + step, y]);
    await touch('touchEnd');
  });
  assert.deepEqual(
    [drag[0], drag[1], drag.at(-1)],
    [
      [0, 0],
      [1, 0],
      [0, 0]
    ]
  );
  const scroll = await buttons(async () => {
    await touch('touchStart', center, [x + 50, y]);
    await touch('touchMove', [x, y + 30], [x + 50, y + 30]);
    await touch('touchEnd');
  });
  assert.deepEqual(scroll.filter(([, wheel]) => wheel).length, 1);
});
