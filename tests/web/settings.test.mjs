// ページの設定を、すべて変えてみる。本体のファイルとコマンドで確かめる。
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { existsSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { afterEach, beforeEach, test } from 'node:test';

import { button, errors, logInOn, open, see, untilMoves } from './browser.mjs';
import { publish, publishTailscale } from './internet.mjs';
import {
  get,
  isActive,
  post,
  read,
  rebooted,
  restartServer,
  sh,
  sleep,
  until,
  video
} from './kvm.mjs';

let page;
beforeEach(async () => {
  page = await open('/', { storage: { 'nano-kvm-vide-mode': 'h264-direct' } });
  await untilMoves(page);
});
afterEach(async ({ name, passed }) => {
  if (!passed) await page.screenshot({ path: `/shots/${name}.png` });
  await page.context().close();
  assert.deepEqual(errors.splice(0), []);
});

/** 設定の画面を、タブの名前で開く。 */
async function settings(tab) {
  if (!(await page.locator('.ant-modal:visible').count()))
    await page.locator('.lucide-settings').click();
  const window = page.locator('.ant-modal-content');
  await window.locator('.cursor-pointer.select-none').getByText(tab, { exact: true }).click();
  return window.locator('[data-radix-scroll-area-viewport]');
}
/** 見出しと同じ行の、スイッチや欄 */
const row = (area, title, control) =>
  area
    .locator('.justify-between', { has: page.getByText(title, { exact: true }) })
    .last()
    .locator(control);
/** 一覧から選ぶ。長い一覧は、見えるところまで送る。 */
async function choose(area, title, name) {
  await row(area, title, '.ant-select').click();
  const list = page.locator('.ant-select-dropdown:visible:not(.ant-slide-up-leave)');
  const option = list.locator('.ant-select-item-option', { hasText: name });
  await list.hover();
  await until(async () => {
    if (await option.isVisible()) return true;
    await page.mouse.wheel(0, 200);
  }, `${name}がない`);
  await option.click();
}
const confirm = () =>
  page
    .locator('.ant-popconfirm:visible:not(.ant-zoom-big-leave)')
    .getByRole('button', { name: 'Yes' })
    .click();

test('本体の情報と名前', async () => {
  const about = await settings('About NanoKVM');
  for (const text of ['192.0.2.1', '0.5.0', '0123456789abcdef']) await see(about, text);
  await about.locator('.lucide-clipboard-pen').click();
  await about.locator('input').fill('kvm_1');
  await about.locator('.anticon-check').click();
  await about.locator('.ant-input-status-error').waitFor();
  assert.deepEqual(errors.splice(0), ['/api/vm/hostname: invalid arguments']);
  await about.locator('input').fill('kvm-1');
  await about.locator('.anticon-check').click();
  await see(about, 'kvm-1');
  await see(about, 'Reboot to apply');
  assert.equal(read('/etc/hostname'), 'kvm-1');
});

test('言葉と見た目', async () => {
  const look = await settings('Appearance');
  await look.locator('input[placeholder=NanoKVM]').fill('書斎のPC');
  await look.locator('input[placeholder=NanoKVM]').press('Enter');
  await until(async () => (await page.title()).includes('書斎のPC'), '見出しが変わらない');
  await row(look, 'Power', '[role=switch]').click();
  await row(look, 'Power', '[aria-checked=false]').waitFor();
  await look.getByText('Auto hide').click();
  await choose(look, 'Language', '日本語');
  await see(page, 'NanoKVMについて');
  await page.reload();
  await until(async () => (await page.title()).includes('書斎のPC'), '見出しを覚えていない');
  await page.locator('.lucide-settings').waitFor();
  assert.equal(await page.locator('.lucide-power').count(), 0);
  // 使わないでいると、メニューが隠れる
  await page.mouse.move(640, 700);
  await until(
    async () => (await page.locator('.lucide-settings').boundingBox()).y < 0,
    'メニューが隠れない'
  );
  sh('rm /etc/kvm/menubar /etc/kvm/web-title');
});

test('映像', async () => {
  let screen = await settings('Screen');
  for (const [mode, vbr, bitrate] of [
    ['CBR', '0', '5000'],
    ['VBR', '1', '8000']
  ]) {
    await screen.getByText(mode).click();
    await until(() => video().vbr === vbr && video().bitrate === bitrate, `${mode}にならない`);
  }
  for (const [title, end, name, value] of [
    ['Bitrate', 'End', 'bitrate', '20000'],
    ['GOP', 'Home', 'gop', '1'],
    ['FPS', 'End', 'fps', '120']
  ]) {
    await row(screen, title, '.ant-slider-handle').press(end);
    await until(() => video()[name] === value, `${title}が変わらない`);
  }
  await choose(screen, 'EDID', '1920');
  await until(() => readFileSync('/run/below/lt6911_info/edid')[12] === 0x36, 'EDIDが変わらない');
  const { width } = await page.locator('#screen').boundingBox();
  await row(screen, 'Scale', '.ant-slider-handle').press('Home');
  await until(
    async () => Math.abs((await page.locator('#screen').boundingBox()).width - width / 2) < 2,
    '半分にならない'
  );
  const reopened = page.waitForEvent('domcontentloaded'); // 方式を変えた0.5秒後に、ページが自分で開き直す
  await choose(screen, 'Video Mode', 'MJPEG');
  await reopened;
  await page.locator('div#screen img').waitFor();
  await untilMoves(page);
  screen = await settings('Screen');
  await row(screen, 'Quality', '.ant-slider-handle').press('Home');
  await until(() => video().quality === '1', '画質が変わらない');
  const saved = () => JSON.parse(localStorage.getItem('nano-kvm-video-parameters')).quality;
  await until(async () => (await page.evaluate(saved)) === 1, '画質を保存しない');
  // 設定は覚えていて、開き直すと、また本体に伝わる
  writeFileSync('/run/below/video', '');
  await page.reload();
  await until(() => video().fps === '120' && video().quality === '1', '覚えていない');
  await restartServer();
});

test('AIからの操作', async () => {
  const ai = await settings('AI');
  await row(ai, 'MCP Service', '[role=switch]').click();
  await see(ai, 'https://192.0.2.1/api/mcp');
  await ai.getByRole('button', { name: 'Show API key' }).click();
  const { mcpApiKey } = await post('/ai/mcp/key');
  await see(page, mcpApiKey);
  await page.locator('.ant-modal-confirm').getByRole('button', { name: 'Close' }).click();
  await ai.getByRole('button', { name: 'Regenerate' }).click();
  await page.locator('.ant-modal-confirm').getByRole('button', { name: 'Regenerate' }).click();
  await see(page, 'regenerated');
  assert.notEqual((await post('/ai/mcp/key')).mcpApiKey, mcpApiKey);
  await row(ai, 'MCP Service', '[role=switch]').click();
  await ai.getByText('/api/mcp').waitFor({ state: 'detached' });
});

test('機器', async () => {
  const device = await settings('Device');
  const chip = '/run/below/lt6911_info';
  const isOn = async (title) =>
    (await row(device, title, '[role=switch]').getAttribute('aria-checked')) === 'true';
  for (const [title, state] of [
    ['SSH', () => isActive('ssh.service')],
    ['mDNS', () => isActive('avahi-daemon.service')],
    ['HDMI', () => read(`${chip}/power`) === 'on'],
    ['HDMI Passthrough', () => read(`${chip}/loopout_power`) === 'on'],
    ['Virtual Network', () => existsSync('/boot/usb.ncm')],
    ['Virtual Mic', () => existsSync('/boot/usb.uac2')]
  ]) {
    await sleep(300);
    const before = state();
    assert.equal(await isOn(title), before, title);
    for (const next of [!before, before]) {
      await row(device, title, '[role=switch]').click();
      await until(() => state() === next, `${title}が切り替わらない`);
      await until(async () => (await isOn(title)) === next, `${title}の表示が変わらない`);
    }
  }

  // eMMCの領域は、初めて使う時に作る。消えるものがあるので、確かめてから
  const create = async () => {
    await row(device, 'Virtual Disk', '[role=switch]').click();
    await page
      .locator('.ant-modal', { hasText: 'Warning' })
      .getByRole('button', { name: 'Yes' })
      .click();
  };
  const refusal = 'failed to create emmc image: 空きが足りない';
  writeFileSync('/run/below/refusal', '空きが足りない');
  await create();
  await see(page, `The virtual disk could not be switched: ${refusal}`);
  assert.deepEqual(errors.splice(0), [`/api/vm/device/virtual: ${refusal}`]);
  rmSync('/run/below/refusal');
  await create();
  await until(() => existsSync('/boot/usb.disk1.emmc'), 'ディスクが出ない');
  await row(device, 'Virtual Disk', '[role=switch][aria-checked=true]').click();
  await until(() => !existsSync('/boot/usb.disk1.emmc'), 'ディスクが消えない');
  sh('rm -f /exfat.img');

  await choose(device, 'OLED', 'Never');
  await until(async () => (await get('/vm/oled')).sleep === 0, '画面の時間が変わらない');
  await row(device, 'Mouse Jiggler', '[role=switch]').click();
  await until(() => read('/etc/kvm/mouse-jiggler') === 'relative', '動き出さない');
  await choose(device, 'Mouse Jiggler', 'Absolute mode');
  await until(() => read('/etc/kvm/mouse-jiggler') === 'absolute', '動き方が変わらない');
  await choose(device, 'Mouse Jiggler', 'Disable');
  await until(() => !existsSync('/etc/kvm/mouse-jiggler'), '止まらない');
});

test('時計', async () => {
  const device = await settings('Device');
  await see(device, /at \d\d:\d\d:\d\d/);
  await choose(device, 'Time zone', 'Tokyo');
  await until(() => sh('readlink /etc/localtime').endsWith('Asia/Tokyo'), '時間帯が変わらない');
  await device.getByText('12H').click();
  await see(device, /at \d+:\d\d:\d\d [AP]M/);
  assert.equal((await get('/vm/lcd/time/format')).format, '12h');
  await device.getByText('24H').click();
  await button(device, 'Sync now').click();
  await see(device, 'Last synchronization');
});

test('省電力と固定アドレス', async () => {
  const device = await settings('Device');
  await device.getByText('Advanced Settings').click();
  await row(device, 'Low Power Mode', '[role=switch]').click();
  await button(page.locator('.ant-modal', { hasText: 'Tips' }).last(), 'Ok').click();
  await until(() => isActive('kvm-sleep.service'), '省電力にならない');
  await until(
    async () =>
      (await row(device, 'Low Power Mode', '[role=switch]').getAttribute('aria-checked')) ===
      'true',
    '表示が変わらない'
  );
  await row(device, 'Low Power Mode', '[role=switch]').click();
  await until(() => !isActive('kvm-sleep.service'), '省電力が終わらない');

  await button(device, 'Config').click();
  const window = page.locator('.ant-modal').last();
  await window.getByRole('switch').click();
  await window.locator('textarea').fill('192.0.2.1');
  await button(window, 'Ok').click();
  await see(window, 'IP address format is invalid.');
  await window.locator('textarea').fill('192.0.2.1/24 192.0.2.2');
  await button(window, 'Ok').click();
  await until(
    () => existsSync('/boot/eth.nodhcp') && read('/boot/eth.nodhcp') === '192.0.2.1/24 192.0.2.2',
    '固定にならない'
  );
  await until(() => read('/sys/class/net/eth0/operstate') === 'up', 'つながらない');
  rmSync('/boot/eth.nodhcp');
});

test('再起動', async () => {
  await button(await settings('Device'), 'Reboot').click();
  await confirm();
  await rebooted();
  sh('systemctl restart nanokvm.service');
  // 起動すると、ページは自分でログインの画面に変わる
  await logInOn(page);
  await untilMoves(page);
});

test('Tailscale', async () => {
  let tailscale = await settings('Tailscale');
  const state = (name) =>
    until(() => read('/var/lib/tailscale/state') === name, `${name}にならない`);
  await button(tailscale, 'Install').click();
  await see(tailscale, 'Install failed');
  await see(tailscale, 'Upload tailscaled to NanoKVM directory /usr/sbin/');
  assert.deepEqual(errors.splice(0), ['/api/extensions/tailscale/install: install failed']);

  publishTailscale();
  await settings('Account');
  tailscale = await settings('Tailscale');
  await button(tailscale, 'Install').click();
  await button(tailscale, 'Login').click();
  await tailscale.getByRole('link', { name: 'https://login.tailscale.com/a/0123' }).waitFor();
  await state('Running');
  await button(tailscale, 'Login Success').click();
  for (const text of ['kvm', '100.64.0.1', 'example.com']) await see(tailscale, text);

  await tailscale.getByRole('switch').click();
  await state('Stopped');
  await tailscale.getByRole('switch', { checked: false }).click();
  await state('Running');
  const start = () => sh('systemctl show -p InvocationID tailscaled.service');
  const first = start();
  await tailscale.locator('.lucide-rotate-cw').click();
  await confirm();
  await until(() => start() !== first, '再起動しない');
  await tailscale.locator('.lucide-rotate-cw').waitFor();
  await tailscale.locator('.lucide-circle-stop').click();
  await confirm();
  await button(tailscale, 'Start').click();
  assert(isActive('tailscaled.service'));
  await button(tailscale, 'Logout').click();
  await confirm();
  await button(tailscale, 'Login').waitFor();
  await tailscale.locator('.lucide-ellipsis').click();
  await page.locator('.ant-popover:visible').getByText('Uninstall Tailscale').click();
  await button(page.locator('.ant-modal', { hasText: 'Are you sure' }).last(), 'Yes').click();
  await button(tailscale, 'Install').waitFor();
  assert(!existsSync('/usr/sbin/tailscaled'));
});

const releases = 'https://github.com/ponzu07/open-nanokvm-atx/releases/latest/download';
// リリースを入れるプログラムの代わりは、ファイルの中身を、そのままリリースの説明として読む
const release = JSON.stringify({ version: '0.6.0', expandedBytes: 1000 });
const releaseName = 'open-nanokvm-atx_0.6.0.tar.gz';
const manifest = JSON.stringify({
  version: '0.6.0',
  name: releaseName,
  sha512: createHash('sha512').update(release).digest('base64')
});

const upload = (update) =>
  update.locator('input[type=file]').setInputFiles({
    name: releaseName,
    mimeType: 'application/gzip',
    buffer: Buffer.from(release)
  });

test('更新を断られた理由', async () => {
  const refuse = (reason) => writeFileSync('/run/below/refusal', reason);
  const update = await settings('Check for Updates');
  refuse('パッケージに署名がない');
  await upload(update);
  await see(page, 'Failed to inspect the update package. パッケージに署名がない');
  rmSync('/run/below/refusal');
  assert.deepEqual(errors.splice(0), [
    '/api/application/update/manual/inspect: パッケージに署名がない'
  ]);

  await upload(update);
  const window = page.locator('.ant-modal', { hasText: 'Install update package?' }).last();
  await see(window, 'Target version: 0.6.0');
  refuse('空きが足りない');
  await button(window, 'Install Update').click();
  await see(update, 'Update failed. Please retry. 空きが足りない');
  rmSync('/run/below/refusal');
});

test('更新', async () => {
  publish(`${releases}/open-nanokvm-atx.json`, manifest);
  publish(`${releases}/${releaseName}`, release);
  const answer = (running, confirmed) =>
    writeFileSync(
      '/run/below/status',
      JSON.stringify({
        running,
        releases: [
          { version: '0.5.0', confirmed: true },
          { version: '0.6.0', confirmed }
        ]
      })
    );
  /** 再起動して、runningが動いたことにする。 */
  const restart = async (running) => {
    await rebooted();
    assert.equal(read('/run/below/release'), release);
    writeFileSync('/run/below/boot_id', String(Math.random()));
    writeFileSync('/run/open-nanokvm-atx/login', '');
    writeFileSync('/kvmapp/version', running);
    answer(running, false);
    sh('rm /run/below/release; systemctl restart nanokvm.service');
    await logInOn(page);
    await until(() => read('/run/open-nanokvm-atx/login') === '1', 'ログインを見張りに知らせない');
    await untilMoves(page);
    return settings('Check for Updates');
  };

  let update = await settings('Check for Updates');
  await see(update, '0.5.0 -> 0.6.0');
  await button(update, 'Confirm').click();
  await see(update, 'Log in again within 15 minutes');
  update = await restart('0.5.0');
  await see(update, 'Version 0.6.0 did not start, or nobody logged in');

  await upload(update);
  const window = page.locator('.ant-modal', { hasText: 'Install update package?' }).last();
  await see(window, 'Target version: 0.6.0');
  await button(window, 'Install Update').click();
  update = await restart('0.6.0');
  await see(update, 'Log in again within 15 minutes');
  answer('0.6.0', true);
  await button(update, 'Refresh Page').click();
  update = await settings('Check for Updates');
  await see(update, 'You already have the latest version.');
  await see(update, '0.6.0');
  writeFileSync('/kvmapp/version', '0.5.0');
});

test('更新の入手先', async () => {
  const update = await settings('Check for Updates');
  const source = update.locator('input:not([type=file])');
  await source.fill('ftp://192.0.2.2');
  await button(update, 'Save').click();
  await see(update, 'Enter an HTTP(S) update server root');
  await source.fill('https://192.0.2.2/releases');
  await button(update, 'Save').click();
  await button(page.locator('.ant-modal:visible').last(), 'Use Custom Server').click();
  await see(update, 'Update source changed.');
  await button(update, 'Check for Updates').click();
  await see(update, 'Get version failed');
  assert.deepEqual(errors.splice(0), ['/api/application/version: failed to query update source']);
  await button(update, 'Restore Official Source').click();
  await button(page.locator('.ant-modal:visible').last(), 'Restore Official Source').click();
  await see(page, 'Official update server restored.');
  const preview = row(update, 'Preview Updates', '[role=switch]');
  await preview.click();
  await until(async () => (await get('/application/preview')).enabled, 'プレビューにならない');
  await preview.click();
  await until(async () => !(await get('/application/preview')).enabled, 'プレビューのまま');
});

test('NanoKVM Admin', async () => {
  let account = await settings('Account');
  await button(account, 'Install').click();
  const request = page
    .context()
    .waitForEvent('request', (request) => request.url() === 'https://192.0.2.1:8999/');
  await button(account, 'Open').click();
  await request;
  sh('systemctl stop kvmadmin.service');
  await settings('Tailscale');
  account = await settings('Account');
  await button(account, 'Run').click();
  await button(account, 'Open').waitFor();
  assert(isActive('kvmadmin.service'));
  await button(account, 'Uninstall').click();
  await confirm();
  await button(account, 'Install').waitFor();
  assert(!isActive('kvmadmin.service'));
});

test('アカウントとPiKVM', async () => {
  const toPikvm = async () => {
    await button(await settings('About NanoKVM'), 'Switch to PiKVM').click();
    const window = page.locator('.ant-modal', { hasText: 'Attention' }).last();
    await button(window, 'Confirm').click();
    return window;
  };
  // PiKVMにも同じパスワードで入るので、初めのままでは切り替わらない
  const window = await toPikvm();
  await see(window, 'Change the default password first.');
  assert.deepEqual(errors.splice(0), ['/api/vm/system/pikvm: change the default password first']);
  await window.locator('.ant-modal-close').click();

  await button(await settings('Account'), 'Change').click();
  await page.waitForURL(/#\/auth\/password/);
  for (const [first, second, message] of [
    ["it's", "it's", 'Password contains illegal characters'],
    ['Secret 1', 'Secret 2', 'Passwords do not match']
  ]) {
    await page.getByPlaceholder('Username').fill('owner');
    await page.getByPlaceholder('Password', { exact: true }).fill(first);
    await page.getByPlaceholder('Please enter password again').fill(second);
    await button(page, 'Ok').click();
    await see(page, message);
  }
  await page.getByPlaceholder('Please enter password again').fill('Secret 1');
  await button(page, 'Ok').click();

  await logInOn(page, 'admin');
  await see(page, 'Invalid username or password');
  assert.deepEqual(errors.splice(0), ['/api/auth/login: invalid username or password']);
  await page.getByText('Forgot Password').click();
  await see(page, 'admin/admin');
  await button(page, 'Ok').click();
  await logInOn(page, 'Secret 1', 'owner');
  await untilMoves(page);
  await see(await settings('Account'), 'owner');

  await button(page, 'Logout').click();
  await confirm();
  await logInOn(page, 'Secret 1', 'owner');
  await untilMoves(page);
  await toPikvm();
  await rebooted();
  assert.equal(read('/etc/open-nanokvm-atx/server.txt'), 'pikvm');
  sh('rm /etc/open-nanokvm-atx/server.txt /etc/kvm/pwd');
  await restartServer();
});
