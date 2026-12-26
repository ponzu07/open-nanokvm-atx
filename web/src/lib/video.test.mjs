import assert from 'node:assert/strict';
import { test } from 'node:test';

import { getSupportedVideoModes } from './video.ts';

test('a browser without WebRTC has the other modes', (t) => {
  t.after(() => delete globalThis.window);

  globalThis.window = {};
  assert.deepEqual(getSupportedVideoModes(), ['mjpeg']);

  globalThis.window = { VideoDecoder: class {} };
  assert.deepEqual(getSupportedVideoModes(), ['mjpeg', 'h264-direct']);
});
