// 届いた音声を溜めながら鳴らす。画面とは別のスレッドで動く。

const SIZE = 1 << 16;

registerProcessor('player', class extends AudioWorkletProcessor {
  sides = [new Float32Array(SIZE), new Float32Array(SIZE)];
  rate = 48000;
  position = 0; // 次に鳴らす位置
  end = 0; // 次に溜める位置
  playing = false;

  constructor() {
    super();
    this.port.onmessage = ({ data }) => this.store(data);
  }

  // サンプリング周波数に続いて、左右のサンプルが交互に並ぶ
  store(data) {
    this.rate = new DataView(data).getUint32(0, true);
    const samples = new Int16Array(data, 4);
    for (let i = 0; i < samples.length; i += 2, this.end++) {
      this.sides.forEach((side, j) => (side[this.end % SIZE] = samples[i + j] / 32768));
    }
    // まとめて届いて遅れたままになるなら、途中を飛ばす
    if (this.end - this.position > this.rate / 4) this.position = this.end - this.rate / 10;
  }

  process(_, [output]) {
    const goal = this.rate / 10; // 届くのが遅れても途切れないように、0.1秒分を溜めておく
    const queued = this.end - this.position;
    if (queued >= goal) this.playing = true;
    // 送り手とこちらのクロックは少しずれている。溜まった量が保たれるように、鳴らす速さを変える
    const adjust = Math.min(Math.max((queued / goal - 1) * 0.005, -0.005), 0.005);
    const step = (this.rate / sampleRate) * (1 + adjust);
    for (let i = 0; this.playing && i < output[0].length; i++) {
      const at = Math.floor(this.position);
      if (at + 2 >= this.end) {
        this.playing = false;
        break;
      }
      output.forEach((channel, j) => (channel[i] = between(this.sides[j], at, this.position - at)));
      this.position += step;
    }
    return true;
  }
});

// 前後4つのサンプルを通る曲線で補間する(エルミート補間)
function between(side, at, t) {
  const [a, b, c, d] = [-1, 0, 1, 2].map((offset) => side[(at + offset + SIZE) % SIZE]);
  const slope = (c - a) / 2;
  const curve2 = a - 2.5 * b + 2 * c - d / 2;
  const curve3 = (d - a) / 2 + 1.5 * (b - c);
  return ((curve3 * t + curve2) * t + slope) * t + b;
}
