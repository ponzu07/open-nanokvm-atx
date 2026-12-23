//! axgzip形式への圧縮。純正のU-Bootは、カーネルとデバイスツリーをAX630Cの回路(GZIPD)で展開する。
//! NanoKVM-OS(<https://github.com/dormancygrace/NanoKVM-OS>)のaxpack.pyの移植で、出力も同じになる。

const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
/// 一致に使う距離はこれより短い。ちょうどこの距離は終端の印になる
const WINDOW: usize = 4096;
/// 一致を探すときに比べる候補の数。増やすとよく縮むが遅くなる
const MAX_CANDIDATES: usize = 24;
const HASH_BITS: u32 = 15;

struct Token {
    /// 0-255は1バイトの値、256-511は長さ3-258の一致
    symbol: u16,
    /// 一致でなければ0
    distance: u16,
}

/// axgzip形式に圧縮する。長さを8の倍数にするため、展開した結果の末尾には0が付くことがある。
/// 空の入力と2GiB以上の入力は扱えず、panicする。
pub fn compress(input: &[u8]) -> Vec<u8> {
    assert!(!input.is_empty() && input.len() < 1 << 31);
    let mut raw = input.to_vec();
    raw.resize(raw.len().next_multiple_of(8), 0);
    // 途中のブロックはトークンの数を4096の倍数にする必要があるので、分けずに1ブロックにする
    let (table, stream) = encode(&tokenize(&raw));

    let words = |values: [u32; 4]| values.map(u32::to_le_bytes).concat();
    let mut block = words([
        stream.len() as u32 - 1,
        crc32(&stream),
        raw.len() as u32 / 8 - 1,
        crc32(&raw),
    ]);
    block.extend(table);
    block.extend(stream);
    let mut output = words([
        u32::from_le_bytes(*b"20\x01\0"), // 形式の印"20"と、ブロックの数
        raw.len() as u32,
        block.len() as u32 + 16,
        crc32(&block),
    ]);
    output.extend(block);
    output
}

/// 貪欲法のLZ77
fn tokenize(data: &[u8]) -> Vec<Token> {
    const NONE: u32 = u32::MAX;
    // 先頭3バイトのハッシュが同じ位置を、新しい順につなぐ
    let mut newest = vec![NONE; 1 << HASH_BITS];
    let mut previous = vec![NONE; WINDOW];
    let mut tokens = Vec::new();
    let mut position = 0;
    while position < data.len() {
        let target = &data[position..data.len().min(position + MAX_MATCH)];
        let mut length = 1;
        let mut symbol = u16::from(data[position]);
        let mut distance = 0;
        let mut candidate = hash(target).map_or(NONE, |hash| newest[hash]);
        let mut remaining = MAX_CANDIDATES;
        while remaining > 0 && length < target.len() && candidate != NONE {
            let start = candidate as usize;
            if position - start >= WINDOW {
                break;
            }
            let pairs = target.iter().zip(&data[start..]);
            let same = pairs.take_while(|(a, b)| a == b).count();
            // ハッシュが偶然同じだけの位置は、候補に数えない
            if same >= MIN_MATCH {
                remaining -= 1;
                if same > length {
                    length = same;
                    symbol = (256 + same - MIN_MATCH) as u16;
                    distance = (position - start) as u16;
                }
            }
            candidate = previous[start % WINDOW];
        }
        tokens.push(Token { symbol, distance });
        for passed in position..position + length {
            if let Some(hash) = hash(&data[passed..]) {
                previous[passed % WINDOW] = newest[hash];
                newest[hash] = passed as u32;
            }
        }
        position += length;
    }
    // 終端の印。これがないと、GZIPDは正しく展開してもエラーを報告する
    tokens.push(Token {
        symbol: 256,
        distance: WINDOW as u16,
    });
    tokens
}

fn hash(data: &[u8]) -> Option<usize> {
    let &[a, b, c] = data.first_chunk()?;
    let key = u32::from_le_bytes([a, b, c, 0]);
    Some((key.wrapping_mul(0x9e37_79b1) >> (32 - HASH_BITS)) as usize)
}

/// トークンの並びを、符号の表とビット列にする
fn encode(tokens: &[Token]) -> (Vec<u8>, Vec<u8>) {
    let mut literal_counts = [0; 512];
    let mut distance_counts = [0; 24];
    for token in tokens {
        literal_counts[usize::from(token.symbol)] += 1;
        if token.distance > 0 {
            distance_counts[distance_code(token.distance).0] += 1;
        }
    }
    let literals = Huffman::new(&literal_counts, 21);
    let distances = Huffman::new(&distance_counts, 14);

    let mut table = BitWriter::default();
    for (limit, count) in literals.limits {
        table.put(limit, 22);
        table.put(count, 10);
    }
    for symbol in literals.symbols {
        table.put(symbol, 9);
    }
    for (limit, count) in distances.limits {
        table.put(limit, 14);
        table.put(count, 6);
    }
    // GZIPDはトークンを4096個ずつ処理する。その回数-1
    table.put((tokens.len() as u32 - 1) / 4096, 20);
    for symbol in distances.symbols {
        table.put(symbol, 5);
    }
    let mut table = table.bytes;
    table.push(crc8(&table));

    let mut stream = BitWriter::default();
    for token in tokens {
        let (code, bits) = literals.codes[usize::from(token.symbol)];
        stream.put(code, bits);
        if token.distance > 0 {
            let (symbol, extra, extra_bits) = distance_code(token.distance);
            let (code, bits) = distances.codes[symbol];
            stream.put(code, bits);
            stream.put(extra, extra_bits);
        }
    }
    stream.put(0, 7); // 書きかけのバイトを押し出す
    let mut stream = stream.bytes;
    stream.resize(stream.len().next_multiple_of(8), 0);
    (table, stream)
}

/// DEFLATEと同じ距離の符号。記号、追加ビットの値、追加ビットの数を返す
fn distance_code(distance: u16) -> (usize, u32, u32) {
    let value = u32::from(distance) - 1;
    let bits = (value | 1).ilog2().saturating_sub(1);
    let symbol = 2 * bits + (value >> bits);
    (symbol as usize, value & ((1 << bits) - 1), bits)
}

/// 正準ハフマン符号
struct Huffman {
    /// 記号ごとの符号と符号長
    codes: Vec<(u32, u32)>,
    /// 符号長ごとの、符号の上限(その値は含まない)と、そこまでの記号の数
    limits: Vec<(u32, u32)>,
    /// 符号の順に並べた記号
    symbols: Vec<u32>,
}

impl Huffman {
    fn new(counts: &[u32], max_bits: u32) -> Self {
        let lengths = code_lengths(counts, max_bits);
        let mut codes = vec![(0, 0); counts.len()];
        let mut limits = vec![(0, 0)];
        let mut symbols = Vec::new();
        let mut code = 0;
        for bits in 1..=max_bits {
            code *= 2;
            for symbol in (0..counts.len()).filter(|&symbol| lengths[symbol] == bits) {
                codes[symbol] = (code, bits);
                symbols.push(symbol as u32);
                code += 1;
            }
            limits.push((code, symbols.len() as u32));
        }
        // 純正のイメージと同じく、余りは符号のない記号で埋める
        let unused = lengths.iter().position(|&bits| bits == 0);
        symbols.resize(counts.len(), unused.unwrap_or(0) as u32);
        Self {
            codes,
            limits,
            symbols,
        }
    }
}

/// 上限を超えない範囲で最適な符号長を、package-merge法で求める。使わない記号は0
fn code_lengths(counts: &[u32], max_bits: u32) -> Vec<u32> {
    const PAIR: usize = usize::MAX;
    // 全ビット1の符号はGZIPDが別の意味に使うので、架空の記号0を足して1つ分を空けておく
    let mut leaves = vec![(1, 0)];
    for (symbol, &count) in counts.iter().enumerate() {
        if count > 0 {
            leaves.push((u64::from(count), symbol + 1));
        }
    }
    leaves.sort();
    // 各段は、すべての記号と、前の段を2つずつ束ねたものを、軽い順に並べる
    let mut rows = vec![leaves.clone()];
    for i in 1..max_bits as usize {
        let (pairs, _) = rows[i - 1].as_chunks();
        let mut row = leaves.clone();
        row.extend(pairs.iter().map(|[a, b]| (a.0 + b.0, PAIR)));
        row.sort();
        rows.push(row);
    }

    // 最後の段から軽い順に取り、束は前の段でほどく。記号を取った回数が符号長になる
    let mut lengths = vec![0; counts.len() + 1];
    let mut taken = 2 * leaves.len() - 2;
    for row in rows.iter().rev() {
        let mut pairs = 0;
        for &(_, symbol) in &row[..taken] {
            if symbol == PAIR {
                pairs += 1;
            } else {
                lengths[symbol] += 1;
            }
        }
        taken = 2 * pairs;
    }
    lengths.split_off(1)
}

/// 上位のビットから詰めて書く
#[derive(Default)]
struct BitWriter {
    bytes: Vec<u8>,
    pending: u64,
    pending_bits: u32,
}

impl BitWriter {
    fn put(&mut self, value: u32, bits: u32) {
        self.pending = self.pending << bits | u64::from(value);
        self.pending_bits += bits;
        while self.pending_bits >= 8 {
            self.pending_bits -= 8;
            self.bytes.push((self.pending >> self.pending_bits) as u8);
        }
    }
}

/// CRC-32/MPEG-2
fn crc32(data: &[u8]) -> u32 {
    let table: [u32; 256] = std::array::from_fn(|byte| {
        (0..8).fold((byte as u32) << 24, |crc, _| {
            crc << 1 ^ ((crc >> 31) * 0x04c1_1db7)
        })
    });
    data.iter().fold(!0, |crc, byte| {
        crc << 8 ^ table[usize::from((crc >> 24) as u8 ^ byte)]
    })
}

/// CRC-8(多項式0x07、初期値0)。GZIPDは確かめないが、純正のイメージにはある
fn crc8(data: &[u8]) -> u8 {
    data.iter().fold(0, |crc, byte| {
        (0..8).fold(crc ^ byte, |crc, _| crc << 1 ^ ((crc >> 7) * 0x07))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// DEFLATEの距離の記号が表す、最小の距離
    const DISTANCES: [usize; 24] = [
        1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
        2049, 3073,
    ];

    struct BitReader<'a> {
        bytes: &'a [u8],
        position: usize,
    }

    impl BitReader<'_> {
        fn take(&mut self, bits: usize) -> usize {
            (0..bits).fold(0, |value, _| {
                let bit = self.bytes[self.position / 8] >> (7 - self.position % 8) & 1;
                self.position += 1;
                value << 1 | usize::from(bit)
            })
        }

        fn symbol(&mut self, limits: &[(usize, usize)], symbols: &[usize]) -> usize {
            let mut code = 0;
            for (limit, count) in &limits[1..] {
                code = code << 1 | self.take(1);
                if code < *limit {
                    return symbols[count + code - limit];
                }
            }
            panic!("割り当てのない符号");
        }
    }

    /// 形式の決まりを確かめながら展開する。終端までの(記号, 距離)の並びも返す
    fn decompress(packed: &[u8]) -> (Vec<u8>, Vec<(usize, usize)>) {
        let (header, body) = packed.split_at(32);
        let (table, stream) = body.split_at(720);
        assert_eq!(table[719], crc8(&table[..719]));

        let mut table = BitReader {
            bytes: table,
            position: 0,
        };
        let literal_limits: Vec<_> = (0..22).map(|_| (table.take(22), table.take(10))).collect();
        let literals: Vec<_> = (0..512).map(|_| table.take(9)).collect();
        let distance_limits: Vec<_> = (0..15).map(|_| (table.take(14), table.take(6))).collect();
        let groups = table.take(20) + 1;
        let distances: Vec<_> = (0..24).map(|_| table.take(5)).collect();
        for (limits, symbols) in [(&literal_limits, &literals), (&distance_limits, &distances)] {
            let longest = limits.len() - 1;
            let (limit, count) = limits[longest];
            assert!(limit < 1 << longest, "全ビット1の符号を使っている");
            let (coded, unused) = symbols.split_at(count);
            assert!(unused.iter().all(|symbol| !coded.contains(symbol)));
        }

        let mut bits = BitReader {
            bytes: stream,
            position: 0,
        };
        let mut output = Vec::new();
        let mut tokens = Vec::new();
        loop {
            let symbol = bits.symbol(&literal_limits, &literals);
            if symbol < 256 {
                output.push(symbol as u8);
                tokens.push((symbol, 0));
                continue;
            }
            let code = bits.symbol(&distance_limits, &distances);
            let distance = DISTANCES[code] + bits.take(code.saturating_sub(2) / 2);
            tokens.push((symbol, distance));
            if (symbol, distance) == (256, 4096) {
                break;
            }
            assert!(distance < 4096);
            for _ in 0..symbol - 256 + 3 {
                output.push(output[output.len() - distance]);
            }
        }
        assert_eq!(groups, tokens.len().div_ceil(4096));
        let rest = 8 * stream.len() - bits.position;
        assert!(stream.len().is_multiple_of(8) && rest < 64 && bits.take(rest) == 0);

        let expected = [
            u32::from_le_bytes(*b"20\x01\0"),
            output.len() as u32,
            packed.len() as u32,
            crc32(&packed[16..]),
            stream.len() as u32 - 1,
            crc32(stream),
            output.len() as u32 / 8 - 1,
            crc32(&output),
        ];
        assert_eq!(header, expected.map(u32::to_le_bytes).as_flattened());
        (output, tokens)
    }

    fn round_trip(input: &[u8]) -> Vec<(usize, usize)> {
        let (output, tokens) = decompress(&compress(input));
        let mut expected = input.to_vec();
        expected.resize(input.len().next_multiple_of(8), 0);
        assert!(output == expected);
        tokens
    }

    /// 同じ3バイトの並びが2度現れず、一致が見つからない列
    fn unique(length: usize) -> Vec<u8> {
        let numbers = 0x8000..=u16::MAX;
        numbers.flat_map(u16::to_le_bytes).take(length).collect()
    }

    fn random(length: usize) -> Vec<u8> {
        let mut state = 1u32;
        let next = |_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        };
        (0..length).map(next).collect()
    }

    #[test]
    fn crcs_match_the_published_check_values() {
        assert_eq!(crc32(b"123456789"), 0x0376_e6e7);
        assert_eq!(crc8(b"123456789"), 0xf4);
    }

    #[test]
    fn tiny_inputs() {
        for length in 1..=40 {
            round_trip(&vec![0; length]);
            round_trip(&random(length));
        }
    }

    #[test]
    #[should_panic(expected = "is_empty")]
    fn empty_input() {
        compress(&[]);
    }

    #[test]
    fn repetitive_inputs() {
        round_trip(&[0; 100_000]);
        round_trip(&b"abc".repeat(33_333));
        round_trip(&random(4095).repeat(5));
    }

    #[test]
    fn random_input() {
        round_trip(&random(100_003));
    }

    /// 長さと距離がまちまちの写しの間に、乱数の断片を挟む
    #[test]
    fn mixed_input() {
        let mut input = random(5000);
        for piece in random(8000).chunks(8) {
            let distance = usize::from(u16::from_le_bytes([piece[0], piece[1]])) % 5000 + 1;
            let start = input.len() - distance;
            for i in start..start + usize::from(piece[2]) {
                input.push(input[i]);
            }
            input.extend(&piece[3..]);
        }
        round_trip(&input);
    }

    #[test]
    fn prefers_a_longer_match_to_a_nearer_one() {
        assert!(round_trip(b"abcdefgh1abc2abcdefgh").contains(&(256 + 8 - 3, 13)));
    }

    #[test]
    fn longest_and_farthest_match() {
        let mut input = unique(4102);
        input.extend_from_within(7..7 + 258);
        assert_eq!(round_trip(&input)[4102..], [(511, 4095), (256, 4096)]);

        // 1バイト遠いと使えない
        let mut input = unique(4102);
        input.extend_from_within(6..6 + 258);
        assert_eq!(round_trip(&input).len(), input.len() + 1);
    }

    /// 終端を含めて4096個までは1組、4097個からは2組になる
    #[test]
    fn token_groups() {
        for (literals, copied) in [(4094, 10), (4095, 9)] {
            let mut input = unique(literals);
            input.extend_from_within(..copied);
            assert_eq!(round_trip(&input).len(), literals + 2);
        }
        assert_eq!(round_trip(&unique(65_536)).len(), 65_537);
    }

    /// 出現数が極端に偏っても上限に収まり、空くのは全ビット1の符号だけになる
    #[test]
    fn limited_code_lengths() {
        let mut counts = vec![1, 1];
        for i in 2..40 {
            counts.push(counts[i - 2] + counts[i - 1]);
        }
        for max_bits in [14, 21] {
            let lengths = code_lengths(&counts, max_bits);
            let codes: u32 = lengths.iter().map(|bits| 1 << (max_bits - bits)).sum();
            assert_eq!(codes, (1 << max_bits) - 1);
        }
    }
}
