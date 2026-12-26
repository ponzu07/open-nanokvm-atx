// NanoKVM Adminを、ブラウザーで一通り使う。run.shが、コンテナーの中で動かす。
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync, writeFileSync } from 'node:fs';
import tls from 'node:tls';

import { chromium } from '/src/target/admin/node_modules/playwright-core/index.mjs';

const site = '//192.0.2.1:8999/';
const browser = await chromium.launch({ executablePath: '/usr/bin/chromium' });
const unexpected = [];

/** 新しいブラウザーで開く。 */
async function open(url, options) {
  const context = await browser.newContext({
    ignoreHTTPSErrors: true,
    locale: 'en-US',
    timezoneId: 'Asia/Tokyo',
    viewport: { width: 1440, height: 900 },
    ...options
  });
  context.setDefaultTimeout(60000);
  const page = await context.newPage();
  page.on('pageerror', (error) => unexpected.push(error));
  page.on('console', (message) => {
    // 断られた要求と、止めたサーバーへの要求は、試験の中で確かめる
    const isExpected = /status of 4\d\d|net::ERR_/.test(message.text());
    if (message.type() === 'error' && !isExpected) unexpected.push(message.text());
  });
  await page.goto(url);
  return page;
}

async function shot(page, name) {
  // 動きが終わるのを待つ
  await page.waitForTimeout(500);
  await page.screenshot({ path: `/shots/${name}.png` });
}

async function step(name, run) {
  await run();
  console.log(`ok ${name}`);
}

async function until(check, message) {
  for (let count = 0; !(await check()); count++) {
    assert(count < 300, message);
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
}

const sh = (command) => execFileSync('sh', ['-ec', command]).toString();
const see = (page, text) => page.getByText(text).first().waitFor();
const button = (page, name) => page.getByRole('button', { name, exact: true });
const rows = (page) => page.locator('tbody tr.ant-table-row');
const confirm = (page, name) => button(page.locator('.ant-popconfirm:visible'), name).click();

/** 表の文字。1行を1つの文字列にし、日時はTIMEにする。 */
async function table(page) {
  const texts = await rows(page).evaluateAll((rows) =>
    rows.map((row) => [...row.cells].map((cell) => cell.innerText).join('|'))
  );
  return texts.map((text) => text.replace(/\d{4}(-\d\d){2} \d\d(:\d\d){2}/, 'TIME'));
}

/** ダイアログの欄に書いてOKを押す。 */
async function submit(page, fields, message) {
  const dialog = page.getByRole('dialog');
  for (const [label, text] of Object.entries(fields)) {
    await dialog.locator(`input#${label}`).fill(text);
  }
  await dialog.locator('button[type=submit]').click();
  await (message ? see(dialog, message) : dialog.waitFor({ state: 'hidden' }));
}

async function logIn(page, name, password) {
  await page.locator('input#name').fill(name);
  await page.locator('input#password').fill(password);
  await page.locator('button[type=submit]').click();
}

async function setPassword(page, password, again) {
  await page.locator('input#password').fill(password);
  await page.locator('input#password2').fill(again);
  await page.locator('button[type=submit]').click();
}

const page = await open(`http:${site}`);

await step('HTTPで開いても、HTTPSのログイン画面になる', async () => {
  assert.equal(page.url(), `https:${site}`);
  await see(page, 'The first login is');
  await shot(page, '1-first-login');
});

await step('最初のログインで、自分のパスワードを決める', async () => {
  await logIn(page, '', '');
  await see(page, 'Please enter a username');
  await logIn(page, 'admin', 'wrong');
  await see(page, 'Wrong username or password');
  await logIn(page, 'admin', 'admin');
  await see(page, 'Choose your own password');
  await setPassword(page, 'password1', 'password2');
  await see(page, 'The passwords do not match');
  await shot(page, '1-new-password');
  await setPassword(page, 'short', 'short');
  await see(page, 'The password needs at least 8 characters');
  await setPassword(page, 'password1', 'password1');
  await see(page, 'No devices yet');
  await shot(page, '1-no-devices');
  const [cookie] = await page.context().cookies();
  assert.equal(cookie.name, '__Host-kvmadmin');
  assert(cookie.httpOnly && cookie.secure && cookie.sameSite === 'Strict');
});

await step('LANのNanoKVMを探す', async () => {
  const ready = 'cat /run/machine/*/avahi.log | grep -c "successfully established" || :';
  await until(() => sh(ready) === '5\n', '代わりの機器が動かない');
  await button(page, 'Discover Devices').click();
  await see(page, '4 found, 4 new');
  await until(async () => !(await table(page)).join().includes('Checking'), '確認が終わらない');
  assert.deepEqual(await table(page), [
    '1|192.0.2.1|kvm-0001.local|02:00:5e:00:53:01|-|Online|Discovered|TIME|',
    '2|192.0.2.10|kvm-1a2b.local|48:da:35:60:00:0a|-|Online|Discovered|TIME|',
    '3|192.0.2.11|rack.local|48:da:35:60:00:0b|-|Online|Discovered|TIME|',
    '4|192.0.2.12|kvm-3c4d.local|02:00:5e:00:53:0c|-|Online|Discovered|TIME|'
  ]);
  await shot(page, '1-devices');
  await button(page, 'Discover Devices').click();
  await see(page, '4 found, 0 new');
  assert.equal(await rows(page).count(), 4);
});

await step('機器のページを、新しいタブで開く', async () => {
  const visit = rows(page).nth(1).getByRole('link', { name: 'Visit' });
  const [tab] = await Promise.all([page.context().waitForEvent('page'), visit.click()]);
  assert.equal(await tab.locator('h1').innerText(), 'kvm-1a2b');
  assert.equal(tab.url(), 'http://192.0.2.10/');
  await tab.close();
  const links = await rows(page).nth(3).getByRole('link').all();
  const urls = await Promise.all(links.map((link) => link.getAttribute('href')));
  assert.deepEqual(urls, ['https://192.0.2.12/', 'https://kvm-3c4d.local/', 'https://192.0.2.12/']);
});

await step('機器を手で加える', async () => {
  await button(page, 'Add Device').click();
  await page.locator('input#address:focus').waitFor();
  await submit(page, {}, 'Please enter an IP address');
  await submit(page, { address: '127.0.0.1' }, 'This is not the IP address of a device');
  await submit(page, { address: '192.0.2.10' }, 'This IP address is already in the list');
  await submit(page, { address: '192.0.2.66', name: 'kvm 1' }, 'This is not a host name');
  await submit(page, { name: '', mac: '02:00' }, 'This is not a MAC address');
  await page.getByText('This is not a host name').waitFor({ state: 'hidden' });
  await shot(page, '1-add-device');
  await submit(page, { mac: '02-00-5E-00-53-42', remark: 'サーバー室 <b>' });
  await until(async () => (await table(page))[4]?.includes('|Offline|'), 'オフラインにならない');
  assert.equal(
    (await table(page))[4],
    '5|192.0.2.66|-|02:00:5e:00:53:42|サーバー室 <b>|Offline|Manual|-|'
  );
  await shot(page, '1-offline');
});

await step('機器を直す', async () => {
  const edit = button(rows(page).nth(2), 'Edit');
  await edit.click();
  await page.locator('input#remark').fill('やめる');
  await button(page.getByRole('dialog'), 'Cancel').click();
  await page.getByRole('dialog').waitFor({ state: 'hidden' });
  await edit.click();
  assert.equal(await page.locator('input#remark').inputValue(), '');
  await submit(page, { remark: 'Rack 2' });
  assert.match((await table(page))[2], /^3\|192\.0\.2\.11\|rack\.local\|[^|]+\|Rack 2\|/);
});

/** 機器のアドレスを変える。前にそのアドレスを使っていた相手は、忘れさせる。 */
const move = (machine, from, to) => {
  const address = `nsenter --net=/run/netns/${machine} ip address`;
  sh(`${address} add 192.0.2.${to}/24 dev eth0; ${address} del 192.0.2.${from}/24 dev eth0`);
  sh('ip neigh flush dev lan');
};

/** ボタンを押すと、行がこうなる。 */
const becomes = (name, row) =>
  until(async () => {
    await button(page, name).click();
    await page.waitForTimeout(4000);
    return (await table(page)).includes(row);
  }, row);

await step('アドレスが変わっても、同じ機器とわかる', async () => {
  const rack = (address, status) =>
    `3|192.0.2.${address}|rack.local|48:da:35:60:00:0b|Rack 2|${status}|Discovered|TIME|`;
  sh('ip link set m11 down');
  await becomes('Check now', rack(11, 'Offline'));
  move('m11', 11, 33);
  sh('ip link set m11 up');
  await becomes('Discover Devices', rack(33, 'Online'));

  // 止まった機器のアドレスを、別の機器がもらう
  const kvm = (address, status) =>
    `2|192.0.2.${address}|kvm-1a2b.local|48:da:35:60:00:0a|-|${status}|Discovered|TIME|`;
  const taken = kvm(10, 'Another device answers');
  sh('ip link set m10 down');
  move('m11', 33, 10);
  await becomes('Check now', taken);
  await becomes('Discover Devices', rack(10, 'Online'));
  assert.equal((await table(page))[1], taken);
  const links = await rows(page).nth(1).getByRole('link').all();
  const urls = await Promise.all(links.map((link) => link.getAttribute('href')));
  assert.deepEqual(urls, ['http://kvm-1a2b.local/']);
  await shot(page, '1-taken');
  move('m10', 10, 11);
  sh('ip link set m10 up');
  await becomes('Discover Devices', kvm(11, 'Online'));
  assert.equal((await table(page))[2], rack(10, 'Online'));
  assert.equal(await rows(page).count(), 5);
});

/** ページと同じ要求を送る。 */
const api = (page, method, path, body) =>
  page.evaluate(
    async ([method, path, body]) => {
      const headers = { 'Content-Type': 'application/json' };
      const response = await fetch(`/api/${path}`, { method, headers, body });
      return response.status;
    },
    [method, path, body && JSON.stringify(body)]
  );

await step('検索、並べ替え、ページ分け、表の設定', async () => {
  const search = page.getByPlaceholder('IP, mDNS, MAC or remark');
  for (const [text, count] of Object.entries({ RACK: 1, ' 2.1 ': 4, '53:0c': 1, 室: 1, x: 0 })) {
    await search.fill(text);
    assert.equal(await rows(page).count(), count, text);
  }
  await search.fill('');
  for (let number = 2; number < 10; number++) {
    const device = { address: `192.0.2.${number}`, name: '', mac: '', remark: '' };
    assert.equal(await api(page, 'POST', 'devices', device), 204);
  }
  await see(page, '1-10 of 13');
  await page.getByRole('columnheader', { name: 'IP address' }).click();
  const numbers = async () =>
    (await table(page)).map((row) => Number(/^\d+\|192\.0\.2\.(\d+)/.exec(row)[1]));
  assert.deepEqual(await numbers(), [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
  await shot(page, '1-pages');
  await page.getByRole('listitem', { name: '2' }).click();
  assert.deepEqual(await numbers(), [11, 12, 66]);

  await button(page, 'Table settings').click();
  await page.getByRole('checkbox', { name: 'MAC' }).uncheck();
  await page.getByText('Compact').click();
  await shot(page, '1-table-settings');
  await page.reload();
  await see(page, '1-10 of 13');
  assert.equal(await page.getByRole('columnheader', { name: 'MAC' }).count(), 0);
  assert.equal(await page.locator('.ant-table-small').count(), 1);
});

await step('機器を消す', async () => {
  await button(rows(page).nth(5), 'Delete').click();
  await see(page, 'Remove 192.0.2.2 from the list?');
  await shot(page, '1-delete-device');
  await confirm(page, 'Cancel');
  await button(rows(page).nth(5), 'Delete').click();
  await confirm(page, 'Delete');
  await see(page, '1-10 of 12');
  for (let id = 7; id < 14; id++) assert.equal(await api(page, 'DELETE', `devices/${id}`), 204);
  await see(page, '1-5 of 5');
  // 覚えた表の設定が読めなくても、いつもの表が出る
  await page.evaluate(() => {
    for (const key of Object.keys(localStorage)) localStorage.setItem(key, '{');
  });
  await page.reload();
  await page.getByRole('columnheader', { name: 'MAC' }).waitFor();
});

const visitor = await open(`https:${site}#users`);

await step('利用者を加え、直し、消す', async () => {
  await page.route('**/api/users', (route) => route.abort(), { times: 1 });
  await page.getByRole('link', { name: 'User List' }).click();
  await see(page, 'NanoKVM Admin does not answer');
  await button(page, 'Try again').click();
  await until(async () => (await rows(page).count()) === 1, '読めない');
  await button(page, 'Add User').click();
  const user = { name: 'admin', password: 'password2', password2: 'password2' };
  await submit(page, user, 'This username is already in use');
  await submit(page, { name: 'visitor', email: 'visitor@example.com', phone: '1' });
  await until(async () => (await rows(page).count()) === 2, '加わらない');
  assert.equal((await table(page))[1], '2|visitor|1|visitor@example.com|TIME|');
  await shot(page, '1-users');

  await logIn(visitor, 'visitor', 'password2');
  await visitor.getByText('User List').first().waitFor();
  await button(rows(page).nth(1), 'Edit').click();
  await shot(page, '1-edit-user');
  await submit(page, { name: 'guest' });
  await visitor.reload();
  await until(async () => (await table(visitor))[1]?.startsWith('2|guest|'), 'guest');

  // ほかの人がパスワードを変えると、使っていた人はログインし直す
  await button(rows(page).nth(1), 'Edit').click();
  await submit(page, { password: 'password3', password2: 'password3' });
  await visitor.reload();
  await logIn(visitor, 'guest', 'password3');
  await visitor.getByRole('link', { name: 'Device List' }).click();
  await until(async () => (await rows(visitor).count()) === 5, '機器が見えない');

  await button(rows(page).nth(1), 'Delete').click();
  await confirm(page, 'Delete');
  await until(async () => (await rows(page).count()) === 1, '消えない');
  // 画面は10秒ごとに読み直すので、消された人は自動でログイン画面に戻る
  await visitor.locator('input#password').waitFor();
  await button(rows(page), 'Delete').click();
  await confirm(page, 'Delete');
  await see(page, 'The last user cannot be deleted');
});

await step('言語とパスワードを変え、ログアウトする', async () => {
  await page.getByRole('link', { name: 'Account' }).click();
  await shot(page, '1-account');
  await button(page, 'Update').click();
  await shot(page, '1-change-password');
  await submit(page, { password: 'password4', password2: 'password4' });
  await see(page, 'The password was changed');
  await page.locator('.ant-select').click();
  await page.locator('.ant-select-item').getByText('日本語').click();
  await page.reload();
  await see(page, 'ユーザー名');
  await page.locator('.ant-select').click();
  await page.locator('.ant-select-item').getByText('English').click();
  await page.getByText('Logout', { exact: true }).click();
  await confirm(page, 'OK');
  await see(page, 'Forgot password?');
  await logIn(page, 'admin', 'password1');
  await see(page, 'Wrong username or password');
  // Hostを書き換えるプロキシを通すと、サーバーからは別のページに見える
  const pass = async (route) => {
    const headers = { ...route.request().headers(), origin: 'https://example.com' };
    await route.fulfill({ response: await route.fetch({ headers }) });
  };
  await page.route('**/api/login', pass, { times: 1 });
  await logIn(page, 'admin', 'password4');
  await see(page, 'The server does not recognize this page as its own');
  assert.match(sh('journalctl -q -u kvmadmin -p warning -o cat'), /https:\/\/example\.com/);
  await logIn(page, 'admin', 'password4');
  await see(page, 'Logout');
});

await step('サーバーが止まると知らせ、動き出すとログインし直す', async () => {
  await page.getByRole('link', { name: 'Device List' }).click();
  await until(async () => (await rows(page).count()) === 5, '機器が見えない');
  sh('systemctl stop kvmadmin; rm /etc/kvm/server.crt');
  await see(page, 'NanoKVM Admin does not answer');
  await shot(page, '1-no-answer');
  // ページを読み直すのに時間がかかっても、その間に別のエラーを出さない
  let meanwhile;
  const load = async (route) => {
    await page.waitForTimeout(500);
    meanwhile = await page.locator('.ant-alert-message').innerText();
    await route.continue();
  };
  await page.route(`https:${site}`, load, { times: 1 });
  // 証明書がない間は待つ。公式のサーバーが使える証明書は、古い形(X.509の版1)でも使う
  sh('! systemctl start kvmadmin; sleep 2');
  const names = '-key /etc/kvm/server.key -subj /CN=kvm -out /etc/kvm/server.crt';
  sh(`openssl req -config /dev/null -x509 -x509v1 ${names}`);
  await see(page, 'Forgot password?');
  assert.equal(meanwhile, 'NanoKVM Admin does not answer');
});

await step('間違え続けると、正しいパスワードでも待たせる', async () => {
  for (let count = 0; count < 5; count++) {
    const answer = page.waitForResponse(/login$/);
    await logIn(page, 'admin', 'wrong');
    assert.equal((await answer).status(), 401);
  }
  await logIn(page, 'admin', 'password4');
  await see(page, 'Too many failed logins. Try again in 5 min.');
  await shot(page, '1-wait');
});

await step('誰もログインできないときの手順で、最初のログインに戻る', async () => {
  await page.getByText('Forgot password?').click();
  await see(page, 'change the "users" part of the file to {}');
  await shot(page, '1-forgot-password');
  sh('systemctl stop kvmadmin');
  const path = '/etc/kvmadmin/kvmadmin.json';
  const data = JSON.parse(readFileSync(path));
  sh(`rm ${path}`);
  writeFileSync(path, JSON.stringify({ ...data, users: {} }));
  sh('systemctl start kvmadmin');
  await page.reload();
  await see(page, 'The first login is');
});

await step('スマホで、日本語で使う', async () => {
  const phone = await open(`https:${site}`, {
    locale: 'ja-JP',
    viewport: { width: 390, height: 844 },
    deviceScaleFactor: 2,
    isMobile: true,
    hasTouch: true
  });
  const fits = async (name) => {
    await shot(phone, `2-${name}`);
    const wide = await phone.evaluate(() => {
      const isWide = (element) => {
        const { left, right } = element.getBoundingClientRect();
        return left < 0 || right > innerWidth || element.scrollWidth > element.clientWidth;
      };
      return [...document.querySelectorAll('html, main, .ant-table-content, .ant-popover-inner')]
        .filter(isWide)
        .map((element) => element.className || element.tagName);
    });
    assert.deepEqual(wide, [], `${name}が横にはみ出す`);
  };
  await see(phone, '最初のログインは');
  await fits('first-login');
  await logIn(phone, 'admin', 'admin');
  await see(phone, '自分のパスワードを決めてください');
  await fits('new-password');
  await setPassword(phone, 'password1', 'password1');
  await until(async () => (await rows(phone).count()) === 5, '機器が残っていない');
  await until(async () => !(await table(phone)).join().includes('確認中'), '確認が終わらない');
  await button(rows(phone).nth(1), '編集').tap();
  const name = 'a-very-long-host-name-in-a-rack.example.com';
  await submit(phone, { name, remark: '1階のサーバー室の奥の棚にある、古いほうのPC' });
  await see(phone, name);
  await fits('devices');
  await button(phone, 'デバイスを追加').tap();
  await submit(phone, {}, 'IPアドレスを入力してください');
  await fits('add-device');
  await button(phone.getByRole('dialog'), 'キャンセル').tap();
  await button(rows(phone).nth(1), '削除').tap();
  await fits('delete-device');
  await confirm(phone, 'キャンセル');
  await phone.getByRole('link', { name: 'ユーザー一覧' }).tap();
  await until(async () => (await rows(phone).count()) === 1, '利用者が見えない');
  await fits('users');
  await phone.getByRole('link', { name: 'アカウント' }).tap();
  await fits('account');
  await phone.getByText('ログアウト', { exact: true }).tap();
  await confirm(phone, 'OK');
  await see(phone, 'パスワードを忘れた');
});

await step('ブラウザーの言語で表示する', async () => {
  const texts = { 'zh-CN': '忘记密码', 'fr-FR': 'Forgot password?' };
  for (const [locale, text] of Object.entries(texts)) {
    const page = await open(`https:${site}`, { locale });
    await see(page, text);
    await logIn(page, 'admin', 'password1');
    await until(async () => (await rows(page).count()) === 5, '機器が見えない');
    // 文が長くて表が横にはみ出しても、操作のボタンは見える
    const box = await rows(page).nth(1).getByRole('link').last().boundingBox();
    assert(box.x + box.width < 1440, `${box.x}`);
    await shot(page, `3-${locale}`);
  }
});

await step('要求が重なっても、返事を受け取らない相手がいても、使い続けられる', async () => {
  const page = await open(`https:${site}`);
  const user = { name: 'admin', password: 'password1' };
  await logIn(page, user.name, user.password);
  await until(async () => (await rows(page).count()) === 5, '機器が見えない');
  const device = { address: '192.0.2.66', name: '', mac: '', remark: '' };
  const edits = Array.from({ length: 24 }, () => api(page, 'PUT', 'devices/5', device));
  assert.deepEqual([...new Set(await Promise.all(edits))], [204]);
  for (let count = 0; count < 4; count++) {
    assert.equal(await api(page, 'POST', 'login', user), 204);
  }

  const script = await page.locator('script[src]').getAttribute('src');
  for (let count = 0; count < 64; count++) {
    const socket = tls.connect({ host: '192.0.2.1', port: 8999, rejectUnauthorized: false });
    socket.on('error', () => {});
    socket.write(`GET ${script} HTTP/1.1\r\nHost: a\r\n\r\n`.repeat(9));
  }
  // 新しい相手は、接続が切られて空くまで待つ
  await open(`https:${site}`);
  // メモリーが足りずに起動し直すと、ログインが終わっている
  await page.reload();
  await until(async () => (await rows(page).count()) === 5, 'ログインが終わった');
  const peak = Number(sh('systemctl show -p MemoryPeak --value kvmadmin'));
  assert(peak < 48 << 20, `メモリー: ${peak}`);
});

await step('公式のサーバーがHTTPの設定なら、HTTPで動く', async () => {
  sh("sed -i 's/^proto:.*/proto: http/' /etc/kvm/server.yaml; systemctl restart kvmadmin");
  const page = await open(`http:${site}`);
  await logIn(page, 'admin', 'password1');
  await until(async () => (await rows(page).count()) === 5, '機器が見えない');
  assert.equal(page.url(), `http:${site}`);
  const [cookie] = await page.context().cookies();
  assert.deepEqual([cookie.name, cookie.secure, cookie.httpOnly], ['kvmadmin', false, true]);
});

await step('オンラインの確認では、機器に何も送らない', async () => {
  const logs = sh('grep -c . /run/machine/*/server.log || :');
  // kvm-1a2bは、上でブラウザーが開いた
  const others = logs.split('\n').filter((line) => line && !line.includes('/m10/'));
  assert.equal(others.length, 4, logs);
  const areSilent = others.every((line) => line.endsWith(':0'));
  assert(areSilent, logs);
});

await browser.close();
assert.deepEqual(unexpected, []);
