import { characters, extras, label, rows, usages } from './keys.js';

const $ = (id) => document.getElementById(id);
const screen = $('screen');
const input = $('input');

// サーバーとの接続

let socket;
let timer;

// 次につなぎ直す予定。いつも1つだけ持つ
function startAfter(time) {
  clearTimeout(timer);
  timer = setTimeout(start, time);
}

const send = (...bytes) => {
  if (socket?.readyState === WebSocket.OPEN) socket.send(new Uint8Array(bytes));
};

async function start() {
  if (document.hidden) return;
  showStatus('disconnected');
  const session = await fetch('/login', { signal: AbortSignal.timeout(5000) }).catch(() => null);
  if (!session) {
    startAfter(1000);
    return;
  }
  if (document.hidden) return; // 返事を待つ間に隠れた
  $('login').hidden = session.ok;
  $('main').hidden = !session.ok;
  if (!session.ok) {
    $('password').focus();
    return;
  }
  releaseAll();
  socket?.close();
  const current = new WebSocket(`wss://${location.host}/ws`);
  current.binaryType = 'arraybuffer';
  current.onmessage = ({ data }) => {
    startAfter(30000); // サーバーは毎秒何かを送る。30秒届かなければ切れている
    receive(new Uint8Array(data));
  };
  current.onclose = () => {
    if (socket !== current) return;
    showStatus('disconnected');
    startAfter(1000);
  };
  socket = current;
  startAfter(30000);
}

// 見ていない間は映像を止める
document.addEventListener('visibilitychange', () => (document.hidden ? socket?.close() : start()));

function receive(message) {
  const body = message.subarray(1);
  if (message[0] === 0) {
    showStatus(problem || new TextDecoder().decode(body));
  } else if (message[0] === 3) {
    $('power').classList.toggle('on', body[0] === 1);
    $('disk').classList.toggle('on', body[1] === 1);
  } else {
    decode(body, message[0] === 2);
  }
}

function showStatus(text) {
  $('status').textContent = text;
  screen.classList.toggle('stale', !/^\d+x\d+ \d+Hz$/.test(text));
}

$('login').addEventListener('submit', async (event) => {
  event.preventDefault();
  $('error').textContent = '';
  const response = await fetch('/login', { method: 'POST', body: $('password').value }).catch(() => null);
  if (response?.ok) {
    $('password').value = '';
    start();
  } else {
    $('error').textContent = response?.status === 401 ? 'Wrong password' : 'Cannot log in';
  }
});

// 映像

const context = screen.getContext('2d', { alpha: false, desynchronized: true });
let decoder;
let codec;
let asked = 0; // 最後にキーフレームを頼んだ時刻
let problem = window.VideoDecoder ? '' : 'this browser has no WebCodecs'; // 再生できない理由

function decode(data, key) {
  if (!window.VideoDecoder) return;
  const late = decoder?.decodeQueueSize > 30;
  if (key) {
    if (late) decoder.close(); // 溜まった分を捨てて、ここから始める
    // SPSの先頭3バイトがプロファイルとレベルを表す
    const sps = data.findIndex((_, i) => data[i] === 0 && data[i + 1] === 0 && data[i + 2] === 1 && (data[i + 3] & 31) === 7);
    const next = `avc1.${[...data.subarray(sps + 4, sps + 7)].map((byte) => byte.toString(16).padStart(2, '0')).join('')}`;
    if (decoder?.state !== 'configured' || next !== codec) {
      if (decoder?.state === 'configured') decoder.close();
      codec = next;
      decoder = new VideoDecoder({ output: show, error: ({ message }) => (problem = `cannot play the video: ${message}`) });
      decoder.configure({ codec, optimizeForLatency: true });
    }
  } else if ((late || decoder?.state !== 'configured') && performance.now() > asked + 2000) {
    // 大きく遅れたか、失敗して閉じている。キーフレームは頼まないと来ない
    asked = performance.now();
    send(5);
  }
  if (decoder?.state !== 'configured') return;
  decoder.decode(new EncodedVideoChunk({ type: key ? 'key' : 'delta', timestamp: performance.now() * 1000, data }));
}

let latest; // これから描くフレーム

function show(frame) {
  problem = '';
  // 復号が追いつかず溜まってきたら、次を待ってもらう(20ミリ秒単位)
  if (decoder.decodeQueueSize > 1) send(6, Math.min((decoder.decodeQueueSize - 1) ** 2, 50));
  // すぐには描かない。描くのが追いつかず溜まっていれば、いちばん新しいものだけを描く
  if (latest) latest.close();
  else setTimeout(draw);
  latest = frame;
}

function draw() {
  if (screen.width !== latest.displayWidth || screen.height !== latest.displayHeight) {
    screen.width = latest.displayWidth;
    screen.height = latest.displayHeight;
  }
  context.drawImage(latest, 0, 0);
  latest.close();
  latest = undefined;
}

// 音声

let speaker; // 鳴らしている間だけある

$('sound').addEventListener('click', async () => {
  if (speaker) {
    speaker.close();
    speaker = undefined;
  } else {
    speaker = new AudioContext();
    const context = speaker;
    await context.audioWorklet.addModule('/player.js');
    const player = new AudioWorkletNode(context, 'player', { numberOfInputs: 0, outputChannelCount: [2] });
    player.connect(context.destination);
    listen(context, player.port);
  }
  $('sound').classList.toggle('on', Boolean(speaker));
});

// サーバーは毎秒何かを送る。5秒届かなければつなぎ直す
function listen(context, port) {
  if (context.state === 'closed') return;
  const socket = new WebSocket(`wss://${location.host}/audio`);
  socket.binaryType = 'arraybuffer';
  let timer = setTimeout(() => socket.close(), 5000);
  socket.onmessage = ({ data }) => {
    clearTimeout(timer);
    timer = setTimeout(() => socket.close(), context.state === 'closed' ? 0 : 5000);
    if (data.byteLength) port.postMessage(data, [data]);
  };
  socket.onclose = () => {
    clearTimeout(timer);
    setTimeout(listen, 1000, context, port);
  };
}

// 仮想ドライブ。イメージはブラウザーが持ったままで、PCが読む部分だけを送る

let drive; // 見せている間だけある

$('image').addEventListener('change', () => {
  const [file] = $('image').files;
  const socket = new WebSocket(`wss://${location.host}/media`);
  socket.binaryType = 'arraybuffer';
  socket.onopen = () => {
    const image = new DataView(new ArrayBuffer(9));
    image.setUint8(0, /\.iso$/i.test(file.name) ? 1 : 0); // 1ならCD-ROM、0ならディスク
    image.setBigUint64(1, BigInt(file.size), true);
    socket.send(image);
  };
  let sent = Promise.resolve();
  socket.onmessage = ({ data }) => {
    const place = new DataView(data);
    const start = Number(place.getBigUint64(0));
    const part = file.slice(start, start + place.getUint32(8)).arrayBuffer();
    // 頼まれた順に返す
    sent = sent.then(async () => socket.send(await part)).catch(() => socket.close());
  };
  socket.onclose = () => {
    if (socket !== drive) return;
    unmount();
    ask(`${file.name} was disconnected`, () => {});
  };
  drive = socket;
  $('mount').textContent = `Unmount ${file.name}`;
  $('image').value = ''; // 同じファイルをもう一度選べるようにする
});

function unmount() {
  const socket = drive;
  drive = undefined;
  socket.close();
  $('mount').textContent = 'Mount disk image';
}

window.addEventListener('beforeunload', (event) => {
  if (drive) event.preventDefault();
});

// マウス

let last; // 最後の位置。取り消されたときのeventの座標は0になる

function point(event, buttons, wheel = 0) {
  if (document.pointerLockElement) {
    move(event, buttons, wheel);
    return;
  }
  if (event.type !== 'pointercancel') last = event;
  const box = screen.getBoundingClientRect();
  const scale = Math.min(box.width / screen.width, box.height / screen.height);
  const at = (position, start, length, size) => {
    const ratio = (position - start - (length - size * scale) / 2) / (size * scale);
    return Math.round(Math.min(Math.max(ratio, 0), 1) * 32767);
  };
  const x = at(last.clientX, box.left, box.width, screen.width);
  const y = at(last.clientY, box.top, box.height, screen.height);
  send(1, buttons, x & 255, x >> 8, y & 255, y >> 8, wheel);
}

// 動いた量を送る。1件で送れるのは127まで
function move({ movementX, movementY }, buttons, wheel) {
  const limit = (value) => Math.min(Math.max(value, -127), 127);
  let x = Math.round(movementX);
  let y = Math.round(movementY);
  do {
    const [stepX, stepY] = [limit(x), limit(y)];
    send(4, buttons, stepX & 255, stepY & 255, wheel);
    [x, y, wheel] = [x - stepX, y - stepY, 0];
  } while (x || y);
}

document.addEventListener('pointerlockchange', () => {
  if (!document.pointerLockElement) send(4, 0, 0, 0, 0); // ボタンを押したまま抜けることがある
});

function click(event, button) {
  point(event, button);
  point(event, 0);
}

let touch; // 触れている指。タップはクリック、長押しは右クリック、動かすとドラッグ

screen.addEventListener('pointerdown', (event) => {
  event.preventDefault();
  input.blur();
  if (event.pointerType !== 'touch') {
    if (!document.pointerLockElement) screen.setPointerCapture(event.pointerId);
    point(event, event.buttons & 31);
  } else if (event.isPrimary) {
    const timer = setTimeout(() => {
      click(event, 2);
      touch = undefined;
    }, 500);
    touch = { start: event, timer, dragging: false };
  } else if (touch && !touch.dragging) {
    clearTimeout(touch.timer); // 2本目の指は拡大の操作
    touch = undefined;
  }
});

screen.addEventListener('pointermove', (event) => {
  if (event.pointerType !== 'touch') {
    point(event, event.buttons & 31);
  } else if (touch && event.isPrimary) {
    const { start } = touch;
    if (!touch.dragging && Math.hypot(event.clientX - start.clientX, event.clientY - start.clientY) > 10) {
      clearTimeout(touch.timer);
      touch.dragging = true;
      point(start, 1);
    }
    if (touch.dragging) point(event, 1);
  }
});

function lift(event) {
  if (event.pointerType !== 'touch') {
    point(event, event.buttons & 31);
  } else if (touch && event.isPrimary) {
    clearTimeout(touch.timer);
    if (touch.dragging) point(event, 0);
    else if (event.type === 'pointerup') click(event, 1);
    touch = undefined;
  }
}
screen.addEventListener('pointerup', lift);
screen.addEventListener('pointercancel', lift);
screen.addEventListener('contextmenu', (event) => event.preventDefault());

let scrolled = 0;
screen.addEventListener('wheel', (event) => {
  event.preventDefault();
  scrolled += event.deltaMode === 0 ? event.deltaY / 100 : event.deltaY / 3;
  const steps = Math.trunc(scrolled);
  if (steps === 0) return;
  scrolled -= steps;
  point(event, event.buttons & 31, Math.min(Math.max(-steps, -127), 127) & 255);
}, { passive: false });

// キーボード

const pressed = new Set();

function key(code, down) {
  const usage = usages.get(code);
  if (usage === undefined) return;
  if (down) pressed.add(code);
  else pressed.delete(code);
  send(0, usage, down ? 1 : 0);
}

function releaseAll() {
  pressed.forEach((code) => key(code, false));
  showSticky();
}

const capturing = () => !$('main').hidden && document.activeElement !== input && !document.querySelector('dialog[open]');

// macOSのCapsLockは、点けると押したことだけ、消すと離したことだけが伝わる
const isMacCapsLock = ({ code }) => code === 'CapsLock' && navigator.platform.startsWith('Mac');

window.addEventListener('keydown', (event) => {
  if (!capturing()) return;
  event.preventDefault();
  if (event.repeat) return;
  // 離したことが伝わらないキー。macOSでは、Commandと一緒に押したキーもそうなる
  if (isMacCapsLock(event) || /^(Zenkaku|Hankaku|Hiragana|Katakana|Kana|Romaji|Eisu|Alphanumeric)/.test(event.key)
    || (event.metaKey && !/^(Control|Shift|Alt|Meta)/.test(event.code))) {
    tap(event.code);
  } else {
    key(event.code, true);
  }
});

window.addEventListener('keyup', (event) => {
  if (capturing()) {
    event.preventDefault();
    if (isMacCapsLock(event)) tap(event.code);
  }
  // macOSは、Commandと一緒に押したキーを離しても伝えない
  if (event.key === 'Meta') releaseAll();
  else if (pressed.has(event.code)) key(event.code, false);
  // Windowsは、両方のShiftを押したとき、先に離した方を伝えない
  if (event.key === 'Shift' && !event.shiftKey) {
    ['ShiftLeft', 'ShiftRight'].filter((code) => pressed.has(code)).forEach((code) => key(code, false));
  }
});

window.addEventListener('blur', releaseAll);

function tap(code, ...modifiers) {
  modifiers.forEach((modifier) => key(modifier, true));
  key(code, true);
  key(code, false);
  modifiers.forEach((modifier) => key(modifier, false));
}

// 画面のキーボード

let layout = localStorage.layout ?? (navigator.language.startsWith('ja') ? 'jis' : 'us');
let unicode = localStorage.unicode === 'true';

function buttons(parent, lines, ...first) {
  parent.replaceChildren(...lines.map((line) => {
    const element = document.createElement('div');
    element.append(...first, ...line.split(' ').map((code) => {
      const button = document.createElement('button');
      button.textContent = label(code, layout);
      button.classList.toggle('long', /../.test(button.textContent));
      button.dataset.code = code;
      return button;
    }));
    return element;
  }));
}

function toggle(text, on, action) {
  const button = document.createElement('button');
  button.textContent = text;
  button.classList.toggle('on', on);
  button.addEventListener('click', () => {
    action();
    build();
  });
  return button;
}

function build() {
  const change = () => (localStorage.layout = layout = layout === 'us' ? 'jis' : 'us');
  buttons($('keyboard'), rows[layout]);
  $('keyboard').firstChild.append(toggle(layout.toUpperCase(), false, change));
  buttons(
    $('bar'),
    [extras[layout]],
    toggle(layout.toUpperCase(), false, change),
    // 配列にない文字を、LinuxのCtrl+Shift+Uで番号を使って打つ
    toggle('U+', unicode, () => (localStorage.unicode = unicode = !unicode)),
  );
  showSticky();
}

function showSticky() {
  document.querySelectorAll('.keys button[data-code]').forEach((button) => {
    button.classList.toggle('on', pressed.has(button.dataset.code));
  });
}

for (const parent of [$('keyboard'), $('bar')]) {
  parent.addEventListener('mousedown', (event) => event.preventDefault()); // スマホのキーボードを閉じさせない
  parent.addEventListener('click', (event) => {
    const { code } = event.target.dataset;
    if (!code) return;
    if (/^(Control|Shift|Alt|Meta)/.test(code)) {
      key(code, !pressed.has(code)); // 次のキーまで押したままにする
      showSticky();
    } else {
      tap(code);
      releaseAll();
    }
  });
}

$('keys').addEventListener('click', () => {
  $('keyboard').hidden = !$('keyboard').hidden;
  releaseAll();
});

// 文字の入力。スマホのキーボードや貼り付けに使う

// 空の欄でもBackspaceが伝わるように、いつも入れておく文字。変換や自動修正の対象にならない
const BASE = '..';
let typed = [...BASE];
let composing = false;

const typable = (character) => characters[layout].has(character) || (unicode && character >= ' ');

function type(character) {
  const stroke = characters[layout].get(character);
  if (stroke) {
    tap(...stroke);
  } else {
    tap('KeyU', 'ControlLeft', 'ShiftLeft');
    [...character.codePointAt(0).toString(16)].forEach(type);
    tap('Space');
  }
}

// 前に送った分との差を、Backspaceと文字で送る
function sync() {
  let text = [...input.value];
  if (unicode && composing) {
    // 変換中の読みは、確定するまで送らない
    const reading = text.findIndex((character) => !characters[layout].has(character));
    if (reading >= 0) text = text.slice(0, reading);
  }
  text = text.filter(typable);
  let same = 0;
  while (same < typed.length && same < text.length && typed[same] === text[same]) same++;
  typed.slice(same).forEach(() => tap('Backspace'));
  text.slice(same).forEach(type);
  typed = text;
  if (!composing) reset();
  releaseAll();
}

function reset() {
  input.value = BASE;
  input.setSelectionRange(BASE.length, BASE.length);
  typed = [...BASE];
}

input.addEventListener('input', sync);
input.addEventListener('compositionstart', () => (composing = true));
input.addEventListener('compositionend', () => {
  composing = false;
  sync();
});
input.addEventListener('focus', () => {
  reset();
  $('bar').hidden = false;
  place();
});
input.addEventListener('blur', () => {
  composing = false;
  $('bar').hidden = true;
  releaseAll();
});
$('text').addEventListener('click', () => input.focus());
// 途中に打たれると後ろを消して打ち直すので、カーソルをいつも末尾に置く
document.addEventListener('selectionchange', () => {
  if (document.activeElement === input && !composing) input.setSelectionRange(BASE.length, BASE.length);
});

// 拡大していてもスマホのキーボードが出ていても、見えている範囲の下端に置く
function place() {
  const { offsetLeft, offsetTop, width, height, scale } = window.visualViewport;
  input.style.left = `${offsetLeft}px`;
  input.style.top = `${offsetTop}px`;
  Object.assign($('bar').style, {
    left: `${offsetLeft}px`,
    top: `${offsetTop + height}px`,
    width: `${width * scale}px`,
    transform: `scale(${1 / scale}) translateY(-100%)`,
  });
}
window.visualViewport.addEventListener('resize', place);
window.visualViewport.addEventListener('scroll', place);

// メニュー

$('full').hidden = !document.fullscreenEnabled;
$('full').addEventListener('click', async () => {
  if (document.fullscreenElement) {
    await document.exitFullscreen();
  } else {
    await document.documentElement.requestFullscreen();
    await navigator.keyboard?.lock(); // EscやAlt+Tabも送れるようにする
  }
});
$('more').addEventListener('click', () => $('menu').showModal());
document.querySelectorAll('dialog .close').forEach((button) => {
  button.addEventListener('click', () => button.closest('dialog').close());
});

// confirm()で聞くと、答えるまでPingにも答えられず、30秒で接続が切れる
function ask(question, run) {
  $('question').firstElementChild.textContent = question;
  $('yes').onclick = () => {
    $('question').close();
    run();
  };
  $('question').showModal();
}

function action(id, question, run) {
  $(id).addEventListener('click', () => {
    $('menu').close();
    if (question) ask(question, run);
    else run();
  });
}
action('mount', '', () => (drive ? unmount() : $('image').click()));
$('capture').hidden = !screen.requestPointerLock;
action('capture', '', () => screen.requestPointerLock());
action('press', '', () => send(2, 0));
action('hold', 'Force the PC off?', () => send(2, 1));
action('reset', 'Reset the PC?', () => send(2, 2));
action('restart', 'Restart the KVM?', () => send(3, 1));
action('stock', 'Restart the KVM into the stock system?', () => send(3, 2));
action('log', '', async () => {
  // カーネルは、ASCIIにない文字を1バイトずつ\xNNの形で返す
  const text = await (await fetch('/log')).text();
  const bytes = text.replace(/\\x(..)/g, (_, code) => String.fromCharCode(parseInt(code, 16)));
  $('records').querySelector('pre').textContent = new TextDecoder().decode(Uint8Array.from(bytes, (c) => c.charCodeAt(0)));
  $('records').showModal();
});
action('logout', '', async () => {
  await fetch('/logout', { method: 'POST' });
  location.reload();
});
document.querySelectorAll('nav button').forEach((button) => (button.tabIndex = -1));

build();
start();
