// PCのブラウザー。本体のページを開いて操作する
import { chromium } from '/usr/local/lib/node_modules/playwright-core/index.mjs';

import { logIn, site, sleep, until } from './kvm.mjs';

const browser = await chromium.launch({
  executablePath: '/usr/bin/chromium',
  // 本体のD-Busにつながると、本体の再起動の知らせで終わってしまう
  env: { ...process.env, DBUS_SYSTEM_BUS_ADDRESS: 'disabled:' },
  ignoreDefaultArgs: ['--disable-popup-blocking'], // 人のブラウザーと同じように止める
  args: ['--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream']
});

/** ページで起きたエラーと、断られたAPI。どのテストも、終わりに空かどうかを見る */
export const errors = [];
// まだ何も決めていない時に断られるもの。コンテナーに、電源ボタンのGPIOとWi-Fiはない
const expected =
  /^\/api\/(vm\/(web-title|menubar|script|gpio)|network\/(wol\/mac|wifi\/scan)): (read|get|open|failed to read|scan)/;

/** ログイン済みの新しいブラウザーで、ページを開く。storageは、ページが覚えている設定。prepareは、開く前にすること */
export async function open(
  path = '/',
  { storage, token, origin = site, prepare, ...options } = {}
) {
  const context = await browser.newContext({
    ignoreHTTPSErrors: true,
    locale: 'en-US',
    viewport: { width: 1280, height: 800 },
    ...options
  });
  context.setDefaultTimeout(15000);
  await context.addCookies([
    { name: 'nano-kvm-token', value: token ?? (await logIn()), url: origin }
  ]);
  const page = await context.newPage();
  page.on('pageerror', (error) => errors.push(String(error)));
  page.on('response', async (response) => {
    // 401なら、ページはログインの画面に変わる
    if (!response.url().includes('/api/') || response.status() === 401) return;
    if (response.request().resourceType() === 'image') return;
    const answer = await response.json().catch(() => null);
    const error = `${new URL(response.url()).pathname}: ${answer?.msg}`;
    if (answer && answer.code !== 0 && !expected.test(error)) errors.push(error);
  });
  const values = {
    'nano-kvm-menu-auto-hide': 'always',
    'nano-kvm-skip-modify-password': JSON.stringify({ value: 'true', expiry: Date.now() + 1e9 }),
    ...storage
  };
  await context.addInitScript((values) => {
    if (sessionStorage.getItem('opened')) return;
    sessionStorage.setItem('opened', 'yes');
    for (const [key, value] of Object.entries(values)) localStorage.setItem(key, value);
  }, values);
  await prepare?.(context);
  await page.goto(origin + path);
  return page;
}

/** H.265を再生できるブラウザーのふりをする。ページの中で動く */
export function pretendH265() {
  const { getCapabilities } = RTCRtpReceiver;
  RTCRtpReceiver.getCapabilities = (kind) => {
    const capabilities = getCapabilities.call(RTCRtpReceiver, kind);
    if (kind === 'video') capabilities.codecs.push({ mimeType: 'video/H265', clockRate: 90000 });
    return capabilities;
  };
  RTCRtpTransceiver.prototype.setCodecPreferences = () => {};

  // 本体とはH.265、ブラウザーとはVP8で話を合わせる。つながるが、絵は出ない
  const { toJSON } = RTCSessionDescription.prototype;
  RTCSessionDescription.prototype.toJSON = function () {
    const { type, sdp } = toJSON.call(this);
    return { type, sdp: sdp.replace('VP8/90000', 'H265/90000') };
  };
  const { setRemoteDescription } = RTCPeerConnection.prototype;
  RTCPeerConnection.prototype.setRemoteDescription = function ({ type, sdp }) {
    return setRemoteDescription.call(this, { type, sdp: sdp.replace('H265/90000', 'VP8/90000') });
  };
}

/** 今の映像を、小さくした画素の並びにする。 */
const picture = (page) =>
  page.evaluate(() => {
    const screen = document.querySelector('#screen');
    const canvas = document.createElement('canvas');
    canvas.width = 64;
    canvas.height = 36;
    const context = canvas.getContext('2d');
    context.drawImage(screen.querySelector('img') ?? screen, 0, 0, 64, 36);
    return context.getImageData(0, 0, 64, 36).data.join();
  });

/** 映像が動いているか */
export async function moves(page) {
  const before = await picture(page).catch(() => '');
  await sleep(150);
  return before && (await picture(page)) !== before;
}
export const untilMoves = (page, seconds) => until(() => moves(page), '映像が動かない', seconds);

/** ログインの画面で、名前とパスワードを入れる。 */
export async function logInOn(page, password = 'admin', username = 'admin') {
  await until(() => page.url().endsWith('#/auth/login'), 'ログインの画面にならない');
  await page.locator('input[type=text]').fill(username);
  await page.locator('input[type=password]').fill(password);
  await page.locator('button[type=submit]').click();
}

/** 名前の前に、アイコンの名前が付いていることがある */
export const button = (area, name) =>
  area.getByRole('button', { name: new RegExp(`^([a-z-]+ )?${name}$`) });
export const see = (area, text) => area.getByText(text).first().waitFor();

const popover = (page) => page.locator('.ant-popover:visible').last();

export async function closeMenu(page) {
  // 映像の外を押す。映像を押すと、PCに届く
  await page.mouse.click(5, 795);
  await popover(page).waitFor({ state: 'hidden' });
}

/** 上のメニューを、アイコンの名前で開く。前に開いたものは閉じる。 */
export async function menu(page, icon) {
  if (await popover(page).count()) await closeMenu(page);
  await page.locator(`svg.lucide-${icon}`).first().click();
  return popover(page);
}

/** メニューの中の、右に開くメニューを開く。 */
export async function submenu(page, icon, name) {
  const item = (await menu(page, icon)).getByText(name, { exact: true });
  await item.hover();
  await page.locator('.ant-popover:visible').nth(1).waitFor();
  return popover(page);
}
