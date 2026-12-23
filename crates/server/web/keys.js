// KeyboardEvent.codeとHIDのキーコード(HID Usage Tablesのキーボードのページ)の対応
const run = (first, codes) => codes.split(' ').map((code, index) => [code, first + index]);
const letters = [...'ABCDEFGHIJKLMNOPQRSTUVWXYZ'];

export const usages = new Map([
  ...run(0x04, letters.map((letter) => `Key${letter}`).join(' ')),
  ...run(0x1e, 'Digit1 Digit2 Digit3 Digit4 Digit5 Digit6 Digit7 Digit8 Digit9 Digit0'),
  ...run(0x28, 'Enter Escape Backspace Tab Space Minus Equal BracketLeft BracketRight Backslash'),
  ...run(0x33, 'Semicolon Quote Backquote Comma Period Slash CapsLock'),
  ...run(0x3a, 'F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12 PrintScreen ScrollLock Pause'),
  ...run(0x49, 'Insert Home PageUp Delete End PageDown ArrowRight ArrowLeft ArrowDown ArrowUp'),
  ...run(0x53, 'NumLock NumpadDivide NumpadMultiply NumpadSubtract NumpadAdd NumpadEnter'),
  ...run(0x59, 'Numpad1 Numpad2 Numpad3 Numpad4 Numpad5 Numpad6 Numpad7 Numpad8 Numpad9'),
  ...run(0x62, 'Numpad0 NumpadDecimal IntlBackslash ContextMenu Power NumpadEqual'),
  ...run(0x68, 'F13 F14 F15 F16 F17 F18 F19 F20 F21 F22 F23 F24'),
  ...run(0x7f, 'AudioVolumeMute AudioVolumeUp AudioVolumeDown'),
  ...run(0x87, 'IntlRo KanaMode IntlYen Convert NonConvert'),
  ...run(0x90, 'Lang1 Lang2'),
  ...run(0xe0, 'ControlLeft ShiftLeft AltLeft MetaLeft ControlRight ShiftRight AltRight MetaRight'),
]);

// 記号キーで打てる文字。1文字目はそのまま、2文字目はShiftと一緒に押したとき
const marks = {
  us: {
    Backquote: '`~', Digit1: '1!', Digit2: '2@', Digit3: '3#', Digit4: '4$', Digit5: '5%', Digit6: '6^',
    Digit7: '7&', Digit8: '8*', Digit9: '9(', Digit0: '0)', Minus: '-_', Equal: '=+', BracketLeft: '[{',
    BracketRight: ']}', Backslash: '\\|', Semicolon: ';:', Quote: '\'"', Comma: ',<', Period: '.>', Slash: '/?',
  },
  jis: {
    Digit1: '1!', Digit2: '2"', Digit3: '3#', Digit4: '4$', Digit5: '5%', Digit6: '6&', Digit7: "7'",
    Digit8: '8(', Digit9: '9)', Digit0: '0', Minus: '-=', Equal: '^~', IntlYen: '¥|', BracketLeft: '@`',
    BracketRight: '[{', Semicolon: ';+', Quote: ':*', Backslash: ']}', Comma: ',<', Period: '.>', Slash: '/?',
    IntlRo: '\\_',
  },
};

// 文字を打つのに押すキー。例: '!' → ['Digit1', 'ShiftLeft']
const strokes = (layout) => new Map([
  [' ', ['Space']],
  ['\n', ['Enter']],
  ['\t', ['Tab']],
  ...letters.flatMap((letter) => [
    [letter.toLowerCase(), [`Key${letter}`]],
    [letter, [`Key${letter}`, 'ShiftLeft']],
  ]),
  ...Object.entries(marks[layout]).flatMap(([code, [plain, shifted]]) => [
    [plain, [code]],
    [shifted, [code, 'ShiftLeft']],
  ]),
]);

export const characters = { us: strokes('us'), jis: strokes('jis') };

const row = (prefix, letters) => [...letters].map((letter) => prefix + letter).join(' ');
const digits = row('Digit', '1234567890');
const bottom = `${row('Key', 'ZXCVBNM')} Comma Period Slash`;
const functions = 'Escape F1 F2 F3 F4 F5 F6 F7 F8 F9 F10 F11 F12';
const moves = 'Insert Delete Home End PageUp PageDown ArrowLeft ArrowDown ArrowUp ArrowRight PrintScreen';

export const rows = {
  us: [
    functions,
    `Backquote ${digits} Minus Equal Backspace`,
    `Tab ${row('Key', 'QWERTYUIOP')} BracketLeft BracketRight Backslash`,
    `CapsLock ${row('Key', 'ASDFGHJKL')} Semicolon Quote Enter`,
    `ShiftLeft ${bottom} ShiftRight`,
    'ControlLeft MetaLeft AltLeft Space AltRight ContextMenu ControlRight',
    moves,
  ],
  jis: [
    functions,
    `Backquote ${digits} Minus Equal IntlYen Backspace`,
    `Tab ${row('Key', 'QWERTYUIOP')} BracketLeft BracketRight`,
    `CapsLock ${row('Key', 'ASDFGHJKL')} Semicolon Quote Backslash Enter`,
    `ShiftLeft ${bottom} IntlRo ShiftRight`,
    'ControlLeft MetaLeft AltLeft NonConvert Space Convert KanaMode AltRight ContextMenu ControlRight',
    moves,
  ],
};

// スマホのキーボードにないキー
export const extras = {
  us: `Escape Tab ControlLeft AltLeft ShiftLeft MetaLeft ${moves} Backspace Enter ${functions}`,
  jis: `Escape Tab ControlLeft AltLeft ShiftLeft MetaLeft Backquote ${moves} Backspace Enter ${functions}`,
};

const names = {
  Escape: 'Esc', Backspace: '⌫', Enter: '⏎', CapsLock: 'Caps', ShiftLeft: 'Shift', ShiftRight: 'Shift',
  ControlLeft: 'Ctrl', ControlRight: 'Ctrl', AltLeft: 'Alt', AltRight: 'Alt', MetaLeft: 'Win', ContextMenu: 'Menu',
  Insert: 'Ins', Delete: 'Del', PageUp: 'PgUp', PageDown: 'PgDn', PrintScreen: 'PrtSc', ArrowLeft: '←',
  ArrowDown: '↓', ArrowUp: '↑', ArrowRight: '→', Backquote: '半/全', NonConvert: '無変換', Convert: '変換',
  KanaMode: 'かな',
};

export function label(code, layout) {
  const [plain, shifted] = marks[layout][code] ?? [];
  if (plain) return shifted ? `${shifted}\n${plain}` : plain;
  return names[code] ?? code.replace('Key', '');
}
