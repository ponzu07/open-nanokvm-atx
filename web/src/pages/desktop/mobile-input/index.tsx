import { CSSProperties, FormEvent, ReactNode, useEffect, useRef, useState } from 'react';
import clsx from 'clsx';
import { useAtom, useAtomValue } from 'jotai';
import {
  ArrowDownIcon,
  ArrowLeftIcon,
  ArrowRightIcon,
  ArrowUpIcon,
  CornerDownLeftIcon,
  DeleteIcon,
  KeyboardOffIcon
} from 'lucide-react';
import { useTranslation } from 'react-i18next';

import { getKeycode, getModifierBit } from '@/lib/keymap.ts';
import * as storage from '@/lib/localstorage.ts';
import {
  charToKeyStroke,
  KeyStroke,
  TEXT_INPUT_ATTR,
  TextInputLayout,
  unicodeKeyStrokes
} from '@/lib/text-input.ts';
import { client, MessageEvent } from '@/lib/websocket.ts';
import { isKeyboardEnableAtom, isMobileInputOpenAtom } from '@/jotai/keyboard.ts';

import { closeMobileInput, setMobileInputElement } from './control.ts';

// The hidden field always keeps this text, so a backspace on an "empty" field still
// produces an input event. Dots are used because they do not join the phone keyboard's
// word composition and do not trigger the double-space-to-period replacement.
const BASE = '..';

type SpecialKey = {
  code: string;
  label: ReactNode;
  modifier?: boolean;
  jisOnly?: boolean;
};

const specialKeys: SpecialKey[] = [
  { code: 'Escape', label: 'Esc' },
  { code: 'Tab', label: 'Tab' },
  { code: 'ControlLeft', label: 'Ctrl', modifier: true },
  { code: 'AltLeft', label: 'Alt', modifier: true },
  { code: 'ShiftLeft', label: 'Shift', modifier: true },
  { code: 'MetaLeft', label: 'Win', modifier: true },
  { code: 'Backquote', label: '半/全', jisOnly: true },
  { code: 'ArrowLeft', label: <ArrowLeftIcon size={16} /> },
  { code: 'ArrowUp', label: <ArrowUpIcon size={16} /> },
  { code: 'ArrowDown', label: <ArrowDownIcon size={16} /> },
  { code: 'ArrowRight', label: <ArrowRightIcon size={16} /> },
  { code: 'Home', label: 'Home' },
  { code: 'End', label: 'End' },
  { code: 'Delete', label: 'Del' },
  { code: 'Backspace', label: <DeleteIcon size={16} /> },
  { code: 'Enter', label: <CornerDownLeftIcon size={16} /> }
];

// The remote host reads the keyboard only every 10 ms, and NanoKVM drops a key report that
// waits longer than 8 ms. Reports sent in a burst, such as a Japanese character typed by code
// point, would lose keys, so they are sent one at a time with a gap.
const REPORT_INTERVAL = 20;
const pendingReports: number[][] = [];
let reportTimer: number | undefined;

function send(report: number[]) {
  pendingReports.push(report);
  if (reportTimer === undefined) {
    sendNextReport();
  }
}

function sendNextReport() {
  const report = pendingReports.shift();
  if (!report) {
    reportTimer = undefined;
    return;
  }

  client.send(new Uint8Array([MessageEvent.Keyboard, ...report]));
  reportTimer = window.setTimeout(sendNextReport, REPORT_INTERVAL);
}

// Lets a phone's own on-screen keyboard type on the remote host.
// Typed text is turned into key presses, and a key bar provides keys the phone keyboard lacks.
export const MobileInput = () => {
  const { t } = useTranslation();

  const isKeyboardEnabled = useAtomValue(isKeyboardEnableAtom);

  const [isOpen, setIsOpen] = useAtom(isMobileInputOpenAtom);
  const [layout, setLayout] = useState<TextInputLayout>(() =>
    storage.getTextInputLayout() === 'jis' ? 'jis' : 'us'
  );
  const [isUnicodeOn, setIsUnicodeOn] = useState(() => storage.getTextInputUnicode());
  const [activeModifiers, setActiveModifiers] = useState<string[]>([]);
  const [isHintVisible, setIsHintVisible] = useState(false);
  const [view, setView] = useState<VisibleArea | null>(null);

  const inputRef = useRef<HTMLTextAreaElement>(null);
  const sentCharsRef = useRef(Array.from(BASE));
  const isComposingRef = useRef(false);
  const modifiersRef = useRef<string[]>([]);
  const hintTimerRef = useRef<number>();

  modifiersRef.current = activeModifiers;

  // Follow the part of the page on screen, which moves when the page is zoomed in
  // or the phone keyboard opens
  useEffect(() => {
    const viewport = window.visualViewport;
    if (!viewport) return;

    const update = () => {
      setView({
        left: viewport.offsetLeft,
        top: viewport.offsetTop,
        width: viewport.width,
        height: viewport.height,
        scale: viewport.scale
      });
    };

    update();
    viewport.addEventListener('resize', update);
    viewport.addEventListener('scroll', update);
    return () => {
      viewport.removeEventListener('resize', update);
      viewport.removeEventListener('scroll', update);
    };
  }, []);

  useEffect(() => {
    setMobileInputElement(inputRef.current);
    return () => {
      setMobileInputElement(null);
      window.clearTimeout(hintTimerRef.current);
    };
  }, []);

  // Another input, such as a dialog, takes over the keyboard
  useEffect(() => {
    if (!isKeyboardEnabled) {
      inputRef.current?.blur();
    }
  }, [isKeyboardEnabled]);

  function pressKey(code: string, shift = false, ctrl = false) {
    const keycode = getKeycode(code);
    if (keycode === undefined) return;

    let modifier = shift ? getModifierBit('ShiftLeft') : 0;
    if (ctrl) modifier |= getModifierBit('ControlLeft');
    modifiersRef.current.forEach((m) => (modifier |= getModifierBit(m)));

    send([modifier, 0, keycode, 0, 0, 0, 0, 0]);
    send([0, 0, 0, 0, 0, 0, 0, 0]);

    if (modifiersRef.current.length > 0) {
      modifiersRef.current = [];
      setActiveModifiers([]);
    }
  }

  function keyStrokes(char: string): KeyStroke[] | undefined {
    const stroke = charToKeyStroke(char, layout);
    if (stroke) return [stroke];
    if (isUnicodeOn && char >= ' ') return unicodeKeyStrokes(char);
    return undefined;
  }

  // The characters of the field that are sent. Characters that cannot be sent are left out,
  // so they never cause extra backspaces.
  function sendable(text: string) {
    const chars = Array.from(text);

    if (isUnicodeOn && isComposingRef.current) {
      // While the phone is still converting Japanese, wait for the result instead of sending the reading
      const end = chars.findIndex((c) => !charToKeyStroke(c, layout));
      return end === -1 ? chars : chars.slice(0, end);
    }

    return chars.filter((c) => keyStrokes(c));
  }

  function showHint() {
    setIsHintVisible(true);
    window.clearTimeout(hintTimerRef.current);
    hintTimerRef.current = window.setTimeout(() => setIsHintVisible(false), 5000);
  }

  function resetField() {
    const input = inputRef.current;
    if (!input) return;

    input.value = BASE;
    input.setSelectionRange(BASE.length, BASE.length);
    sentCharsRef.current = Array.from(BASE);
  }

  // Send the difference between what was already sent and the field's current text.
  // This follows the phone keyboard's composition, autocorrect and backspace alike.
  function sync(value: string) {
    const current = sendable(value);
    const previous = sentCharsRef.current;

    let same = 0;
    while (same < previous.length && same < current.length && previous[same] === current[same]) {
      same++;
    }

    for (let i = same; i < previous.length; i++) {
      pressKey('Backspace');
    }
    for (const char of current.slice(same)) {
      keyStrokes(char)!.forEach((s) => pressKey(s.code, s.shift, s.ctrl));
    }

    sentCharsRef.current = current;

    if (!isUnicodeOn && current.length !== Array.from(value).length) {
      showHint();
    }
  }

  function handleInput(e: FormEvent<HTMLTextAreaElement>) {
    sync(e.currentTarget.value);

    if (!isComposingRef.current) {
      resetField();
    }
  }

  // The phone's conversion is settled: send what was held back during it
  function handleCompositionEnd() {
    isComposingRef.current = false;
    sync(inputRef.current?.value ?? BASE);
    resetField();
  }

  function handleFocus() {
    resetField();
    setIsOpen(true);
  }

  function handleBlur() {
    isComposingRef.current = false;
    modifiersRef.current = [];
    setActiveModifiers([]);
    setIsOpen(false);
  }

  function handleSpecialKey(key: SpecialKey) {
    if (key.modifier) {
      const next = activeModifiers.includes(key.code)
        ? activeModifiers.filter((m) => m !== key.code)
        : [...activeModifiers, key.code];
      modifiersRef.current = next;
      setActiveModifiers(next);
      return;
    }

    pressKey(key.code);
  }

  function toggleUnicode() {
    setIsUnicodeOn(!isUnicodeOn);
    storage.setTextInputUnicode(!isUnicodeOn);
  }

  function toggleLayout() {
    const next = layout === 'us' ? 'jis' : 'us';
    setLayout(next);
    storage.setTextInputLayout(next);
  }

  // Keep the focus on the hidden field, so the phone keyboard stays open
  const keepFocus = (e: { preventDefault: () => void }) => e.preventDefault();

  return (
    <>
      <textarea
        ref={inputRef}
        {...{ [TEXT_INPUT_ATTR]: '' }}
        className="pointer-events-none fixed left-0 top-0 h-8 w-8 resize-none opacity-0"
        // Inside the area on screen, so the browser never scrolls the page to show it
        style={{ fontSize: 16, top: view?.top ?? 0, left: view?.left ?? 0 }}
        defaultValue={BASE}
        autoComplete="off"
        autoCorrect="off"
        autoCapitalize="off"
        spellCheck={false}
        aria-label={t('keyboard.mobile.open')}
        onInput={handleInput}
        onCompositionStart={() => (isComposingRef.current = true)}
        onCompositionEnd={handleCompositionEnd}
        onFocus={handleFocus}
        onBlur={handleBlur}
      />

      {isOpen && (
        <div
          className="fixed z-[1001] select-none bg-neutral-900/95 text-neutral-100"
          style={keyBarStyle(view)}
          onMouseDown={keepFocus}
        >
          {isHintVisible && (
            <div className="px-3 pt-2 text-xs text-yellow-400">
              {t('keyboard.mobile.asciiOnly')}
            </div>
          )}

          <div className="flex items-center">
            <div
              className="flex flex-1 items-center space-x-1 overflow-x-auto px-1 py-1"
              style={{ scrollbarWidth: 'none' }}
            >
              <KeyButton onClick={toggleLayout} onMouseDown={keepFocus}>
                {layout === 'us' ? 'US' : 'JIS'}
              </KeyButton>

              <KeyButton
                active={isUnicodeOn}
                onClick={toggleUnicode}
                onMouseDown={keepFocus}
                aria-label={t('keyboard.mobile.unicode')}
              >
                あ
              </KeyButton>

              {specialKeys
                .filter((key) => !key.jisOnly || layout === 'jis')
                .map((key) => (
                  <KeyButton
                    key={key.code}
                    active={activeModifiers.includes(key.code)}
                    onClick={() => handleSpecialKey(key)}
                    onMouseDown={keepFocus}
                  >
                    {key.label}
                  </KeyButton>
                ))}
            </div>

            <KeyButton
              onClick={closeMobileInput}
              onMouseDown={keepFocus}
              aria-label={t('keyboard.mobile.close')}
            >
              <KeyboardOffIcon size={18} />
            </KeyButton>
          </div>
        </div>
      )}
    </>
  );
};

type VisibleArea = {
  left: number;
  top: number;
  width: number;
  height: number;
  scale: number;
};

// Puts the key bar at the bottom of the area on screen, right above the phone keyboard,
// at its normal size even while the page is zoomed in
function keyBarStyle(view: VisibleArea | null): CSSProperties {
  if (!view) {
    return { bottom: 0, left: 0, right: 0 };
  }

  return {
    left: view.left,
    top: view.top + view.height,
    width: view.width * view.scale,
    transform: `scale(${1 / view.scale}) translateY(-100%)`,
    transformOrigin: 'top left'
  };
}

type KeyButtonProps = {
  children: ReactNode;
  active?: boolean;
  onClick: () => void;
  onMouseDown: (e: { preventDefault: () => void }) => void;
  'aria-label'?: string;
};

const KeyButton = ({ children, active, onClick, onMouseDown, ...rest }: KeyButtonProps) => (
  <button
    tabIndex={-1}
    className={clsx(
      'flex h-10 min-w-[44px] flex-shrink-0 items-center justify-center whitespace-nowrap rounded border-0 px-2 font-sans text-sm text-neutral-100',
      active ? 'bg-blue-600' : 'bg-neutral-700 active:bg-neutral-600'
    )}
    onClick={onClick}
    onMouseDown={onMouseDown}
    {...rest}
  >
    {children}
  </button>
);
