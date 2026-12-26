#!/usr/bin/python3
"""PiKVMのモードを、利用者の使い方で試す。

このコンテナーが、KVMとLANでつながった利用者のPCの役をする。KVMにつないだPCの役は、エミュレーターの中の
カーネルが、本体と一緒に務める(tests/usb/kernel.patch)。映像、GPIO、HDMIの音声は、vm/にある代わりのもの。
"""

import array
import asyncio
import base64
import collections
import contextlib
import hashlib
import inspect
import io
import json
import os
import re
import socket
import ssl
import struct
import subprocess
import sys
import textwrap
import time
import traceback

import aiohttp
import bcrypt
import pyotp
from PIL import Image, ImageDraw, ImageFont

WORK = 'target/pikvm-test'
PC, KVM = '192.0.2.1', '192.0.2.2'
URL = f'https://{KVM}'
USER, PASSWORD = 'Admin 太郎', 'pä ss:w0rd'

failures = 0


def check(name, actual, expected=True):
    global failures
    good = actual == expected
    failures += not good
    print(f'ok {name}' if good else f'NG {name}: {actual!r}。期待するのは{expected!r}', flush=True)


async def until(condition, seconds=30):
    """条件が真になるまで待ち、最後の値を返す。"""
    end = time.monotonic() + seconds
    while not (value := await condition()) and time.monotonic() < end:
        await asyncio.sleep(0.2)
    return value


# 本体

class Machine:
    def __init__(self, disk):
        self.disk = disk

    async def __aenter__(self):
        with open(f'{WORK}/console.log', 'ab') as console:
            # メモリーは、本体の1GBから、映像のバッファーの分などを除いた量
            self.process = await asyncio.create_subprocess_exec(
                'qemu-system-aarch64', '-M', 'virt', '-cpu', 'cortex-a53', '-smp', '2', '-m', '768M',
                '-kernel', f'{WORK}/Image', '-append',
                'console=ttyAMA0 loglevel=4 net.ifnames=0 snd_aloop.id=HDMI snd_aloop.index=0 '
                'systemd.getty_auto=no systemd.show_status=no',
                '-drive', f'if=none,id=disk,format=qcow2,file={self.disk}', '-device', 'virtio-blk-device,drive=disk',
                '-netdev', 'tap,id=lan,ifname=lan,script=no,downscript=no', '-device', 'virtio-net-device,netdev=lan',
                '-display', 'none', '-monitor', 'none', '-serial', 'stdio',
                stdin=subprocess.DEVNULL, stdout=console, stderr=console)
        await self.started()
        return self

    async def __aexit__(self, *error):
        """電源を抜く。"""
        if self.process.returncode is None:
            self.process.kill()
        await self.process.wait()

    async def started(self, before=None):
        """起動して、命令に答えるまで待つ。beforeは、終わるのを待つ前の起動。"""
        async def again():
            return await self.boot() not in (before, None)
        started = await until(again, 300)
        # 時計用の電池がないので、起動した直後は時刻が合っていない
        await shell(f'date -s @{time.time():.0f}')
        return started

    async def boot(self):
        """今の起動に付いた番号。答えなければNone。"""
        try:
            return await asyncio.wait_for(shell('cat /proc/sys/kernel/random/boot_id'), 5)
        except (OSError, TimeoutError, ValueError):
            return None


def remote(function):
    """この関数を、本体の中で動かす。stateは、次の呼び出しまで残る。"""
    source = textwrap.dedent(inspect.getsource(function).split('\n', 1)[1])

    async def call(*arguments, **options):
        reader, writer = await asyncio.open_connection(KVM, 1, limit=1 << 26)
        request = {'source': source, 'name': function.__name__, 'arguments': arguments, 'options': options}
        writer.write(json.dumps(request).encode() + b'\n')
        reply = json.loads(await reader.readline())
        writer.close()
        if 'error' in reply:
            raise RuntimeError(reply['error'])
        return reply['result']
    return call


@remote
def shell(command):
    import subprocess
    result = subprocess.run(['/bin/sh', '-c', command], stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
                            stderr=subprocess.STDOUT, text=True, errors='replace')
    return result.stdout.strip()


@remote
def listen():
    """PCに届く入力を、ここから先は残しておく。"""
    import glob
    import os
    for file in state.pop('inputs', {}):
        os.close(file)
    state['inputs'] = {}
    for path in glob.glob('/sys/class/input/event*'):
        device = os.path.realpath(path + '/device/device')
        if '/1-1:1.' in device:
            file = os.open('/dev/input/' + os.path.basename(path), os.O_RDONLY | os.O_NONBLOCK)
            state['inputs'][file] = int(device.split('/1-1:1.')[1].split('/')[0])


@remote
def heard(count, seconds=10):
    """PCに届いた入力をcount件まで待つ。1件は、USBのインターフェースの番号と、カーネルの種類、コード、値。"""
    import os
    import select
    import struct
    import time
    events = []
    end = time.monotonic() + seconds
    while len(events) < count and time.monotonic() < end:
        for file in select.select(list(state['inputs']), [], [], 0.2)[0]:
            data = os.read(file, 24 * 64)
            for _, _, kind, code, value in struct.iter_unpack('qqHHi', data):
                if kind in (1, 2, 3):
                    events.append([state['inputs'][file], kind, code, value])
    return events


@remote
def usb():
    """PCから見た、USB機器の機能ごとのドライバーと、速さ。"""
    import glob
    import os
    pc = '/sys/bus/usb/devices/1-1'
    paths = sorted(glob.glob(pc + '/1-1:1.*'), key=lambda path: int(path.rsplit('.')[-1]))
    if not os.path.exists(pc + '/speed'):
        return [[], None]
    with open(pc + '/speed') as file:
        return [[os.path.basename(os.path.realpath(path + '/driver')) for path in paths], file.read().strip()]


# 利用者のPC

class Page:
    """ブラウザーの1つのタブ。利用者と同じように、見えているものをマウスとキーボードで操作する。"""

    def __init__(self, session, address):
        self.session, self.address = session, address
        self.replies, self.count, self.troubles = {}, 0, collections.Counter()

    async def connect(self):
        self.socket = await self.session.ws_connect(self.address, max_msg_size=0)
        self.reader = asyncio.create_task(self.read())
        for domain in 'Page', 'Runtime', 'Log', 'DOM':
            await self.call(domain + '.enable')
        await self.call('Emulation.setDeviceMetricsOverride', width=1440, height=900, deviceScaleFactor=1, mobile=False)

    async def read(self):
        async for message in self.socket:
            message = json.loads(message.data)
            if 'id' in message:
                self.replies.pop(message['id']).set_result(message)
            elif message['method'] == 'Runtime.exceptionThrown':
                details = message['params']['exceptionDetails']
                self.troubles[details.get('exception', {}).get('description', details['text'])] += 1

    async def call(self, method, **parameters):
        self.count += 1
        number, reply = self.count, asyncio.get_running_loop().create_future()
        self.replies[number] = reply
        await self.socket.send_json({'id': number, 'method': method, 'params': parameters})
        message = await asyncio.wait_for(reply, 60)
        if 'error' in message:
            raise RuntimeError(f"{method}: {message['error']}")
        return message['result']

    async def js(self, expression):
        reply = await self.call('Runtime.evaluate', expression=expression, awaitPromise=True, returnByValue=True)
        if 'exceptionDetails' in reply:
            raise RuntimeError(f"{expression}: {reply['exceptionDetails']}")
        return reply['result'].get('value')

    async def open(self, path):
        await self.call('Page.navigate', url=URL + path)

    async def at(self, path, seconds=60):
        """この場所が開き終わるまで待つ。"""
        async def there():
            return await self.js('document.readyState == "complete" && location.pathname') == path
        return await until(there, seconds)

    async def seen(self, selector, seconds=30):
        """見えていて、押せるようになるまで待ち、真ん中の位置を返す。"""
        async def place():
            return await self.js('''(() => {
                const element = document.querySelector(%s);
                if (!element || (element.control || element).disabled) return null;
                element.scrollIntoView({block: 'nearest'});
                const box = element.getBoundingClientRect(), x = box.x + box.width / 2, y = box.y + box.height / 2;
                const top = document.elementFromPoint(x, y);
                return top && (element.contains(top) || top.contains(element) ||
                    [...element.labels || []].some(label => label.contains(top))) ? [x, y] : null;
            })()''' % json.dumps(selector))
        place = await until(place, seconds)
        if not place:
            await self.screenshot('missing')
            raise RuntimeError(f'{selector}が見えない({WORK}/missing.png)')
        return place

    async def mouse(self, kind, x, y, **more):
        await self.call('Input.dispatchMouseEvent', type=kind, x=x, y=y, **more)

    async def click(self, selector):
        x, y = await self.seen(selector)
        await self.mouse('mouseMoved', x, y)
        await self.mouse('mousePressed', x, y, button='left', clickCount=1)
        await self.mouse('mouseReleased', x, y, button='left', clickCount=1)

    async def write(self, selector, text):
        await self.click(selector)
        await self.js(f'document.querySelector({json.dumps(selector)}).select()')
        await self.call('Input.insertText', text=text)

    async def key(self, code, key, number, **more):
        for kind in 'rawKeyDown', 'keyUp':
            await self.call('Input.dispatchKeyEvent', type=kind, code=code, key=key, windowsVirtualKeyCode=number, **more)

    async def slide(self, name, value):
        """スライダーを、この値まで動かす。"""
        await self.js(f'''(() => {{ const slider = document.getElementById('{name}');
            slider.value = {value}; slider.dispatchEvent(new Event('input')); slider.dispatchEvent(new Event('change')); }})()''')

    async def screenshot(self, name):
        picture = await self.call('Page.captureScreenshot', format='png')
        with open(f'{WORK}/{name}.png', 'wb') as file:
            file.write(base64.b64decode(picture['data']))

    async def login(self, user=USER, password=PASSWORD):
        await self.open('/')
        await self.at('/login/')
        await self.write('#user-input', user)
        await self.write('#passwd-input', password)
        await self.click('#login-button')

    async def answer(self, button='ok'):
        """確認の窓に答え、書いてあったことを返す。"""
        await self.seen(f'[data-x-wm-modal-{button}]')
        text = await self.js("document.querySelector('.modal-content').innerText")
        await self.click(f'[data-x-wm-modal-{button}]')
        return text

    async def menu(self, name, opened=True):
        """KVMの画面の上に並ぶメニューの1つを、開くか閉じる。"""
        button = f'#{name}-dropdown .menu-button'
        if await self.js(f"document.querySelector('{button}').classList.contains('menu-button-pressed')") != opened:
            await self.click(button)


class Browser:
    """Chromium。マイクには、決まった音が鳴る代わりのものを使う。"""

    async def __aenter__(self):
        self.process = await asyncio.create_subprocess_exec(
            'chromium', '--headless=new', '--no-sandbox', '--remote-debugging-port=9222', '--user-data-dir=/tmp/browser',
            '--ignore-certificate-errors', '--autoplay-policy=no-user-gesture-required',
            '--use-fake-device-for-media-stream', '--use-fake-ui-for-media-stream', 'about:blank',
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.session = aiohttp.ClientSession()
        self.root = Page(self.session, (await until(self.version))['webSocketDebuggerUrl'])
        self.root.socket = await self.session.ws_connect(self.root.address, max_msg_size=0)
        self.root.reader = asyncio.create_task(self.root.read())
        return self

    async def __aexit__(self, *error):
        await self.session.close()
        self.process.kill()
        await self.process.wait()

    async def version(self):
        with contextlib.suppress(aiohttp.ClientError):
            async with self.session.get('http://127.0.0.1:9222/json/version') as reply:
                return await reply.json()

    async def page(self):
        """ほかの利用者とは別の、新しい窓。"""
        context = (await self.root.call('Target.createBrowserContext'))['browserContextId']
        target = (await self.root.call('Target.createTarget', url='about:blank', browserContextId=context))['targetId']
        page = Page(self.session, f'ws://127.0.0.1:9222/devtools/page/{target}')
        page.target = target
        await page.connect()
        return page

    async def close(self, page):
        check('ページのプログラムにエラーがない', dict(page.troubles), {})
        await self.root.call('Target.closeTarget', targetId=page.target)


class Api:
    """APIを使うプログラム。"""

    async def __aenter__(self):
        self.session = aiohttp.ClientSession(
            connector=aiohttp.TCPConnector(ssl=False), cookie_jar=aiohttp.CookieJar(unsafe=True),
            timeout=aiohttp.ClientTimeout(total=120))
        return self

    async def __aexit__(self, *error):
        await self.session.close()

    async def ask(self, method, path, **options):
        """答えのHTTPの番号と、中身。"""
        async with self.session.request(method, URL + path, allow_redirects=False, **options) as reply:
            return reply.status, await reply.read()

    async def get(self, path, **options):
        status, data = await self.ask('GET', '/api' + path, **options)
        if status != 200:
            raise RuntimeError(f'{path}: {status} {data[:500]!r}')
        return json.loads(data)['result']

    async def post(self, path, **options):
        return (await self.ask('POST', '/api' + path, **options))[0]

    async def login(self, user=USER, password=PASSWORD):
        return await self.post('/auth/login', data={'user': user, 'passwd': password})


# 映すもの

def draw(name, size, colour, text):
    """10秒の動画。左上に色と、何枚目かを表す9個の四角がある。"""
    width, height = size
    base = Image.new('RGB', size, (40, 40, 40))
    pen = ImageDraw.Draw(base)
    pen.rectangle((0, 0, 63, 31), colour)
    pen.text((width / 2, height / 2), text, (255, 255, 255), ImageFont.load_default(96), 'mm')
    encode = subprocess.Popen([
        'ffmpeg', '-v', 'error', '-y', '-f', 'rawvideo', '-pix_fmt', 'rgb24', '-s', f'{width}x{height}', '-r', '30', '-i', '-',
        '-c:v', 'libx264', '-preset', 'veryfast', '-profile:v', 'baseline', '-pix_fmt', 'yuv420p', '-g', '300',
        '-x264-params', 'aud=1:slices=1:sliced-threads=0:scenecut=0', f'{name}.h264',
        '-c:v', 'mjpeg', '-q:v', '4', '-pix_fmt', 'yuvj420p', '-f', 'mjpeg', f'{name}.mjpeg'], stdin=subprocess.PIPE)
    for number in range(300):
        picture = base.copy()
        pen = ImageDraw.Draw(picture)
        for bit in range(9):
            pen.rectangle((80 + 32 * bit, 0, 111 + 32 * bit, 31), (255,) * 3 if number >> bit & 1 else (0,) * 3)
        encode.stdin.write(picture.tobytes())
    encode.stdin.close()
    if encode.wait():
        sys.exit('ffmpegが失敗した')
    with open(f'{name}.json', 'w') as file:
        json.dump(size, file)


def prepare(directory):
    """本体のディスクに入れるファイルを作る(run.shが呼ぶ)。"""
    os.chdir(directory)
    draw('first', (1280, 720), (255, 0, 0), 'HELLO 12345')
    draw('second', (1024, 768), (0, 0, 255), 'SECOND')
    with open('pwd', 'w') as file:
        json.dump({'username': USER, 'password': bcrypt.hashpw(PASSWORD.encode(), bcrypt.gensalt(10)).decode()}, file)


PICTURE = '''(() => {
    const mode = document.querySelector('input[name=stream-mode-radio]:checked').value;
    const source = document.getElementById({janus: 'stream-video', media: 'stream-canvas', mjpeg: 'stream-image'}[mode]);
    const width = source.videoWidth || source.naturalWidth || source.width;
    const height = source.videoHeight || source.naturalHeight || source.height;
    const canvas = document.createElement('canvas'), context = canvas.getContext('2d');
    canvas.width = width;
    canvas.height = height;
    context.drawImage(source, 0, 0);
    const at = (x, y) => [...context.getImageData(x, y, 1, 1).data].slice(0, 3).map(value => value > 128);
    let number = 0;
    for (let bit = 0; bit < 9; bit++) number |= at(96 + 32 * bit, 16)[0] << bit;
    return {mode, size: [width, height], colour: at(16, 16), number};
})()'''
# 3秒の間に、何枚目かを表す四角が変わった回数
CHANGES = '''(async () => {
    let last, count = -1;
    for (const end = Date.now() + 3000; Date.now() < end; await new Promise(resolve => setTimeout(resolve, 10))) {
        const {number} = %s;
        count += number != last;
        last = number;
    }
    return count;
})()''' % PICTURE
FIRST = {'size': [1280, 720], 'colour': [True, False, False]}
SECOND = {'size': [1024, 768], 'colour': [False, False, True]}


async def shows(page, mode, clip, seconds=40):
    """画面に、この動画が、止まらずに映っている。"""
    async def rate():
        picture = await page.js(PICTURE)
        if picture and picture | {'number': 0} == clip | {'mode': mode, 'number': 0}:
            frames = await page.js(CHANGES) // 3
            return frames if frames > 10 else None
    if not (frames := await until(rate, seconds)):
        await page.screenshot('wrong-picture')
        return await page.js(PICTURE)
    print(f'   {mode}: 1秒に{frames}枚')
    return True


# 場面

async def login(browser):
    """ログインと、ログインしていない人に見せないもの。"""
    async with Api() as api:
        async with api.session.get(f'http://{KVM}/', allow_redirects=False) as reply:
            check('HTTPはHTTPSへ送る', (reply.status, reply.headers['Location']), (301, URL + '/'))
        check('ログインしていなければログインの画面へ送る', (await api.ask('GET', '/'))[0], 302)

        source = 'target/stage/pikvm/python/kvmd/apps/kvmd/api'
        routes = set()
        for path in subprocess.run(['find', source, '-name', '*.py'], capture_output=True, text=True).stdout.split():
            with open(path) as file:
                routes |= set(re.findall(r'exposed_http\("(\w+)", "([^"]+)"', file.read()))
        check('APIの一覧が読める', len(routes) > 50)
        for path in subprocess.run('grep -rhoP "location (= )?\\\\K/\\\\S+" target/stage/pikvm/share/nginx '
                                   'target/stage/pikvm/share/extras', shell=True, capture_output=True, text=True).stdout.split():
            routes.add(('GET', '..' + path))
        open_routes = {}
        for method, path in sorted(routes):
            path = re.sub(r'\{\w+\}', 'x', path)
            path = path if path.startswith('/redfish') else path.removeprefix('..') if path.startswith('..') else '/api' + path
            status, _ = await api.ask(method, path)
            if status not in (401, 302, 403, 404, 405):
                open_routes[f'{method} {path}'] = status
        check('ログインしていない人に開いているのは、ログインの画面とRedfishの入口だけ', open_routes, {
            'GET /login': 301, 'POST /api/auth/login': 400, 'GET /share': 301, 'GET /share/css/user.css': 200,
            'GET /favicon.ico': 200, 'GET /robots.txt': 200, 'GET /redfish/v1': 200})

        check('違うパスワード', await api.login(password='x'), 403)
        check('違う名前', await api.login(user='root'), 403)
        check('空の名前', await api.login(user=''), 400)
        check('空のパスワード', await api.login(password=''), 403)
        check('改行の入ったパスワード', await api.login(password='a\nb'), 400)
        check('とても長いパスワード', await api.login(password=PASSWORD + 'x' * 400), 403)
        check('でたらめな中身', await api.post('/auth/login', data=os.urandom(3000)), 400)
        check('大きすぎる中身', await api.post('/auth/login', data=os.urandom(1 << 21)), 413)
        check('間違えただけでは、ログインの印は付かない', await shell('cat /run/open-nanokvm-atx/login'), '')

        start = time.monotonic()
        check('同時に試しても、1つずつ確かめる',
              await asyncio.gather(*[api.login(password=str(n)) for n in range(4)]), [403] * 4)
        check('間違いごとに2秒待たせる', time.monotonic() - start > 8)
        start = time.monotonic()
        answers = await asyncio.gather(*[api.ask(
            'GET', '/', headers={'X-Real-IP': f'198.51.100.{n}'}, auth=aiohttp.BasicAuth(USER, str(n), 'utf-8')) for n in range(4)])
        check('ページに付けたパスワードが違えば、ログインの画面へ送る', [status for status, _ in answers], [302] * 4)
        check('ほかのアドレスを名乗っても、同じだけ待たせる', time.monotonic() - start > 8)
        check('APIで正しいパスワード', await api.login(), 200)
        check('ログインの印が付く', await shell('cat /run/open-nanokvm-atx/login'), '1')
        info = await api.get('/info?legacy=0')
        check('ログインしたあとの情報', (info['auth'], info['meta']),
              ({'enabled': True}, {'server': {'host': await shell('hostname')}}))
        check('本体の温度', info['health']['temp']['cpu'], 61.5)
        check('ログアウト', await api.post('/auth/logout'), 200)
        check('ログアウトしたあと', (await api.ask('GET', '/api/info'))[0], 403)
    async with Api() as api:
        check('要求ごとにパスワードを付ける', (await api.ask(
            'GET', '/api/info', auth=aiohttp.BasicAuth(USER, PASSWORD, 'utf-8')))[0], 200)
        check('要求に違うパスワードを付ける', (await api.ask(
            'GET', '/api/info', auth=aiohttp.BasicAuth(USER, 'x', 'utf-8')))[0], 403)

    page = await browser.page()
    await page.login(password='違う')
    check('違うパスワードの説明', 'Invalid username, password' in await page.answer())
    await page.write('#passwd-input', PASSWORD)
    await page.click('#login-button')
    check('正しく打ち直すと入れる', await page.at('/'))
    await page.seen('#logout-button')
    await page.screenshot('index')
    tiles = await page.js("[...document.querySelectorAll('#apps a')].map(tile => tile.innerText.trim())")
    check('最初の画面に並ぶもの', tiles, ['KVM', 'Terminal', 'VNC', 'Logout'])
    await page.click('#logout-button')
    check('画面からログアウトする', await page.at('/login/'))
    await browser.close(page)


async def kvm(browser):
    """ログインして、KVMの画面を開く。"""
    page = await browser.page()
    await page.login()
    await page.at('/')
    await page.open('/kvm/')
    await page.at('/kvm/')
    return page


async def choose(page, mode):
    """映像の送り方を選ぶ。"""
    await page.menu('system')
    await page.click(f'label[for=stream-mode-radio-{mode}]')
    await page.menu('system', False)


@remote
def show(**settings):
    """代わりの映像プログラムに映すものを変える。"""
    import os
    for name, value in settings.items():
        path = '/run/test-video/' + name.replace('_', '-')
        if value:
            with open(path, 'w') as file:
                file.write(value)
        elif os.path.exists(path):
            os.unlink(path)


async def commands():
    """映像プログラムが、これまでに受け取った設定。"""
    return (await shell('cat /run/test-video/commands')).splitlines()


async def video(browser):
    """映像の3つの送り方と、その設定。"""
    page = await kvm(browser)
    check('はじめはWebRTCで映る', await shows(page, 'janus', FIRST, 90))
    await page.screenshot('kvm')
    for mode in 'media', 'mjpeg', 'janus':
        await choose(page, mode)
        check(f'{mode}で映る', await shows(page, mode, FIRST))
        await show(clip='second')
        check(f'{mode}: PCが解像度を変えたあと', await shows(page, mode, SECOND))
        await show(no_signal='1')

        async def offline():
            return 'No video from host' in await page.js("document.getElementById('stream-info').innerText")
        check(f'{mode}: 映像が来ないことを知らせる', await until(offline))
        await show(no_signal='', clip='')
        check(f'{mode}: 映像が戻ったあと', await shows(page, mode, FIRST))

    await show(failure='test')
    await asyncio.sleep(3)
    await show(failure='')
    check('符号化に失敗したあと', await shows(page, 'janus', FIRST))
    await shell('systemctl kill -s KILL test-video')
    check('映像プログラムが落ちたあと', await shows(page, 'janus', FIRST))
    await shell('systemctl kill -s KILL --kill-whom=all kvmd-janus')
    check('janusが落ちたあと', await shows(page, 'janus', FIRST, 90))

    for mode, name, value, command in (('janus', 'h264-bitrate', 3000, 'bitrate 3000'), ('janus', 'h264-gop', 25, 'gop 25'),
                                       ('janus', 'desired-fps', 20, 'fps 20'), ('mjpeg', 'quality', 45, 'quality 45'),
                                       ('mjpeg', 'desired-fps', 0, 'fps 0')):
        await choose(page, mode)
        before = len(await commands())
        await page.slide(f'stream-{name}-slider', value)

        async def arrived():
            return command in (await commands())[before:]
        check(f'設定が映像プログラムに届く: {command}', await until(arrived))
        check('設定を変えたあと', await shows(page, mode, FIRST))

    async def displayed():
        """本体の小さな画面が使う値(crates/ui)。"""
        state = json.loads(await shell('curl -s --unix-socket /run/kvmd/ustreamer.sock http://x/state'))['result']
        return (state['stream']['clients'], state['stream']['queued_fps'] > 5, state['encoder']['quality'],
                state['sinks']['h264']['has_clients'], state['h264']['fps'] > 5, state['h264']['bitrate'])
    check('本体の画面に、MJPEGで見ていると出せる', (await displayed())[:4], (1, True, 45, False))
    await choose(page, 'janus')
    check('もう一度WebRTCで映る', await shows(page, 'janus', FIRST))
    check('本体の画面に、H.264で見ていると出せる', await displayed(), (0, False, 45, True, True, 3000))
    await browser.close(page)

    async with Api() as api:
        await api.login()
        status, data = await api.ask('GET', '/api/streamer/snapshot')
        check('スクリーンショット', (status, Image.open(io.BytesIO(data)).size), (200, (1280, 720)))
        status, data = await api.ask('GET', '/api/streamer/snapshot?preview=1&preview_max_width=320')
        check('小さなスクリーンショット', (status, Image.open(io.BytesIO(data)).size), (200, (320, 180)))
        status, data = await api.ask('GET', '/api/streamer/snapshot?ocr=1&ocr_langs=eng')
        check('画面の文字を読む', (status, data.decode().strip()), (200, 'HELLO 12345'))


async def sound(browser):
    """HDMIの音を聞くのと、マイクでPCに話すの。"""
    page = await kvm(browser)
    check('映っている', await shows(page, 'janus', FIRST, 90))
    await shell('systemd-run -q --unit=test-tone speaker-test -D plughw:HDMI,1 -c 2 -r 48000 -t sine -f 1000')
    await page.menu('system')
    await page.click('label[for=stream-multimedia-switch]')
    listening = '''(async () => {
        const video = document.getElementById('stream-video');
        if (!video.srcObject || !video.srcObject.getAudioTracks().length) return null;
        const context = new AudioContext(), analyser = context.createAnalyser();
        context.createMediaStreamSource(video.srcObject).connect(analyser);
        analyser.fftSize = 4096;
        await new Promise(resolve => setTimeout(resolve, 1000));
        const levels = new Float32Array(analyser.frequencyBinCount);
        analyser.getFloatFrequencyData(levels);
        const loudest = levels.indexOf(Math.max(...levels)), rate = context.sampleRate;
        await context.close();
        return levels[loudest] > -60 ? Math.round(loudest * rate / 4096 / 50) * 50 : null;
    })()'''
    check('HDMIの音が聞こえる(Hz)', await until(lambda: page.js(listening), 60), 1000)

    await toggle(page, 'uac2.usb0')
    check('PCにマイクが見える', await until(lambda: functions('snd-usb-audio')))
    # ページは、Multimediaを入れたときに、マイクが使えるかを調べる
    await page.menu('system')
    await page.click('label[for=stream-multimedia-switch]')
    await page.click('label[for=stream-multimedia-switch]')
    await page.click('label[for=stream-mic-switch]')
    check('PCに、マイクの音が届く', await until(microphone, 60))
    await page.click('label[for=stream-mic-switch]')
    await asyncio.sleep(5)
    check('マイクを切ったあとは、届かない', await microphone(), False)
    await toggle(page, 'uac2.usb0')
    await shell('systemctl stop test-tone')
    check('映像は続いている', await shows(page, 'janus', FIRST))
    await browser.close(page)


@remote
def microphone():
    """PCが、マイクから3秒録音する。何か聞こえれば真。"""
    import array
    import subprocess
    recorded = subprocess.run(['arecord', '-q', '-D', 'plughw:NanoKVMPro', '-f', 'S16_LE', '-r', '48000', '-c', '1', '-d', '3',
                               '-t', 'raw'], capture_output=True, timeout=30).stdout
    return max(map(abs, array.array('h', recorded[:len(recorded) // 2 * 2])), default=0) > 1000


async def functions(driver):
    return driver in (await usb())[0]


async def toggle(page, channel):
    """Optionsメニューのスイッチを切り替え、本体が答えるまで待つ。"""
    await page.menu('gpio')
    name = f'[data-gpio-channel="{channel}"]'

    async def ready():
        return await page.js(f"(() => {{ const input = document.querySelector('{name}'); return input && !input.disabled && [input.id, input.checked]; }})()")
    identifier, before = await until(ready)
    await page.click(f'label[for="{identifier}"]')

    async def changed():
        state = await ready()
        return state and state[1] != before
    check(f'{channel}が切り替わる', await until(changed))
    await page.menu('gpio', False)


KEY, WHEEL, X, Y = 1, 8, 0, 1
KEYBOARD, ABSOLUTE, RELATIVE = 0, 1, 2


async def typing(browser):
    """キーボードとマウス。"""
    page = await kvm(browser)
    check('映っている', await shows(page, 'janus', FIRST, 90))
    x, y = await page.seen('#stream-box')

    await listen()
    await page.click('#stream-box')
    await heard(99, 3)
    await page.call('Input.dispatchKeyEvent', type='rawKeyDown', code='ShiftLeft', key='Shift', windowsVirtualKeyCode=16)
    await page.key('KeyA', 'A', 65, modifiers=8)
    await page.call('Input.dispatchKeyEvent', type='keyUp', code='ShiftLeft', key='Shift', windowsVirtualKeyCode=16)
    check('キーを、押した順にPCへ送る', [event for event in await heard(12) if event[1] == 1],
          [[KEYBOARD, KEY, 42, 1], [KEYBOARD, KEY, 30, 1], [KEYBOARD, KEY, 30, 0], [KEYBOARD, KEY, 42, 0]])

    frame = await page.js('''(() => { const box = document.getElementById('stream-video').getBoundingClientRect();
        return [box.x, box.y, box.width, box.height]; })()''')
    # 右下の隅は、窓の大きさを変えるつまみ
    for name, across, down in (('左上', 0, 0), ('真ん中', 0.5, 0.5), ('右下', 0.95, 0.95)):
        await page.mouse('mouseMoved', frame[0] + across * frame[2] + 1, frame[1] + down * frame[3] + 1)
        await asyncio.sleep(1)
        place = {event[2]: event[3] / 32767 for event in await heard(99, 1) if event[:2] == [ABSOLUTE, 3]}
        good = abs(place.get(X, 9) - across) < 0.02 and abs(place.get(Y, 9) - down) < 0.02
        check(f'マウスを{name}に動かす', good or place)
    for button, code in ('left', 272), ('right', 273), ('middle', 274):
        await page.mouse('mousePressed', x, y, button=button, clickCount=1)
        await page.mouse('mouseReleased', x, y, button=button, clickCount=1)
        check(f'マウスの{button}ボタン', [event for event in await heard(4, 3) if event[1] == KEY],
              [[ABSOLUTE, KEY, code, 1], [ABSOLUTE, KEY, code, 0]])
    await page.mouse('mouseWheel', x, y, deltaX=0, deltaY=120)
    check('ホイール', [event[:3] for event in await heard(1, 5) if event[2] == WHEEL], [[ABSOLUTE, 2, WHEEL]])

    await page.menu('system')
    await page.click('#hid-outputs-mouse-box label:last-of-type')
    async with Api() as api:
        await api.login()

        async def relative():
            return not (await api.get('/hid'))['mouse']['absolute']
        check('相対座標のマウスに切り替える', await until(relative))
        await listen()
        await api.post('/hid/events/send_mouse_relative?delta_x=5&delta_y=-3')
        check('相対座標で動かす', (await heard(2, 5))[:2], [[RELATIVE, 2, X, 5], [RELATIVE, 2, Y, -3]])
        await page.click('#hid-outputs-mouse-box label:first-of-type')
        check('絶対座標に戻す', await until(lambda: absent(relative)))
        await listen()
        await api.post('/hid/events/send_shortcut?keys=ControlLeft,AltLeft,Delete')
        check('Ctrl+Alt+Del', [event[2:] for event in await heard(18) if event[1] == KEY],
              [[29, 1], [56, 1], [111, 1], [111, 0], [56, 0], [29, 0]])

    await listen()
    await page.menu('text')
    await page.write('#hid-pak-text', 'Hi!')
    await page.click('#hid-pak-button')
    await page.answer()
    typed = [event[2] for event in await heard(30) if event[1] == KEY and event[3] == 1]
    check('文章を打つ', typed, [42, 35, 23, 42, 2])
    await browser.close(page)


async def absent(condition):
    return not await condition()


async def power(browser):
    """電源とリセットのボタンと、2つのLED。"""
    page = await kvm(browser)
    for button, name, expected in (('atx-power-button', 'atx-power', 1), ('atx-power-button-long', 'atx-power', 5),
                                   ('atx-reset-button', 'atx-reset', 1)):
        await page.menu('atx')
        await page.click('#' + button)
        pressed = asyncio.create_task(press(name))
        await asyncio.sleep(0.5)
        await page.answer()
        check(f'{button}を押している秒数', round(await pressed), expected)
    await led('atx-power-led', True)
    check('電源のLEDが点く', await until(lambda: page.js("document.getElementById('atx-power-led').className == 'led-green'")))
    await led('atx-hdd-led', True)
    check('ディスクのLEDが点く', await until(lambda: page.js("document.getElementById('atx-hdd-led').className == 'led-red'")))
    await led('atx-power-led', False)
    await led('atx-hdd-led', False)
    check('LEDが消える', await until(lambda: page.js("document.getElementById('atx-power-led').className == 'led-gray'")))
    await browser.close(page)


@remote
def press(name):
    """ATXの線が押されるのを待ち、押していた秒数を返す。"""
    import time
    start = None
    end = time.monotonic() + 20
    while time.monotonic() < end:
        with open(f'/run/test-board/{name}/value') as file:
            on = file.read().strip() == '1'
        if on and start is None:
            start = time.monotonic()
        if not on and start is not None:
            return time.monotonic() - start
        time.sleep(0.01)
    return -1


async def led(name, on):
    await shell(f"echo pull-{'down' if on else 'up'} > /run/test-board/{name}/pull")


async def drive(browser):
    """本体に置いたイメージを、CDやUSBメモリーとしてPCに見せる。"""
    image = os.urandom(3 << 20)
    digest = hashlib.sha256(image).hexdigest()
    with open('/tmp/試験 1.iso', 'wb') as file:
        file.write(image)
    page = await kvm(browser)
    await page.menu('msd')
    check('つながらない「Bind remote image」は出さない', await page.js(
        "document.getElementById('msd-remote-select-button').checkVisibility()"), False)

    async def choices():
        return await page.js("""(() => { const selector = document.getElementById('msd-image-selector');
            return selector.disabled ? null : [selector.value, [...selector.options].map(option => option.value)]; })()""")

    async def chosen(name):
        now = await choices()
        return now and now[0] == name
    await page.click('#msd-new-select-button')
    await page.seen('#msd-new-file')
    field = await page.call('Runtime.evaluate', expression="document.getElementById('msd-new-file')")
    await page.call('DOM.setFileInputFiles', files=['/tmp/試験 1.iso'], objectId=field['result']['objectId'])
    await page.click('#msd-new-upload-button')
    check('イメージを送ると、選ばれる', await until(lambda: chosen('試験 1.iso'), 60))
    await page.click('#msd-connect-button')
    check('CDとして見える', await until(lambda: reads('sr0', len(image))), digest)
    check('つないでいる印', await until(lambda: page.js("document.getElementById('msd-led').className == 'led-green'")))
    await page.screenshot('drive')
    await page.click('#msd-disconnect-button')
    check('PCから取り出される', await until(lambda: matches(lambda: reads('sr0', len(image)), None)))

    web = await asyncio.start_server(serve(image), PC, 8000)
    await page.click('#msd-new-select-button')
    await page.write('#msd-new-url', f'http://{PC}:8000/memory.img')
    await page.click('#msd-new-upload-button')
    check('URLを渡すと、本体が取りに行く', await until(lambda: chosen('memory.img'), 60))
    web.close()
    await page.click('label[for=msd-mode-radio-0]')
    await page.click('label[for=msd-rw-switch]')
    await until(lambda: page.js("document.getElementById('msd-rw-switch').checked"))
    await page.click('#msd-connect-button')
    await until(lambda: page.js("document.getElementById('msd-led').className == 'led-green'"))
    # CDからUSBメモリーに替わったことは、USBをつなぎ直すまでPCに伝わらない
    await toggle(page, 'mass_storage.usb0')
    await toggle(page, 'mass_storage.usb0')
    check('USBメモリーとして見える', await until(lambda: reads('sda', len(image))), digest)
    await shell('printf written | dd of=/dev/sda conv=fsync,notrunc bs=8 seek=100')
    await page.menu('msd')
    await page.click('#msd-disconnect-button')
    check('PCから抜かれる', await until(lambda: matches(lambda: reads('sda', len(image)), None)))

    async with Api() as api:
        await api.login()

        async def idle():
            return not (await api.get('/msd'))['busy']
        await until(idle)
        status, data = await api.ask('GET', '/api/msd/read', params={'image': 'memory.img'})
        check('PCが書いたものを、手元に取り出す',
              (status, data == image[:800] + b'written' + image[807:]), (200, True))
        await until(idle)
        check('同じ名前では送れない', await api.post('/msd/write', params={'image': 'memory.img'}, data=b'x'), 400)
        check('親のフォルダーには書けない', await api.post('/msd/write', params={'image': '../etc/x'}, data=b'x'), 400)
        await shell('fallocate -l $(( $(df --output=avail -B1 /data | tail -1) - 50000000 )) /data/big.img')
        status, data = await api.ask('POST', '/api/msd/write', params={'image': 'large.iso'}, data=bytes(60 << 20))
        check('空きが足りなければ、理由を言って断る', (status, b'space' in data), (400, True))
        check('断ったときに、何も残さない', await shell('ls -A /data'), 'big.img\nmemory.img\n試験 1.iso')
        await shell('rm /data/big.img')

        await shell('mkdir -m 700 /data/old')
        await asyncio.sleep(3)
        check('kvmdが読めないフォルダーがあっても、使える', (await api.get('/msd'))['online'])
        await shell('rmdir /data/old')

    for name in 'memory.img', '試験 1.iso':
        await until(choices)
        await page.js(f"""(() => {{ const selector = document.getElementById('msd-image-selector');
            selector.value = '{name}'; selector.dispatchEvent(new Event('change')); }})()""")
        await until(lambda: chosen(name))
        await page.click('#msd-remove-button')
        await page.answer()

        async def gone():
            now = await choices()
            return now and name not in now[1]
        check(f'{name}を消す', await until(gone))
    check('何も残らない', await shell('ls -A /data'), '')
    await browser.close(page)


async def matches(condition, expected):
    return await condition() == expected


def serve(content):
    """決まった中身だけを返すWebサーバー。"""
    async def answer(reader, writer):
        await reader.readuntil(b'\r\n\r\n')
        writer.write(b'HTTP/1.1 200 OK\r\nContent-Length: %d\r\nConnection: close\r\n\r\n' % len(content) + content)
        await writer.drain()
        writer.close()
    return answer


@remote
def reads(device, size):
    """PCから見たドライブの、先頭の部分のSHA-256。何も入っていなければNone。"""
    import hashlib
    try:
        with open('/dev/' + device, 'rb') as file:
            return hashlib.sha256(file.read(size)).hexdigest()
    except OSError:
        return None


async def options(browser):
    """Optionsメニュー。"""
    page = await kvm(browser)
    before = ['usbhid'] * 3 + ['usb-storage']
    check('はじめにPCに見せるもの', (await usb())[0], before)
    check('USBはfull-speed', (await usb())[1], '12')
    for channel, driver in (('hid.usb0', 'usbhid'), ('hid.usb1', 'usbhid'), ('hid.usb2', 'usbhid'),
                            ('mass_storage.usb0', 'usb-storage')):
        without = list(before)
        without.remove(driver)
        await toggle(page, channel)
        check(f'{channel}を切る', await until(lambda: matches(devices, sorted(without))))
        await toggle(page, channel)
        check(f'{channel}を戻す', await until(lambda: matches(devices, sorted(before))))
    await listen()
    async with Api() as api:
        await api.login()
        await api.post('/hid/events/send_key?key=KeyB')
    check('戻したあとも、キーボードが使える', len(await heard(4)) > 0)

    await toggle(page, 'ncm.usb0')
    await toggle(page, 'uac2.usb0')
    check('すべてを同時に使える', await until(lambda: matches(
        devices, sorted(before + ['cdc_ncm'] * 2 + ['snd-usb-audio'] * 2))))
    addresses = await shell('cat /sys/class/net/*/address')
    check('ネットワークのMACアドレスは、純正と同じ', [
        address in addresses.splitlines() for address in ('48:6f:73:74:50:43', '42:61:64:55:53:42')], [True, True])
    await toggle(page, 'ncm.usb0')
    await toggle(page, 'uac2.usb0')

    await toggle(page, 'ssh')
    check('SSHを入れる', await until(lambda: port(22)))
    await toggle(page, 'ssh')
    check('SSHを切る', await until(lambda: absent(lambda: port(22))))
    name = await shell('hostname')
    check('mDNSで、本体の名前が引ける', announced(name))
    await toggle(page, 'mdns')
    check('mDNSを切る', announced(name), False)
    await toggle(page, 'mdns')
    check('mDNSを入れる', await until(lambda: asyncio.to_thread(announced, name)))
    await toggle(page, 'loopout')
    check('モニターへの出力を切る', await shell('cat /proc/lt6911_info/loopout_power /proc/lt6911_info/hdmi_power'), 'off\non')
    await toggle(page, 'loopout')
    check('モニターへの出力を戻す', await shell('cat /proc/lt6911_info/loopout_power /proc/lt6911_info/hdmi_power'), 'on\non')
    await page.menu('gpio')
    await shell('echo unchanged > /proc/lt6911_info/power')
    await page.click('[data-gpio-channel="hdmi"]')
    check('HDMIのやり直しは、確かめてから', 'Are you sure' in await page.answer('cancel'))
    await asyncio.sleep(2)
    check('やめれば、何もしない', await shell('cat /proc/lt6911_info/power'), 'unchanged')
    await page.menu('gpio')
    await page.click('[data-gpio-channel="hdmi"]')
    await page.answer()
    check('HDMIのやり直し', await until(lambda: matches(lambda: shell('cat /proc/lt6911_info/power'), 'on')))
    await browser.close(page)


async def devices():
    return sorted((await usb())[0])


def announced(name):
    """LANのほかの機器が、mDNSで本体のアドレスを引ける。"""
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as asker:
        asker.setsockopt(socket.IPPROTO_IP, socket.IP_MULTICAST_IF, socket.inet_aton(PC))
        asker.settimeout(3)
        labels = b''.join(bytes([len(label)]) + label.encode() for label in (name, 'local', ''))
        asker.sendto(struct.pack('>6H', 0, 0, 1, 0, 0, 0) + labels + struct.pack('>2H', 1, 1), ('224.0.0.251', 5353))
        try:
            return socket.inet_aton(KVM) in asker.recv(9000)
        except TimeoutError:
            return False


async def port(number):
    try:
        _, writer = await asyncio.wait_for(asyncio.open_connection(KVM, number), 5)
    except (OSError, TimeoutError):
        return False
    writer.close()
    return True


async def access(browser):
    """画面のほかの入口。VNC、IPMI、Redfish、監視、Wake-on-LAN。"""
    loop = asyncio.get_running_loop()
    await show(clip='second')
    await listen()
    check('VNC', await loop.run_in_executor(None, vnc, USER, PASSWORD), (1024, 768))
    events = await heard(4)
    check('VNCで打つ', [event for event in events if event[1] == KEY], [[KEYBOARD, KEY, 30, 1], [KEYBOARD, KEY, 30, 0]])
    check('VNCでマウスを動かす', {event[2]: round(event[3] / 32767, 2) for event in events if event[1] == 3}, {X: 0.25, Y: 0.5})
    check('VNC: 違うパスワード', await loop.run_in_executor(None, vnc, USER, 'x'), 'refused')

    password = aiohttp.BasicAuth(USER, PASSWORD, 'utf-8')
    async with Api() as api:
        status, data = await api.ask('GET', '/redfish/v1/Systems/0', auth=password)
        check('Redfishで電源の様子を見る', (status, json.loads(data)['PowerState']), (200, 'Off'))
        pressed = asyncio.create_task(press('atx-power'))
        await asyncio.sleep(0.5)
        await api.ask('POST', '/redfish/v1/Systems/0/Actions/ComputerSystem.Reset', json={'ResetType': 'On'}, auth=password)
        check('Redfishで電源を入れる', round(await pressed), 1)
        status, data = await api.ask('GET', '/api/export/prometheus/metrics', auth=password)
        check('監視のための数字', (status, b'pikvm_atx_power 0' in data), (200, True))

    def ipmi(secret, *command):
        result = subprocess.run(['ipmitool', '-C', '3', '-I', 'lanplus', '-H', KVM, '-U', 'admin', '-P', secret, *command],
                                capture_output=True, text=True, timeout=60)
        return result.stdout.strip()
    check('IPMIは、はじめは動いていない', await shell('systemctl is-active kvmd-ipmi; ss -Hlun sport = :623'), 'inactive')
    await shell('systemctl enable --now kvmd-ipmi')
    check('IPMIは、パスワードを決めるまで動かない', await shell('systemctl is-active kvmd-ipmi'), 'inactive')
    await shell("echo 'admin:ipmi pass' >> /etc/kvmd/ipmipasswd; systemctl restart kvmd-ipmi")
    check('IPMIは、パスワードを決めると動く', await until(
        lambda: matches(lambda: loop.run_in_executor(None, ipmi, 'ipmi pass', 'power', 'status'), 'Chassis Power is off'), 60))
    pressed = asyncio.create_task(press('atx-power'))
    await loop.run_in_executor(None, ipmi, 'ipmi pass', 'power', 'on')
    check('IPMIで電源を入れる', round(await pressed), 1)
    check('IPMI: 違うパスワード', await loop.run_in_executor(None, ipmi, 'wrong', 'power', 'status'), '')
    await shell('systemctl disable --now kvmd-ipmi')
    check('IPMIは、やめられる', await shell('systemctl is-active kvmd-ipmi; ss -Hlun sport = :623'), 'inactive')

    await shell("echo 'kvmd: {wol: {mac: typo}}' > /etc/kvmd/override.yaml; "
                'systemctl restart kvmd-otg kvmd kvmd-media kvmd-janus kvmd-vnc kvmd-nginx')
    check('設定を書き間違えても、動き出す', await ready())
    async with Api() as api:
        check('設定を書き間違えても、ログインできる', await api.login(), 200)
    check('どこを書き間違えたかが分かる', "Invalid value 'typo'" in await shell('kvmd -m'))
    await shell(': > /etc/kvmd/override.yaml; kvmd-override --set kvmd/wol/mac=02:00:00:00:00:01 '
                'vnc/memsink/jpeg/sink= vnc/memsink/h264/sink=; systemctl restart kvmd kvmd-vnc')
    page = await browser.page()
    await page.open('/')
    check('kvmdが動き出すまでの画面', 'PiKVM is starting' in await page.js('document.body.innerText'))
    check('動き出すと、ひとりでにログインの画面になる', await page.at('/login/'))
    await browser.close(page)
    await until(lambda: port(5900))
    check('共有メモリーを使わないVNC', await loop.run_in_executor(None, vnc, USER, PASSWORD), (1024, 768))
    await show(clip='')
    page = await kvm(browser)
    await page.menu('system')
    with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as listener:
        listener.bind(('', 9))
        listener.settimeout(20)
        await page.click('#system-tool-wol button')
        await page.answer()
        packet = await loop.run_in_executor(None, listener.recv, 200)
    check('Wake-on-LAN', packet, b'\xff' * 6 + bytes([2, 0, 0, 0, 0, 1]) * 16)
    await page.menu('system')
    await page.click('#system-tool-about button')
    await page.seen('#about-version')
    about = await page.js("document.getElementById('about-version').innerText")
    check('機種、版、シリアル番号', re.findall(r'(?:Platform|Firmware|Serial): *(.*)', about),
          ['NanoKVM-Pro ATX', 'open-nanokvm-atx test', 'TEST0001'])
    await browser.close(page)


def vnc(user, password):
    """VNCのアプリの役。画面の大きさを返す。Aのキーを打ち、マウスを動かしてから切る。"""
    connection = socket.create_connection((KVM, 5900), 30)

    def receive(count):
        data = b''
        while len(data) < count:
            part = connection.recv(count - len(data))
            if not part:
                raise OSError('切れた')
            data += part
        return data

    def number(kind='>L'):
        return struct.unpack(kind, receive(struct.calcsize(kind)))[0]
    receive(12)
    connection.sendall(b'RFB 003.008\n')
    if list(receive(receive(1)[0])) != [19]:
        return '暗号化しない入り方がある'
    connection.sendall(b'\x13')
    receive(2)
    connection.sendall(b'\0\2')
    receive(1)
    kinds = [number() for _ in range(receive(1)[0])]
    if kinds != [262, 259]:  # X509PlainとTLSPlain。どちらも、TLSの中でパスワードを送る
        return kinds
    connection.sendall(struct.pack('>L', 262))
    receive(1)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
    context.check_hostname = False
    context.verify_mode = ssl.CERT_NONE
    connection = context.wrap_socket(connection)
    user, password = user.encode(), password.encode()
    connection.sendall(struct.pack('>LL', len(user), len(password)) + user + password)
    if number():
        return 'refused'
    connection.sendall(b'\1')
    width, height = number('>H'), number('>H')
    receive(16)
    receive(number())
    connection.sendall(struct.pack('>BxH3l', 2, 3, 7, -23, -223))  # Tight、JPEGの画質、大きさの変更
    end = time.monotonic() + 60
    while time.monotonic() < end:
        connection.sendall(struct.pack('>BBHHHH', 3, 0, 0, 0, width, height))
        receive(4)
        _, _, width, height, encoding = struct.unpack('>HHHHl', receive(12))
        if encoding != 7:
            continue
        receive(1)
        size = shift = 0
        while (byte := receive(1)[0]) & 128:
            size |= (byte & 127) << shift
            shift += 7
        picture = Image.open(io.BytesIO(receive(size | byte << shift)))
        if picture.size == (width, height) and picture.getpixel((16, 16))[2] > 128:
            connection.sendall(struct.pack('>BxxxBBBBHHHBBBxxx', 0, 8, 8, 0, 1, 7, 7, 3, 0, 3, 6))  # 8ビットの色を頼む
            for pressed in 1, 0:
                connection.sendall(struct.pack('>BBxxL', 4, pressed, ord('a')))
            connection.sendall(struct.pack('>BBHH', 5, 0, width // 4, height // 2))
            time.sleep(1)  # すぐに切ると、届く前に捨てられる
            return picture.size
    return None


async def terminal(browser):
    """ページの中の端末。"""
    async with Api() as api:
        check('端末は、ログインしなければ開けない', (await api.ask('GET', '/extras/webterm/ttyd/ws'))[0], 401)
    page = await browser.page()
    await page.login()
    await page.at('/')
    await page.click('a[href*=webterm]')
    check('端末が開く', await page.at('/extras/webterm/ttyd/'))
    await page.seen('.xterm-screen', 60)
    check('打てるようになる', await until(lambda: page.js(
        "Boolean(window.term) && term.buffer.active.getLine(0).translateToString().includes('#')"), 60))

    async def run(command, expected):
        await page.click('.xterm-screen')
        await page.call('Input.insertText', text=command)
        await page.key('Enter', 'Enter', 13, text='\r')
        await until(lambda: matches(lambda: shell('cat /tmp/answer'), expected), 20)
        return await shell('cat /tmp/answer; rm -f /tmp/answer')
    check('rootの端末', await run('id -un > /tmp/answer', 'root'), 'root')
    check('umaskは、いつもの値', await run('umask > /tmp/answer', '0022'), '0022')
    check('日本語が使える', await run('echo あいう > /tmp/answer', 'あいう'), 'あいう')
    await page.screenshot('terminal')
    await browser.close(page)
    check('ページを閉じると、端末も終わる', await until(lambda: absent(lambda: shell('pgrep -x su'))))


async def people(browser):
    """何人かで使うときと、利用者を足すとき。"""
    pages = [await kvm(browser), await kvm(browser)]
    check('2人が同時に見る', await asyncio.gather(*[shows(page, 'janus', FIRST, 90) for page in pages]), [True, True])
    await choose(pages[1], 'media')
    check('別々の送り方でも見える', await asyncio.gather(
        shows(pages[0], 'janus', FIRST), shows(pages[1], 'media', FIRST)), [True, True])
    await listen()
    for page in pages:
        await page.click('#stream-box')
    await heard(99, 3)
    await asyncio.gather(*[page.key('KeyC', 'c', 67) for page in pages])
    check('2人の打ったキーが、どちらも届く', len([event for event in await heard(8) if event[1:3] == [KEY, 46]]), 4)
    for page in pages:
        await browser.close(page)

    async with Api() as api:
        await shell("printf 'second pass\n' | kvmd-htpasswd add -i second")
        check('足した利用者', await api.login('second', 'second pass'), 200)
        check('足した利用者の、違うパスワード', await api.login('second', PASSWORD), 403)
        await shell('kvmd-htpasswd del second')
        check('消した利用者', await api.login('second', 'second pass'), 403)
        await shell('echo broken > /etc/kvmd/htpasswd')
        check('足した利用者のファイルが壊れても、NanoKVMのアカウントで入れる', await api.login(), 200)
        await shell(': > /etc/kvmd/htpasswd')
        secret = await shell('kvmd-totp init > /dev/null; cat /etc/kvmd/totp.secret')
        check('2段階認証を入れると、パスワードだけでは入れない', await api.login(), 403)
        check('違う数字', await api.login(password=PASSWORD + '000000'), 403)
        code = pyotp.TOTP(secret).now()
        page = await browser.page()
        await page.login(password=PASSWORD + code)
        check('数字を付けると入れる', await page.at('/'))
        await browser.close(page)
        await shell('kvmd-totp del')
        check('2段階認証をやめたあと', await api.login(), 200)
        status, data = await api.ask('GET', '/api/log?seek=3600')
        check('ログをページから読む', (status, 'Authorized user' in data.decode()), (200, True))


@remote
def broken_accounts():
    """NanoKVMのアカウントのファイルが壊れているときの、ログインの結果。"""
    import asyncio
    import os
    import tempfile
    from kvmd.plugins.auth.nanokvm import Plugin
    answers = []
    with tempfile.TemporaryDirectory() as directory:
        os.environ['CREDENTIALS_DIRECTORY'] = directory
        for content in '', '{}', '[]', '{"username": "a", "password": "b"}':
            with open(directory + '/pwd', 'w') as file:
                file.write(content)
            answers.append(asyncio.run(Plugin(None).authorize('a', 'b')))
    return answers


async def rights(_browser):
    """プログラムの権限と、LANに開いているポート。"""
    check('足りないライブラリーがない', await shell(
        'ldd /usr/lib/kvmd/bin/* /usr/lib/kvmd/janus/*/*.so /usr/lib/kvmd/python/ustreamer.so | grep "not found"'), '')
    check('どのコマンドも動く', await shell('for command in /usr/bin/kvmd*; do $command --help; done 2>&1 | grep -A 9 Traceback'), '')
    check('USBの機能を、端末からも切り替えられる', 'hid.usb0' in await shell('kvmd-otgconf --list-functions'))
    check('純正と同じカーネルの設定', await shell('sysctl -n vm.dirty_background_bytes net.core.wmem_default'), '262144\n500000')
    check('失敗したユニットがない', await shell('systemctl --failed --plain --no-legend'), '')
    check('アカウントのファイルが壊れていれば、だれも入れない', await broken_accounts(), [False] * 4)
    check('本体の中からの接続も、ログインが要る', await shell(
        "curl -sk -o /dev/null -w '%{http_code}' https://127.0.0.1/api/info"), '401')
    check('rootで動くプログラムがない', await shell(
        "ps -eo unit:40,user:20,args | grep -E '^(kvmd|pikvm)' | awk '$2 == \"root\"'"), '')
    check('PiKVMが開いているポート', await shell(
        r"ss -Hltunp | sed -n 's/.*:\([0-9]*\) .*pid=\([0-9]*\).*/\1 \2/p' | while read port pid; do "
        "if grep -q /kvmd /proc/$pid/cgroup; then echo $port; fi; done | sort -un | xargs"), '80 443 5900')
    for user in 'kvmd', 'kvmd-webterm', 'kvmd-nginx', 'kvmd-media', 'kvmd-janus', 'kvmd-vnc', 'kvmd-ipmi':
        check(f'{user}は、rootで何でも動かせるわけではない', await shell(
            f'runuser -u {user} -- sudo -n /usr/bin/id > /dev/null 2>&1; echo $?'), '1')
        check(f'{user}は、秘密鍵とパスワードを読めない', await shell(
            f'runuser -u {user} -- cat /etc/kvm/pwd /etc/kvm/server.key 2> /dev/null'), '')
    connect = 'import socket; socket.socket(socket.AF_UNIX).connect("/run/kvmd-webterm/ttyd.sock")'
    for user in 'kvmd', 'kvmd-media', 'kvmd-janus', 'kvmd-vnc', 'kvmd-ipmi':
        check(f'{user}は、rootの端末につなげない', await shell(
            f"runuser -u {user} -- python3 -c '{connect}' 2>&1 | tail -1"), 'PermissionError: [Errno 13] Permission denied')
    check('kvmdは、決めたコマンドだけ使える', await shell(
        'runuser -u kvmd -- sudo -n /usr/bin/kvmd-nanokvm loopout; echo $?'), '0')


# accessは、JPEGをまだだれも見ていないうちにVNCを試す
SCENES = [login, rights, access, video, sound, typing, power, drive, options, terminal, people]


async def ready():
    """PiKVMの、すべてのサービスが動き出すまで待つ。"""
    async def running():
        states = await shell('systemctl is-active kvmd-otg kvmd kvmd-media kvmd-janus kvmd-vnc kvmd-webterm kvmd-nginx')
        if set(states.split()) == {'active'}:
            # ポートを開くのは、activeになった後
            with contextlib.suppress(aiohttp.ClientError):
                async with Api() as api:
                    return (await api.ask('GET', '/api/info'))[0] == 401
    return await until(running, 300)


async def play(scene, browser):
    """1つの場面。途中で続けられなくなっても、次の場面には進む。"""
    print(f'== {scene.__doc__}', flush=True)
    try:
        await scene(browser)
    except Exception:
        check('続けられる', traceback.format_exc(), None)
    with open(f'{WORK}/journal.log', 'w') as file:
        file.write(await shell('journalctl -b --no-pager -o short-monotonic'))


async def first_start(disk):
    """はじめての起動の途中で、電源が切れる。"""
    print(f'== {first_start.__doc__}')
    for delay in 0, 6:
        async with Machine(disk):
            await asyncio.sleep(delay)
            jobs = await shell("systemctl list-jobs --plain --no-legend | awk '{ print $2 }' | xargs")
            print(f'   電源を抜く。まだ終わっていないもの: {jobs}')


async def restarts(browser, disk):
    """使っている途中の停電と、モードの切り替え。"""
    print(f'== {restarts.__doc__}')
    async with Api() as api, Machine(disk):
        await ready()
        await shell("echo 'admin:ipmi pass' > /etc/kvmd/ipmipasswd; systemctl enable --now kvmd-ipmi")
        check('ログインできる', await api.login(), 200)

        async def slowly():
            for _ in range(20):
                yield os.urandom(1 << 20)
            await asyncio.sleep(600)
        upload = asyncio.create_task(api.post('/msd/write', params={'image': 'cut.iso'}, data=slowly(),
                                              headers={'Content-Length': str(1 << 30)}))

        async def written():
            uploading = (await api.get('/msd'))['storage']['uploading']
            return uploading and uploading['written'] >= 20 << 20
        check('イメージを受け取っている', await until(written))
        # ファイルシステムが書き出すまで待つ。その前に切れれば、ファイルごとなくなるだけ
        await asyncio.sleep(15)
        print('   電源を抜く')
    upload.cancel()

    async with Machine(disk) as machine:
        check('起動する', await ready())
        check('有効にしたIPMIは、起動し直しても動く', await shell('systemctl is-active kvmd-ipmi'), 'active')
        await shell('systemctl disable --now kvmd-ipmi')
        async with Api() as api:
            await api.login()
            images = (await api.get('/msd'))['storage']['images']
            check('途中のイメージには、壊れている印がある', {name: image['complete'] for name, image in images.items()},
                  {'cut.iso': False})
            check('消せる', await api.post('/msd/remove?image=cut.iso'), 200)

        before = await machine.boot()
        await shell('touch /etc/kvm/usb-highspeed; systemctl reboot')
        check('high-speedを選んで、起動し直す', await machine.started(before) and await ready())
        check('USBはhigh-speed', await until(lambda: matches(speed, '480')))
        await shell('rm /etc/kvm/usb-highspeed')

        page = await kvm(browser)
        before = await machine.boot()
        await page.menu('gpio')
        await page.click('[data-gpio-channel="nanokvm"]')
        await page.answer()
        check('ページからNanoKVMのモードに戻すと、再起動する', await machine.started(before))
        await shell('systemctl is-system-running --wait')
        check('PiKVMは動いていない', await shell("ps -eo user:20,args | grep '^kvmd'; ls /sys/kernel/config/usb_gadget; "
                                                 'ls -d /sys/kernel/config/gpio-aggregator/atx 2> /dev/null'), '')
        check('ポートも閉じている', [await port(number) for number in (80, 443, 5900)], [False] * 3)
        check('IPMIも動かせない', await shell('systemctl start kvmd-ipmi 2> /dev/null; systemctl is-active kvmd-ipmi'),
              'inactive')
        check('失敗したユニットがない', await shell('systemctl --failed --plain --no-legend'), '')

        before = await machine.boot()
        await shell('mkdir /data/old; head -c 2M /dev/urandom > /data/old/nanokvm.img; chown -R root:root /data/old; '
                    'install -m 600 /dev/null /data/key; '
                    'printf pikvm > /etc/open-nanokvm-atx/server.txt; systemctl reboot')
        check('もう一度PiKVMにする', await machine.started(before) and await ready())
        await login(browser)
        async with Api() as api:
            await api.login()
            check('NanoKVMのモードでrootが置いたイメージに、PCから書き込める', [
                await api.post('/msd/set_params?image=old/nanokvm.img&cdrom=0&rw=1'),
                await api.post('/msd/set_connected?connected=1'),
                await shell('cat /sys/kernel/config/usb_gadget/kvmd/functions/mass_storage.usb0/lun.0/ro')], [200, 200, '0'])
            await api.post('/msd/set_connected?connected=0')
            check('それを消せる', await api.post('/msd/remove?image=old/nanokvm.img'), 200)
        check('ほかの利用者が読めないファイルは、そのまま', await shell("stat -c '%a %U' /data/key"), '600 root')


async def speed():
    return (await usb())[1]


async def main(names):
    disk = f'{WORK}/session.qcow2'
    subprocess.run(['qemu-img', 'create', '-q', '-f', 'qcow2', '-b', 'disk.img', '-F', 'raw', disk], check=True)
    scenes = [scene for scene in SCENES if not names or scene.__name__ in names]
    async with Browser() as browser:
        if not names:
            await first_start(disk)
        if scenes:
            async with Machine(disk):
                check('動き出す', await ready())
                for scene in scenes:
                    await play(scene, browser)
                check('ログに、思いがけないエラーがない', await shell(
                    'journalctl -b --no-pager -o cat | grep -m 1 -A 30 Traceback'), '')
                # 次の停電で、最後に変えた設定が元に戻らないようにする
                await shell('sync')
        if not names or 'restarts' in names:
            await restarts(browser, disk)
    print('すべてよい' if not failures else f'NGが{failures}件', flush=True)
    return failures > 0


if __name__ == '__main__':
    if sys.argv[1:2] == ['prepare']:
        prepare(sys.argv[2])
    else:
        sys.exit(asyncio.run(main(sys.argv[1:])))
