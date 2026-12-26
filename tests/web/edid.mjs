/** 正しい形のEDID。markは、見分けるための1バイト。 */
export function edid(mark) {
  const data = Buffer.alloc(256);
  data.set([0, 255, 255, 255, 255, 255, 255, 0]);
  data[12] = mark;
  data[126] = 1;
  data[128] = 2;
  for (const block of [data.subarray(0, 128), data.subarray(128)]) {
    block[127] = -block.reduce((sum, byte) => sum + byte, 0);
  }
  return data;
}
