// node --test 'web/src/**/*.test.mjs'
import assert from 'node:assert/strict';
import { beforeEach, mock, test } from 'node:test';

import { nextWait, whenSilent, whenVisible } from './reconnect.ts';

beforeEach(() => {
  mock.timers.reset();
  mock.timers.enable({ apis: ['setTimeout'] });
  globalThis.document = Object.assign(new EventTarget(), { hidden: false });
});

function setHidden(hidden) {
  document.hidden = hidden;
  document.dispatchEvent(new Event('visibilitychange'));
}

test('waits twice as long each time, up to 30 s', () => {
  const waits = [];
  for (let wait = 0; waits.length < 8; waits.push(wait)) wait = nextWait(wait, 29_999);
  assert.deepEqual(waits, [1000, 2000, 4000, 8000, 16_000, 30_000, 30_000, 30_000]);
});

test('starts again at 1 s after 30 s of picture', () => {
  assert.equal(nextWait(30_000, 30_000), 1000);
  assert.equal(nextWait(1000, 30_000), 1000);
});

test('calls back after the wait', () => {
  const callback = mock.fn();
  whenVisible(callback, 1000);
  mock.timers.tick(999);
  assert.equal(callback.mock.callCount(), 0);
  mock.timers.tick(1);
  assert.equal(callback.mock.callCount(), 1);
});

test('a hidden page waits until it is visible, and calls back once', () => {
  setHidden(true);
  const callback = mock.fn();
  whenVisible(callback, 1000);
  mock.timers.tick(100_000);
  setHidden(true);
  assert.equal(callback.mock.callCount(), 0);
  setHidden(false);
  setHidden(true);
  setHidden(false);
  assert.equal(callback.mock.callCount(), 1);
});

test('becoming visible does not shorten the wait', () => {
  setHidden(true);
  const callback = mock.fn();
  whenVisible(callback, 1000);
  setHidden(false);
  assert.equal(callback.mock.callCount(), 0);
  mock.timers.tick(1000);
  assert.equal(callback.mock.callCount(), 1);
});

test('can be called off during the wait and while the page is hidden', () => {
  const callback = mock.fn();
  whenVisible(callback, 1000)();
  mock.timers.tick(1000);

  setHidden(true);
  const callOff = whenVisible(callback, 1000);
  mock.timers.tick(1000);
  callOff();
  setHidden(false);
  assert.equal(callback.mock.callCount(), 0);
});

test('calls back after 25 s of silence, unless called off', () => {
  const callback = mock.fn();
  const { heard, stop } = whenSilent(callback);
  mock.timers.tick(24_999);
  heard();
  mock.timers.tick(24_999);
  assert.equal(callback.mock.callCount(), 0);
  mock.timers.tick(1);
  assert.equal(callback.mock.callCount(), 1);

  whenSilent(callback).stop();
  heard();
  stop();
  mock.timers.tick(25_000);
  assert.equal(callback.mock.callCount(), 1);
});
