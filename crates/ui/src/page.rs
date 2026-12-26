//! 画面の絵。並びは純正と同じで、字はembedded-graphicsに付いているX11のものを使う。

use embedded_graphics::{
    framebuffer::{Framebuffer, buffer_size},
    image::GetPixel,
    mono_font::{
        MonoFont, MonoTextStyle,
        ascii::{FONT_4X6, FONT_6X10, FONT_7X13_BOLD, FONT_10X20},
    },
    pixelcolor::{
        BinaryColor::{self, Off, On},
        raw::{BigEndian, RawU1},
    },
    prelude::*,
    primitives::{PrimitiveStyle, Rectangle, RoundedRectangle},
    text::{Baseline, Text},
};

use crate::{panel::Pages, status::Status, stream::Stream};

const WIDTH: usize = 128;
const HEIGHT: usize = 64;

pub type Frame = Framebuffer<
    BinaryColor,
    RawU1,
    BigEndian,
    WIDTH,
    HEIGHT,
    { buffer_size::<BinaryColor>(WIDTH, HEIGHT) },
>;

/// 状態の画面。`turn`が増えるたびに、次のアドレスを出す。
pub fn status(status: &Status, stream: Option<&Stream>, turn: usize) -> Frame {
    let mut frame = Frame::new();
    text(&mut frame, &FONT_4X6, On, "open", 0, 9);
    let title = if status.pikvm { "PiKVM" } else { "NanoKVM" };
    label(&mut frame, &FONT_7X13_BOLD, title, [20, 0, 56, 16], true);
    fill(&mut frame, [83, 0, 3, 16]);
    label(&mut frame, &FONT_4X6, "ETH", [93, 0, 13, 7], status.eth);
    if let Some(wifi) = status.wifi {
        label(&mut frame, &FONT_4X6, "WIFI", [110, 0, 17, 7], wifi);
    }
    label(&mut frame, &FONT_4X6, "HID", [93, 9, 13, 7], status.hid);
    label(&mut frame, &FONT_4X6, "HDMI", [110, 9, 17, 7], status.hdmi);

    fill(&mut frame, [0, 24, 4, 40]);
    let turn = turn % status.addresses.len().max(1);
    let (name, address) = status.addresses.get(turn).cloned().unzip();
    let size = status
        .size
        .map(|(width, height)| format!("{width}x{height}"));
    let lines = [
        (name.unwrap_or("E IP:"), address),
        ("RES:", size),
        ("TYPE:", stream.map(|stream| stream.kind.into())),
        (
            "STREAM:",
            stream.map(|stream| format!("{} FPS", stream.fps)),
        ),
        ("QUALITY:", stream.map(|stream| stream.quality.into())),
    ];
    for (y, (name, value)) in (24..).step_by(8).zip(lines) {
        let value = value.unwrap_or_else(|| "--".into());
        text(&mut frame, &FONT_6X10, On, name, 8, y);
        text(
            &mut frame,
            &FONT_6X10,
            On,
            &value,
            128 - 6 * value.len() as i32,
            y,
        );
    }
    frame
}

/// ボタンを押している間の画面。
pub fn message(title: &str, big: &str, hint: &str) -> Frame {
    let mut frame = Frame::new();
    for (font, words, y) in [
        (&FONT_6X10, title, 3),
        (&FONT_10X20, big, 21),
        (&FONT_6X10, hint, 50),
    ] {
        let width = font.character_size.width as usize * words.len();
        text(&mut frame, font, On, words, (WIDTH - width) as i32 / 2, y);
    }
    frame
}

/// つながっているものは、白い角丸に抜き文字で出す。
fn label(frame: &mut Frame, font: &MonoFont, words: &str, area: [i32; 4], connected: bool) {
    let area = rectangle(area);
    let color = if connected {
        let corner = Size::new_equal(area.size.height.div_ceil(6));
        let Ok(()) = RoundedRectangle::with_equal_corners(area, corner)
            .into_styled(PrimitiveStyle::with_fill(On))
            .draw(frame);
        Off
    } else {
        On
    };
    // 字の枠は、右と下に1点ずつ余白を持つ
    let size = font.character_size;
    let width = size.width * words.len() as u32 - 1;
    let x = (area.size.width - width).div_ceil(2) as i32;
    let y = (area.size.height + 1 - size.height).div_ceil(2) as i32;
    let corner = area.top_left + Point::new(x, y);
    text(frame, font, color, words, corner.x, corner.y);
}

/// 小さい字の点は、+の形で下の行にもかかるので、2点四方に描き直す。
fn text(frame: &mut Frame, font: &MonoFont, color: BinaryColor, words: &str, x: i32, y: i32) {
    let style = MonoTextStyle::new(font, color);
    let plain = words.replace(['.', ':'], " ");
    let Ok(_) = Text::with_baseline(&plain, Point::new(x, y), style, Baseline::Top).draw(frame);
    for (x, character) in (x + 1..)
        .step_by(font.character_size.width as usize)
        .zip(words.chars())
    {
        if character == ':' {
            fill(frame, [x, y + 3, 2, 2]);
        }
        if character == ':' || character == '.' {
            fill(frame, [x, y + 6, 2, 2]);
        }
    }
}

fn fill(frame: &mut Frame, area: [i32; 4]) {
    let Ok(()) = frame.fill_solid(&rectangle(area), On);
}

fn rectangle([x, y, width, height]: [i32; 4]) -> Rectangle {
    Rectangle::new(
        Point::new(x, y),
        Size::new(width.unsigned_abs(), height.unsigned_abs()),
    )
}

/// パネルに書く形にする。`turned`なら、逆さに付いたパネルのために180度回す。
pub fn pages(frame: &Frame, turned: bool) -> Pages {
    let mut pages = [[0; WIDTH]; HEIGHT / 8];
    for (y, x) in (0..HEIGHT).flat_map(|y| (0..WIDTH).map(move |x| (y, x))) {
        let lit = if turned {
            is_on(frame, WIDTH - 1 - x, HEIGHT - 1 - y)
        } else {
            is_on(frame, x, y)
        };
        pages[y / 8][x] |= u8::from(lit) << (y % 8);
    }
    pages
}

/// 端末やテストで見るための文字の絵。1文字が縦2点を表す。
pub fn print(frame: &Frame) -> String {
    let mut text = String::new();
    for y in (0..HEIGHT).step_by(2) {
        let line = (0..WIDTH).map(|x| match (is_on(frame, x, y), is_on(frame, x, y + 1)) {
            (false, false) => ' ',
            (true, false) => '▀',
            (false, true) => '▄',
            (true, true) => '█',
        });
        text += line.collect::<String>().trim_end();
        text.push('\n');
    }
    text
}

fn is_on(frame: &Frame, x: usize, y: usize) -> bool {
    frame.pixel(Point::new(x as i32, y as i32)) == Some(On)
}

#[cfg(test)]
pub mod tests {
    use std::fs;

    use super::*;

    /// 保存してある絵と比べる。違えば、今の絵をtarget/picturesに置く。
    pub fn compare(name: &str, frame: &Frame) {
        let here = env!("CARGO_MANIFEST_DIR");
        let stored = fs::read_to_string(format!("{here}/pictures/{name}.txt"));
        let drawn = print(frame);
        if stored.unwrap_or_default() != drawn {
            let place = format!("{here}/../../target/pictures");
            fs::create_dir_all(&place).unwrap();
            fs::write(format!("{place}/{name}.txt"), &drawn).unwrap();
            panic!("crates/ui/pictures/{name}.txtと違う。今の絵:\n{drawn}");
        }
    }

    pub fn connected() -> Status {
        Status {
            pikvm: false,
            eth: true,
            wifi: None,
            hdmi: true,
            hid: true,
            size: Some((2560, 1440)),
            addresses: vec![("E IP:", "192.0.2.10".into())],
        }
    }

    pub fn stream() -> Stream {
        Stream {
            watched: true,
            kind: "H264",
            fps: 60,
            quality: "EXTRA",
        }
    }

    #[test]
    fn everything_connected() {
        compare("connected", &status(&connected(), Some(&stream()), 0));
    }

    #[test]
    fn nothing_connected_and_no_video_program() {
        let nothing = Status {
            pikvm: false,
            eth: false,
            wifi: None,
            hdmi: false,
            hid: false,
            size: None,
            addresses: Vec::new(),
        };
        compare("nothing", &status(&nothing, None, 0));
    }

    #[test]
    fn longest_values_stay_clear_of_their_names() {
        let widest = Status {
            wifi: Some(true),
            size: Some((3840, 2160)),
            addresses: vec![("W IP:", "255.255.255.255".into())],
            ..connected()
        };
        let stream = Stream {
            kind: "MJPEG",
            fps: 144,
            quality: "MIDDLE",
            ..stream()
        };
        compare("longest", &status(&widest, Some(&stream), 0));
    }

    #[test]
    fn the_title_names_the_running_server() {
        let pikvm = Status {
            pikvm: true,
            ..connected()
        };
        compare("pikvm", &status(&pikvm, Some(&stream()), 0));
    }

    #[test]
    fn several_addresses_take_turns() {
        let one = |address: &str| Status {
            addresses: vec![("E IP:", address.into())],
            ..connected()
        };
        let both = Status {
            addresses: vec![
                ("E IP:", "192.0.2.10".into()),
                ("E IP:", "198.51.100.20".into()),
            ],
            ..connected()
        };
        for (turn, address) in ["192.0.2.10", "198.51.100.20", "192.0.2.10"]
            .into_iter()
            .enumerate()
        {
            let expected = print(&status(&one(address), None, 0));
            assert_eq!(print(&status(&both, None, turn)), expected);
        }
    }
}
