//! 分配チップ用の8051アセンブラーを、受信チップのプログラムと共用する。
//! 移植元はdocs/firmware.mdを参照。

use std::{collections::HashMap, fmt, sync::LazyLock};

// オペランドの記号: i=即値 I=16bit即値 d=直接番地 b=ビット j=相対番地 k=11bit番地 w=16bit番地
const OPCODES: &str = "\
00 nop|01 ajmp k|02 ljmp w|03 rr a|04 inc a|05 inc d|06 inc @r|08 inc r|10 jbc b,j|11 acall k|12 lcall w|13 rrc a
14 dec a|15 dec d|16 dec @r|18 dec r|20 jb b,j|22 ret|23 rl a|24 add a,i|25 add a,d|26 add a,@r|28 add a,r
30 jnb b,j|32 reti|33 rlc a|34 addc a,i|35 addc a,d|36 addc a,@r|38 addc a,r
40 jc j|42 orl d,a|43 orl d,i|44 orl a,i|45 orl a,d|46 orl a,@r|48 orl a,r
50 jnc j|52 anl d,a|53 anl d,i|54 anl a,i|55 anl a,d|56 anl a,@r|58 anl a,r
60 jz j|62 xrl d,a|63 xrl d,i|64 xrl a,i|65 xrl a,d|66 xrl a,@r|68 xrl a,r
70 jnz j|72 orl c,b|73 jmp @a+dptr|74 mov a,i|75 mov d,i|76 mov @r,i|78 mov r,i
80 sjmp j|82 anl c,b|83 movc a,@a+pc|84 div ab|85 mov d,d|86 mov d,@r|88 mov d,r
90 mov dptr,I|92 mov b,c|93 movc a,@a+dptr|94 subb a,i|95 subb a,d|96 subb a,@r|98 subb a,r
a0 orl c,/b|a2 mov c,b|a3 inc dptr|a4 mul ab|a6 mov @r,d|a8 mov r,d
b0 anl c,/b|b2 cpl b|b3 cpl c|b4 cjne a,i,j|b5 cjne a,d,j|b6 cjne @r,i,j|b8 cjne r,i,j
c0 push d|c2 clr b|c3 clr c|c4 swap a|c5 xch a,d|c6 xch a,@r|c8 xch a,r
d0 pop d|d2 setb b|d3 setb c|d4 da a|d5 djnz d,j|d6 xchd a,@r|d8 djnz r,j
e0 movx a,@dptr|e2 movx a,@r|e4 clr a|e5 mov a,d|e6 mov a,@r|e8 mov a,r
f0 movx @dptr,a|f2 movx @r,a|f4 cpl a|f5 mov d,a|f6 mov @r,a|f8 mov r,a";

const REGISTERS: [(&str, i32); 21] = [
    ("p0", 0x80),
    ("sp", 0x81),
    ("dpl", 0x82),
    ("dph", 0x83),
    ("pcon", 0x87),
    ("tcon", 0x88),
    ("tmod", 0x89),
    ("tl0", 0x8a),
    ("tl1", 0x8b),
    ("th0", 0x8c),
    ("th1", 0x8d),
    ("p1", 0x90),
    ("scon", 0x98),
    ("sbuf", 0x99),
    ("p2", 0xa0),
    ("ie", 0xa8),
    ("p3", 0xb0),
    ("ip", 0xb8),
    ("psw", 0xd0),
    ("acc", 0xe0),
    ("b", 0xf0),
];

type Symbols = HashMap<String, i32>;

struct Form {
    opcode: u8,
    operands: Vec<&'static str>,
}

static FORMS: LazyLock<HashMap<&str, Vec<Form>>> = LazyLock::new(|| {
    let mut forms: HashMap<_, Vec<_>> = HashMap::new();
    for entry in OPCODES.split(['|', '\n']) {
        let (opcode, instruction) = entry.split_once(' ').unwrap();
        let (mnemonic, operands) = instruction.split_once(' ').unwrap_or((instruction, ""));
        forms.entry(mnemonic).or_default().push(Form {
            opcode: u8::from_str_radix(opcode, 16).unwrap(),
            operands: operands.split_terminator(',').collect(),
        });
    }
    forms
});

#[derive(Debug)]
pub struct Error {
    line: usize,
    message: String,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}行目: {}", self.line, self.message)
    }
}

impl std::error::Error for Error {}

/// チップが起動時に確かめるCRC-8(多項式0x31、初期値0)
pub fn crc8(data: &[u8]) -> u8 {
    data.iter().fold(0, |crc, byte| {
        (0..8).fold(crc ^ byte, |crc, _| {
            if crc & 0x80 != 0 {
                crc << 1 ^ 0x31
            } else {
                crc << 1
            }
        })
    })
}

enum Body<'a> {
    Code {
        opcode: u8,
        args: Vec<(&'static str, &'a str)>,
    },
    Data(Vec<&'a str>),
    Text(&'a str),
}

struct Item<'a> {
    line: usize,
    address: usize,
    body: Body<'a>,
}

pub fn assemble(source: &str, size: usize) -> Result<Vec<u8>, Error> {
    let mut symbols: Symbols = REGISTERS
        .map(|(name, value)| (name.to_owned(), value))
        .into();
    for (name, value) in REGISTERS
        .iter()
        .filter(|(name, _)| ["acc", "b", "psw", "tcon", "ie", "scon"].contains(name))
    {
        symbols.extend((0..8).map(|bit| (format!("{name}.{bit}"), value + bit)));
    }

    let mut items = Vec::new();
    let mut address = 0;
    for (line, text) in (1..).zip(source.lines()) {
        let body =
            parse(text, &mut address, &mut symbols).map_err(|message| Error { line, message })?;
        if let Some(body) = body {
            let start = address;
            address += body.len();
            items.push(Item {
                line,
                address: start,
                body,
            });
        }
        if address >= size {
            return Err(Error {
                line,
                message: format!("{}バイトの領域に収まらない(末尾の1バイトはCRC)", size),
            });
        }
    }

    let mut image = vec![0xff; size];
    for Item {
        line,
        address,
        body,
    } in items
    {
        let bytes = body
            .encode(address, &symbols)
            .map_err(|message| Error { line, message })?;
        image[address..address + bytes.len()].copy_from_slice(&bytes);
    }
    image[size - 1] = crc8(&image[..size - 1]);
    Ok(image)
}

/// 1行を読む。名前を登録し、.orgなら番地を進め、命令かデータがあれば返す。
fn parse<'a>(
    text: &'a str,
    address: &mut usize,
    symbols: &mut Symbols,
) -> Result<Option<Body<'a>>, String> {
    let mut text = strip_comment(text).trim();
    if let Some((name, rest)) = text.split_once(':').filter(|(name, _)| is_name(name)) {
        if symbols.insert(name.to_owned(), *address as i32).is_some() {
            return Err(format!("名前が重複: {name}"));
        }
        text = rest.trim();
    }
    if let Some((name, value)) = text
        .split_once('=')
        .filter(|(name, _)| is_name(name.trim()))
    {
        let value = evaluate(value, symbols)?;
        if symbols.insert(name.trim().to_owned(), value).is_some() {
            return Err(format!("名前が重複: {name}"));
        }
        return Ok(None);
    }
    let (word, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let rest = rest.trim();
    match word {
        "" | ".area" => Ok(None),
        ".org" => {
            let target = evaluate(rest, symbols)? as usize;
            if target < *address {
                return Err(format!(
                    "{target:#06x}までに収まらず、{address:#06x}まではみ出している"
                ));
            }
            *address = target;
            Ok(None)
        }
        ".db" => Ok(Some(Body::Data(rest.split(',').collect()))),
        ".ascii" => {
            let text = rest
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .filter(|v| !v.contains('"'))
                .ok_or("文字列を二重引用符で囲む")?;
            Ok(Some(Body::Text(text)))
        }
        _ => select(word, rest).map(Some),
    }
}

fn strip_comment(text: &str) -> &str {
    let mut quoted = false;
    let end = text.find(|c| {
        quoted ^= c == '"';
        c == ';' && !quoted
    });
    &text[..end.unwrap_or(text.len())]
}

fn is_name(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with(|c: char| c.is_ascii_digit())
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// 命令とオペランドに合う命令コードを選ぶ
fn select<'a>(mnemonic: &str, operands: &'a str) -> Result<Body<'a>, String> {
    let operands: Vec<_> = operands.split_terminator(',').map(str::trim).collect();
    for form in FORMS
        .get(mnemonic)
        .into_iter()
        .flatten()
        .filter(|form| form.operands.len() == operands.len())
    {
        let matched: Option<Vec<_>> = form
            .operands
            .iter()
            .zip(&operands)
            .map(|(kind, text)| accept(kind, text))
            .collect();
        if let Some(matched) = matched {
            return Ok(Body::Code {
                opcode: form.opcode + matched.iter().map(|(register, _)| register).sum::<u8>(),
                args: matched.into_iter().filter_map(|(_, arg)| arg).collect(),
            });
        }
    }
    Err(format!("使えない命令: {mnemonic} {}", operands.join(",")))
}

type Accepted<'a> = (u8, Option<(&'static str, &'a str)>);

/// オペランドが書式に合えば、レジスター番号と、値を埋め込む式を返す
fn accept<'a>(kind: &'static str, text: &'a str) -> Option<Accepted<'a>> {
    let register = |prefix: &str, count| {
        let number = text.strip_prefix(prefix)?.parse().ok()?;
        (number < count).then_some((number, None))
    };
    match kind {
        "r" => register("r", 8),
        "@r" => register("@r", 2),
        "i" | "I" => Some((0, Some((kind, text.strip_prefix('#')?)))),
        "/b" => Some((0, Some(("b", text.strip_prefix('/')?)))),
        "d" | "b" | "j" | "k" | "w" => {
            let reserved = text.starts_with(['#', '@', '/'])
                || ["a", "c", "ab", "dptr"].contains(&text)
                || register("r", 8).is_some();
            (!reserved).then_some((0, Some((kind, text))))
        }
        _ => (kind == text).then_some((0, None)),
    }
}

impl Body<'_> {
    fn len(&self) -> usize {
        match self {
            Body::Code { args, .. } => {
                1 + args
                    .iter()
                    .map(|(kind, _)| if ["I", "w"].contains(kind) { 2 } else { 1 })
                    .sum::<usize>()
            }
            Body::Data(values) => values.len(),
            Body::Text(text) => text.len(),
        }
    }

    fn encode(&self, address: usize, symbols: &Symbols) -> Result<Vec<u8>, String> {
        let (opcode, args) = match self {
            Body::Code { opcode, args } => (*opcode, args),
            Body::Data(values) => return values.iter().map(|value| byte(value, symbols)).collect(),
            Body::Text(text) => return Ok(text.bytes().collect()),
        };
        let next = (address + self.len()) as i32;
        let mut code = vec![opcode];
        for (kind, text) in args {
            let value = evaluate(text, symbols)?;
            match *kind {
                "j" => {
                    let offset = i8::try_from(i64::from(value) - i64::from(next))
                        .map_err(|_| format!("分岐先が遠すぎる: {text}"))?;
                    code.push(offset as u8);
                }
                "k" => {
                    if !(0..=65535).contains(&value) || (value ^ next) & 0xf800 != 0 {
                        return Err(format!("ajmpとacallは2KBの区切りを越えられない: {text}"));
                    }
                    code[0] |= (value >> 3 & 0xe0) as u8;
                    code.push(value as u8);
                }
                "I" | "w" => {
                    let value =
                        u16::try_from(value).map_err(|_| format!("2バイトに収まらない: {text}"))?;
                    code.extend(value.to_be_bytes());
                }
                _ => code.push(byte(text, symbols)?),
            }
        }
        if opcode == 0x85 {
            code.swap(1, 2); // この命令だけ、転送元が先に並ぶ
        }
        Ok(code)
    }
}

fn byte(text: &str, symbols: &Symbols) -> Result<u8, String> {
    match evaluate(text, symbols)? {
        value @ -128..=255 => Ok(value as u8),
        _ => Err(format!("1バイトに収まらない: {}", text.trim())),
    }
}

/// 足し算と引き算の式。先頭の<は式全体の下位バイト、>は上位バイトを取り出す。
fn evaluate(text: &str, symbols: &Symbols) -> Result<i32, String> {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix('<') {
        return Ok(evaluate(rest, symbols)? & 0xff);
    }
    if let Some(rest) = text.strip_prefix('>') {
        return Ok(evaluate(rest, symbols)? >> 8 & 0xff);
    }
    let Some(operator) = text.rfind(['+', '-']) else {
        return value(text, symbols);
    };
    let left = if operator == 0 {
        0
    } else {
        evaluate(&text[..operator], symbols)?
    };
    let right = value(text[operator + 1..].trim(), symbols)?;
    if text[operator..].starts_with('+') {
        left.checked_add(right)
    } else {
        left.checked_sub(right)
    }
    .ok_or_else(|| format!("式の値が大きすぎる: {text}"))
}

fn value(text: &str, symbols: &Symbols) -> Result<i32, String> {
    let number = match text.strip_prefix("0x") {
        Some(hex) => i32::from_str_radix(hex, 16).ok(),
        None => text.parse().ok(),
    };
    number
        .or_else(|| symbols.get(text).copied())
        .ok_or_else(|| format!("未定義の名前: {text}"))
}

/// 組み立てと同じ命令表を命令コードから引く。0xa5は未定義。
static DECODE: LazyLock<[Option<(&str, &Form)>; 256]> = LazyLock::new(|| {
    let mut table = [None; 256];
    for (&name, forms) in FORMS.iter() {
        for form in forms {
            let (count, step) = if form.operands.contains(&"k") {
                (8, 32)
            } else if form.operands.contains(&"r") {
                (8, 1)
            } else if form.operands.contains(&"@r") {
                (2, 1)
            } else {
                (1, 1)
            };
            for i in 0..count {
                let slot = &mut table[form.opcode as usize + step * i];
                assert!(slot.replace((name, form)).is_none());
            }
        }
    }
    table
});

pub struct Instruction {
    pub name: &'static str,
    pub operands: Vec<String>,
    pub target: Option<usize>,
    pub next: usize,
}

impl Instruction {
    pub fn text(&self) -> String {
        format!("{} {}", self.name, self.operands.join(","))
            .trim_end()
            .to_owned()
    }
}

/// 相対分岐と11ビットの分岐は、次の命令の番地を基準にする。
pub fn decode(image: &[u8], pc: usize) -> Option<Instruction> {
    let opcode = *image.get(pc)?;
    let (name, form) = DECODE[opcode as usize]?;
    let mut bytes = image[pc + 1..].iter().copied();
    let mut target = None;
    let mut operands = Vec::new();

    for &kind in &form.operands {
        let arg = match kind {
            "r" => format!("r{}", opcode & 7),
            "@r" => format!("@r{}", opcode & 1),
            "i" => format!("#0x{:02x}", bytes.next()?),
            "I" => format!("#0x{:02x}{:02x}", bytes.next()?, bytes.next()?),
            "d" => {
                let v = bytes.next()?;
                REGISTERS
                    .iter()
                    .find(|(_, n)| *n == v as i32)
                    .map_or_else(|| format!("0x{v:02x}"), |(s, _)| s.to_string())
            }
            "b" | "/b" => {
                let v = bytes.next()?;
                let prefix = if kind == "/b" { "/" } else { "" };
                let bit = REGISTERS
                    .iter()
                    .find(|(s, n)| {
                        *n == (v & 0xf8) as i32
                            && ["acc", "b", "psw", "tcon", "ie", "scon"].contains(s)
                    })
                    .map_or_else(|| format!("0x{v:02x}"), |(s, _)| format!("{s}.{}", v & 7));
                format!("{prefix}{bit}")
            }
            "j" | "k" | "w" => {
                let v = bytes.next()?;
                let after = image.len() - bytes.len();
                let dest = match kind {
                    "j" => after.checked_add_signed(v as i8 as isize)?,
                    "k" => (after & 0xf800) | ((opcode as usize & 0xe0) << 3) | v as usize,
                    _ => u16::from_be_bytes([v, bytes.next()?]) as usize,
                };
                target = Some(dest);
                format!("0x{dest:04x}")
            }
            literal => literal.to_string(),
        };
        operands.push(arg);
    }
    if opcode == 0x85 {
        operands.swap(0, 1);
    }
    Some(Instruction {
        name,
        operands,
        target,
        next: image.len() - bytes.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_opcodes() {
        // 0x100から前後どちらにも分岐でき、11ビットの番地も8通りが区別できる。
        for opcode in 0..=255 {
            let mut bytes = vec![0; 0x100];
            bytes.extend([opcode, 0x96, 0x42]);
            let ins = decode(&bytes, 0x100);
            if opcode == 0xa5 {
                assert!(ins.is_none());
                continue;
            }
            let ins = ins.unwrap();
            let source = format!(".org 0x100\n{}", ins.text());
            let assembled = assemble(&source, 0x6000).unwrap();
            assert_eq!(
                &assembled[0x100..ins.next],
                &bytes[0x100..ins.next],
                "{source}"
            );
        }
    }

    #[test]
    fn addresses_and_order() {
        let image = assemble(
            "mov 0x20,0x30\nloop: djnz r6,loop\n.org 0x7fe\nacall 0xbcd",
            0x6000,
        )
        .unwrap();
        assert_eq!(&image[..5], &[0x85, 0x30, 0x20, 0xde, 0xfe]);
        assert_eq!(&image[0x7fe..0x800], &[0x71, 0xcd]);
        assert_eq!(decode(&image, 0x7fe).unwrap().target, Some(0xbcd));
        assert_eq!(decode(&image, 3).unwrap().target, Some(3));
        assert!(decode(&[0x90, 0x05], 0).is_none());
        assert!(decode(&[0x02], 0).is_none());
    }

    #[test]
    fn image_boundaries() {
        assert_eq!(crc8(b"123456789"), 0xa2);
        for source in [
            ".org 0x5fff\nnop",
            ".org 0x100\nret\n.org 0x100",
            "sjmp 0x82",
            "ajmp 0x800",
            "acall 0x10000",
            "mov a,#0x100",
            "x: ret\nx: ret",
            ".ascii \"abc",
        ] {
            assert!(assemble(source, 0x6000).is_err(), "{source}");
        }
        let bytes = assemble(".org 0x5ffe\nret", 0x6000).unwrap();
        assert_eq!(&bytes[0x5ffd..0x5fff], &[0xff, 0x22]);
        assert_eq!(bytes[0x5fff], crc8(&bytes[..0x5fff]));
    }
}
