// Maps typed characters to the physical keys that produce them on the remote host's layout.
// The remote host interprets HID usages with its own keyboard layout, so symbols differ
// between US and Japanese (JIS) layouts.

// Marks the hidden field that receives the phone keyboard's text
export const TEXT_INPUT_ATTR = 'data-kvm-text-input';

export type TextInputLayout = 'us' | 'jis';

export type KeyStroke = {
  code: string;
  shift: boolean;
  ctrl?: boolean;
};

const common: Record<string, KeyStroke> = {
  ' ': { code: 'Space', shift: false },
  '\n': { code: 'Enter', shift: false },
  '\t': { code: 'Tab', shift: false },
  ',': { code: 'Comma', shift: false },
  '<': { code: 'Comma', shift: true },
  '.': { code: 'Period', shift: false },
  '>': { code: 'Period', shift: true },
  '/': { code: 'Slash', shift: false },
  '?': { code: 'Slash', shift: true },
  '-': { code: 'Minus', shift: false },
  ';': { code: 'Semicolon', shift: false },
  '!': { code: 'Digit1', shift: true },
  '#': { code: 'Digit3', shift: true },
  $: { code: 'Digit4', shift: true },
  '%': { code: 'Digit5', shift: true }
};

const us: Record<string, KeyStroke> = {
  '@': { code: 'Digit2', shift: true },
  '^': { code: 'Digit6', shift: true },
  '&': { code: 'Digit7', shift: true },
  '*': { code: 'Digit8', shift: true },
  '(': { code: 'Digit9', shift: true },
  ')': { code: 'Digit0', shift: true },
  _: { code: 'Minus', shift: true },
  '=': { code: 'Equal', shift: false },
  '+': { code: 'Equal', shift: true },
  '[': { code: 'BracketLeft', shift: false },
  '{': { code: 'BracketLeft', shift: true },
  ']': { code: 'BracketRight', shift: false },
  '}': { code: 'BracketRight', shift: true },
  '\\': { code: 'Backslash', shift: false },
  '|': { code: 'Backslash', shift: true },
  ':': { code: 'Semicolon', shift: true },
  "'": { code: 'Quote', shift: false },
  '"': { code: 'Quote', shift: true },
  '`': { code: 'Backquote', shift: false },
  '~': { code: 'Backquote', shift: true }
};

const jis: Record<string, KeyStroke> = {
  '"': { code: 'Digit2', shift: true },
  '&': { code: 'Digit6', shift: true },
  "'": { code: 'Digit7', shift: true },
  '(': { code: 'Digit8', shift: true },
  ')': { code: 'Digit9', shift: true },
  '=': { code: 'Minus', shift: true },
  '^': { code: 'Equal', shift: false },
  '~': { code: 'Equal', shift: true },
  '@': { code: 'BracketLeft', shift: false },
  '`': { code: 'BracketLeft', shift: true },
  '[': { code: 'BracketRight', shift: false },
  '{': { code: 'BracketRight', shift: true },
  ']': { code: 'Backslash', shift: false },
  '}': { code: 'Backslash', shift: true },
  '+': { code: 'Semicolon', shift: true },
  ':': { code: 'Quote', shift: false },
  '*': { code: 'Quote', shift: true },
  '\\': { code: 'IntlRo', shift: false },
  _: { code: 'IntlRo', shift: true },
  '|': { code: 'IntlYen', shift: true }
};

export function charToKeyStroke(char: string, layout: TextInputLayout): KeyStroke | undefined {
  if (char >= 'a' && char <= 'z') {
    return { code: `Key${char.toUpperCase()}`, shift: false };
  }
  if (char >= 'A' && char <= 'Z') {
    return { code: `Key${char}`, shift: true };
  }
  if (char >= '0' && char <= '9') {
    return { code: `Digit${char}`, shift: false };
  }

  return common[char] ?? (layout === 'jis' ? jis[char] : us[char]);
}

// Types any character by its code point: Ctrl+Shift+U, the hexadecimal code point, then Space.
// Linux input methods (fcitx5, IBus) and GTK accept this, so Japanese text can be sent as it is.
export function unicodeKeyStrokes(char: string): KeyStroke[] {
  const hex = char.codePointAt(0)!.toString(16);

  return [
    { code: 'KeyU', shift: true, ctrl: true },
    ...Array.from(hex).map((c) => charToKeyStroke(c, 'us')!),
    { code: 'Space', shift: false }
  ];
}
