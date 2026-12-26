//! LT6911UXCのタイミング公開処理を8051のエミュレーターで動かす。
struct Memory([u8; 65536]);
impl cpu::Bus for Memory {
    fn read(&mut self, addr: u16) -> u8 {
        self.0[addr as usize]
    }
    fn write(&mut self, addr: u16, v: u8) {
        self.0[addr as usize] = v
    }
}
fn main() {
    let orig = std::fs::read(std::env::args().nth(1).unwrap()).unwrap();
    for (w, h, x, y) in [
        (720u16, 480u16, 858u16, 525u16),
        (1280, 720, 1650, 750),
        (1920, 1080, 2200, 1125),
        (2560, 1440, 2720, 1481),
        (3840, 2160, 4400, 2250),
    ] {
        let mut mem = Memory([0xa5; 65536]);
        for (address, value) in [(0x291, x), (0x293, w), (0x29b, y), (0x29d, h)] {
            mem.0[address..address + 2].copy_from_slice(&value.to_be_bytes());
        }
        for enabled in [1u8, 0] {
            let mut image = orig.clone();
            // シミュレーターの入口でR7を設定し、対象の関数を呼んでからマーカーを書いて止まる
            image[..13].copy_from_slice(&[
                0x7f, enabled, 0x12, 0x4f, 0x1a, 0x90, 0x7f, 0xff, 0x74, 0x42, 0xf0, 0x80, 0xfe,
            ]);
            let mut chip = cpu::Cpu::new(image);
            mem.0[0x7fff] = 0;
            for _ in 0..200 {
                chip.step(&mut mem);
                if mem.0[0x7fff] == 0x42 {
                    break;
                }
            }
            assert_eq!(mem.0[0x7fff], 0x42);
            for (a, v) in [(0xd426, x), (0xd432, y), (0x85ea, w), (0x85f0, h)] {
                let expected = if enabled == 1 { v } else { 0 };
                assert_eq!(&mem.0[a..a + 2], expected.to_be_bytes());
            }
        }
        println!("{}x{} on/off OK", w, h);
    }
}
