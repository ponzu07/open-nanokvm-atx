// 切れた接続を、ページが自分でつなぎ直す。その時の決まり(待つ時間、見ている間だけ、遅い人の扱い)も試す。
import assert from 'node:assert/strict';
import { rmSync, writeFileSync } from 'node:fs';
import { afterEach, test } from 'node:test';

import { errors, moves, open, pretendH265, untilMoves } from './browser.mjs';
import { read, reported, restartServer, sh, sleep, until, video } from './kvm.mjs';
import { count, cut, origin, requests, silence, slowDown } from './proxy.mjs';

const input = /^\/api\/ws/;
const picture = /^\/api\/stream\/(h26|mjpeg)/;
const modes = ['h264-webrtc', 'h264-direct', 'mjpeg', 'h265-webrtc', 'h265-direct'];
/** 試すためのChromiumはH.265を再生できないので、つなぎ直すところまでを見る */
const isShown = (mode) => !mode.startsWith('h265');

let page;
const start = async (mode, options) => {
  page = await open('/', { origin, storage: { 'nano-kvm-vide-mode': mode }, ...options });
  if (isShown(mode)) await untilMoves(page);
  else await until(() => count(picture) === 1, '映像につながない');
};
const notice = () => page.locator('.ant-spin-text', { hasText: 'Trying again' });
const isWorking = async () => {
  await untilMoves(page);
  await notice().waitFor({ state: 'hidden' });
  assert.deepEqual(await reported(() => page.keyboard.press('a')), [
    ['keys', 0, 4],
    ['keys', 0]
  ]);
};
afterEach(async ({ name, passed }) => {
  if (!passed) await page.screenshot({ path: `/shots/${name}.png` });
  await Promise.all(
    page
      .context()
      .browser()
      .contexts()
      .map((context) => context.close())
  );
  slowDown(/^$/);
  assert.deepEqual(errors.splice(0), []);
});

/** ページの時計で動くようにする。ページの時計だけを、passで進められる */
const withClock = { prepare: (context) => context.clock.install() };
const pass = async (ms) => {
  // 本体の答えと映像が間に合うように、少しずつ
  for (let left = ms; left > 0; left -= 2000) {
    await page.clock.runFor(Math.min(left, 2000));
    await sleep(100);
  }
};

for (const mode of modes) {
  test(`${mode}の映像が切れると、1秒、2秒、4秒と待ってつなぎ直す`, async () => {
    await start(mode, { prepare: (context) => context.addInitScript(pretendH265) });
    for (const seconds of [1, 2, 4]) {
      const before = performance.now();
      cut(picture);
      await until(() => count(picture) === 0, '切れない');
      if (seconds > 1) await notice().waitFor();
      await until(() => count(picture) === 1, 'つなぎ直さない');
      // MJPEGは、切れたことを1秒ごとに調べる
      const waited = (performance.now() - before) / 1000;
      assert(
        waited > seconds - 0.1 && waited < seconds + 2,
        `${seconds}秒の代わりに${waited}秒待った`
      );
      if (isShown(mode)) await isWorking();
      else await notice().waitFor({ state: 'hidden' });
      await sleep(300);
    }
  });
}

test('待つ時間は30秒まで延び、30秒映ると1秒に戻る', async () => {
  await start('h264-direct', withClock);
  await page.clock.pauseAt((await page.evaluate(() => Date.now())) + 1000);
  const waits = async (seconds) => {
    cut(picture);
    await sleep(300);
    await pass(seconds * 1000 - 1);
    assert.equal(count(picture), 0, `${seconds}秒たつ前につないだ`);
    await pass(1);
    await until(() => count(picture) === 1, `${seconds}秒たってもつながない`);
    await sleep(300);
  };
  for (const seconds of [1, 2, 4, 8, 16, 30, 30]) await waits(seconds);
  await pass(29000);
  await waits(30);
  await pass(30000);
  await waits(1);
  await isWorking();
});

test('見ていないページは、つなぎ直さない', async () => {
  const show = (isVisible) =>
    page.evaluate((hidden) => {
      Object.defineProperty(document, 'hidden', { value: hidden, configurable: true });
      document.dispatchEvent(new Event('visibilitychange'));
    }, !isVisible);
  for (const mode of modes.filter(isShown)) {
    await start(mode, withClock);
    await show(false);
    cut(picture);
    cut(input);
    await sleep(300);
    requests.length = 0;
    await pass(60000);
    assert.deepEqual(
      requests.filter((path) => picture.test(path) || input.test(path)),
      []
    );
    await show(true);
    await until(() => count(input) === 1, '操作の接続が戻らない');
    await isWorking();
    await page.context().close();
  }
});

test('閉じないまま何も届かなくなっても、気付いてつなぎ直す', async () => {
  // MJPEGは、空いている古い接続を使い回す。それも黙っていると、気付く方法がないので、使っている接続だけにする
  for (const [mode, dead] of [
    ['h264-direct', /^/],
    ['mjpeg', /ws|mjpeg/]
  ]) {
    await start(mode, withClock);
    await pass(9000); // 本体は、10秒ごとの問いに答える
    silence(dead);
    requests.length = 0;
    await pass(20000);
    assert(!requests.some((path) => input.test(path)));
    await until(() => pass(1000).then(() => notice().isVisible()), '切れたと知らせない');
    await pass(15000);
    assert(
      requests.some((path) => input.test(path)) && requests.some((path) => picture.test(path))
    );
    await isWorking();
    await page.context().close();
  }
});

const directs = ['h264-direct', 'h265-direct'];
const withClockAndH265 = {
  prepare: async (context) => {
    await withClock.prepare(context);
    await context.addInitScript(pretendH265);
  }
};

test('Directの映像だけが届かなくなっても、気付いてつなぎ直す', async () => {
  const opened = async (ms) => {
    requests.length = 0;
    await pass(ms);
    return requests.filter((path) => picture.test(path)).length;
  };
  for (const mode of directs) {
    await start(mode, withClockAndH265);
    silence(picture);
    await sleep(300); // 途中まで届いていた映像が終わる
    assert.equal(await opened(20000), 0);
    assert.equal(await opened(10000), 1);
    cut(picture);
    assert.equal(await opened(30000), 1); // 前の接続が黙ったからといって、次の接続を切らない
    if (isShown(mode)) await isWorking();
    await page.context().close();
  }
});

test('PCの信号がない間、Directの映像をつなぎ直さない', async (t) => {
  writeFileSync('/run/below/no-signal', '');
  t.after(() => rmSync('/run/below/no-signal'));
  const pages = [];
  for (const mode of directs) {
    const storage = { 'nano-kvm-vide-mode': mode };
    page = await open('/', { origin, storage, ...withClockAndH265 });
    pages.push(page);
  }
  await until(() => count(picture) === 2, '映像につながない');
  requests.length = 0;
  await sleep(11000); // 本体は、映像がなくても10秒ごとに空の知らせを送る
  for (page of pages) await pass(20000);
  assert(!requests.some((path) => picture.test(path)));
});

test('本体が起動し直しても、ログインが残っていれば、設定を伝え直して元に戻る', async () => {
  const config = read('/etc/kvm/server.yaml');
  writeFileSync('/etc/kvm/server.yaml', config.replace('secretKey: ""', 'secretKey: "test"'));
  await restartServer();
  const settings = {
    rateControlMode: 'cbr',
    bitrate: 7000,
    gop: 40,
    fps: 25,
    scale: 1,
    rotation: 0
  };
  for (const mode of modes) {
    await start(mode, {
      storage: {
        'nano-kvm-vide-mode': mode,
        'nano-kvm-video-parameters': JSON.stringify(settings)
      },
      prepare: (context) => context.addInitScript(pretendH265)
    });
    await page.evaluate(() => (window.isSamePage = true));
    sh('systemctl stop nanokvm.service');
    await sleep(3000);
    writeFileSync('/run/below/video', '');
    sh('systemctl start nanokvm.service');
    await until(() => count(input) === 1 && count(picture) === 1, 'つなぎ直さない');
    if (isShown(mode)) await isWorking();
    await until(() => video().fps === '25', '設定を伝え直さない');
    if (mode !== 'mjpeg')
      await until(() => video().bitrate === '7000' && video().gop === '40', '設定を伝え直さない');
    assert(await page.evaluate(() => window.isSamePage));
    await page.context().close();
  }
  writeFileSync('/etc/kvm/server.yaml', config);
  await restartServer();
});

test('WebRTCの映像だけが届かなくなっても、つなぎ直す', async (t) => {
  await start('h264-webrtc');
  const rule = 'to 192.0.2.2 ipproto udp blackhole';
  sh(`nsenter --net=/proc/1/ns/net ip rule add ${rule}`);
  t.after(() => sh(`nsenter --net=/proc/1/ns/net ip rule del ${rule} 2>/dev/null || :`));
  await notice().waitFor({ timeout: 60000 });
  // つなぎ直しの途中は、まだ映っていない。そうとわかり、クリックはPCに届かない
  requests.length = 0;
  await until(() => requests.some((path) => picture.test(path)), 'つなぎ直さない');
  await sleep(5000);
  assert(await notice().isVisible());
  assert.deepEqual(await reported(() => page.mouse.click(640, 400)), []);
  sh(`nsenter --net=/proc/1/ns/net ip rule del ${rule}`);
  await untilMoves(page, 60);
  await isWorking();
});

test('Directの映像を読めなくなると、つなぎ直す', async () => {
  await start('h264-direct');
  const [worker] = page.workers();
  await worker.evaluate(() => {
    const { VideoDecoder } = self;
    self.VideoDecoder = class extends VideoDecoder {
      constructor(init) {
        super(init);
        self.fail = () => {
          this.close();
          init.error(new DOMException('broken', 'EncodingError'));
        };
      }
    };
  });
  cut(picture); // 次のデコーダーから、上のものになる
  await sleep(500);
  await untilMoves(page);
  requests.length = 0;
  await worker.evaluate(() => self.fail());
  await until(() => requests.some((path) => picture.test(path)), 'つなぎ直さない');
  await isWorking();
});

/** 10秒の間に、映像が何枚変わり、一番長く止まったのは何秒か */
const watch = (page) =>
  page.evaluate(async () => {
    const screen = document.querySelector('#screen');
    const context = new OffscreenCanvas(64, 36).getContext('2d', { willReadFrequently: true });
    const start = performance.now();
    let last = '';
    let changed = start;
    let count = 0;
    let longest = 0;
    while (performance.now() < start + 10000) {
      await new Promise(requestAnimationFrame);
      context.drawImage(screen.querySelector('img') ?? screen, 0, 0, 64, 36);
      const now = context.getImageData(0, 0, 64, 36).data.join();
      if (now === last) continue;
      last = now;
      count++;
      longest = Math.max(longest, performance.now() - changed);
      changed = performance.now();
    }
    return { rate: count / 10, longest: longest / 1000 };
  });

for (const mode of ['h264-direct', 'mjpeg']) {
  test(`${mode}: 回線の遅い人がいても、ほかの人の映像は止まらない`, async () => {
    const storage = { 'nano-kvm-vide-mode': mode };
    const fast = await open('/', { storage });
    await untilMoves(fast);
    slowDown(picture, 60000);
    page = await open('/', { origin, storage });
    await until(() => moves(page), '遅い人に、1枚も映らない', 30);
    const { rate, longest } = await watch(fast);
    assert(rate > 15 && longest < 1, `1秒に${rate}枚、一番長く止まったのは${longest}秒`);
  });
}
