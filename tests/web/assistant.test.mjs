// AIアシスタントを、ページから使う。モデルは、決まった順に答える代わり
import assert from 'node:assert/strict';
import { renameSync } from 'node:fs';
import { createServer } from 'node:http';
import { basename } from 'node:path';
import { afterEach, beforeEach, test } from 'node:test';

import { button, errors, open, see, untilMoves } from './browser.mjs';
import { raw, read, reported, site, sleep, until } from './kvm.mjs';

const answers = [
  '# An editor is open\n# Type the greeting\ntypestr Hi\nfoo <img src=x onerror="window.stolen = 1">',
  '# A login window\n# Ask the user\n$Please have the user input the password',
  '# The password field\n# Click the button\nmouse 0.5 0.5 1',
  'Done'
];
const questions = [];
createServer(async (request, response) => {
  let body = '';
  for await (const part of request) body += part;
  questions.push(JSON.parse(body).messages.at(-1).content);
  const message = { role: 'assistant', content: answers.shift() };
  response.setHeader('Content-Type', 'application/json');
  response.end(
    JSON.stringify({
      id: 'test',
      object: 'chat.completion',
      created: 0,
      model: 'test',
      choices: [{ index: 0, finish_reason: 'stop', message }]
    })
  );
}).listen(9000, '192.0.2.2');

let page;
beforeEach(async () => {
  page = await open('/', { storage: { 'nano-kvm-vide-mode': 'h264-direct' } });
  await untilMoves(page);
  await page.locator('.lucide-bot-message-square').click();
});
afterEach(async ({ name, passed }) => {
  if (!passed) await page.screenshot({ path: `/shots/${name}.png` });
  await page.context().close();
  assert.deepEqual(errors.splice(0), []);
});

test('アシスタント', async () => {
  await page.context().route('https://cdn*/**', (route) =>
    route.fulfill({
      path: `/usr/share/cdn/${basename(route.request().url())}`,
      headers: { 'Access-Control-Allow-Origin': '*' }
    })
  );
  // 初めは起動に時間がかかる。それでも、ブラウザーに止められずに開く
  await page.route('**/api/extensions/assistant/start', async (route) => {
    await sleep(6000);
    await route.continue();
  });
  const popup = page.waitForEvent('popup');
  await button(page, 'Try It Now').click();
  const assistant = await popup;
  await assistant.waitForURL(`${site}/assistant/`);
  const picture = assistant.locator('#desktop-snapshot');
  await until(
    () => picture.evaluate(({ naturalWidth }) => naturalWidth === 1280),
    '画面が映らない'
  );

  await assistant.getByRole('tab', { name: 'Setting' }).click();
  await until(() => assistant.locator('#model-name').inputValue(), '設定を読めない');
  await assistant.locator('#api-key').fill('test');
  await assistant.locator('#base-url').fill('http://192.0.2.2:9000/v1');
  await assistant.locator('#model-name').fill('test');
  assistant.once('dialog', (dialog) => dialog.accept());
  await button(assistant, 'Submit').click();
  await until(() => read('/etc/kvm/cua_cfg.json').includes('192.0.2.2'), '設定を保存しない');

  await assistant.getByRole('tab', { name: 'Chat' }).click();
  const say = async (text) => {
    await assistant.locator('#user-input').fill(text);
    await assistant.locator('#action-btn').click();
  };
  const typed = await reported(async () => {
    await say('Greet them');
    await see(assistant, 'Please have the user input the password');
  });
  assert.deepEqual(typed, [
    ['keys', 2],
    ['keys', 2, 11],
    ['keys', 2],
    ['keys', 0],
    ['keys', 0, 12],
    ['keys', 0]
  ]);
  assert.equal(await assistant.evaluate(() => window.stolen), undefined);
  const clicked = await reported(async () => {
    await say('hunter2');
    await until(() => !answers.length, 'モデルに聞かない');
  }, 1000);
  const [[, , x, y], ...buttons] = clicked;
  assert(Math.abs(x - 0x3fff) < 10 && Math.abs(y - 0x3fff) < 10);
  assert.deepEqual(buttons, [
    ['move', 1, 0, 0, 0],
    ['move', 0, 0, 0, 0]
  ]);
  assert(
    questions[0].some(({ image_url }) => image_url?.url.startsWith('data:image/jpeg;base64,'))
  );

  // ページを閉じると、本体の中でも終わる
  await assistant.close();
  await until(async () => (await raw('GET', '/../assistant/')).status === 502, '終わらない');
});

test('起動できないアシスタント', async () => {
  const program = '/kvmapp/cua/cua_webapp.py';
  renameSync(program, `${program}.gone`);
  const popup = page.waitForEvent('popup');
  await button(page, 'Try It Now').click();
  await (await popup).waitForEvent('close');
  renameSync(`${program}.gone`, program);
  await see(page, 'Failed to start python server');
  assert.deepEqual(errors.splice(0), [
    '/api/extensions/assistant/start: Failed to start python server'
  ]);
});

test('アシスタントの使うものを入れる', async () => {
  const popup = page.waitForEvent('popup');
  await button(page, 'Install Dependencies').click();
  await see(await popup, 'pip install -r /tmp/requirements.txt');
});
