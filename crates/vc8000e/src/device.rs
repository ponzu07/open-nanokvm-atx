//! カーネルドライバーとのやり取り。unsafeなコードはこのモジュールにだけ置く。

use crate::{
    invalid,
    program::{Frame, Layout, SLICE},
};
use rustix::{
    io::retry_on_intr,
    ioctl::{Opcode, Updater, ioctl, opcode},
    mm::{MapFlags, ProtFlags, mmap, munmap},
};
use std::{
    fs::File,
    io,
    os::fd::{AsRawFd, BorrowedFd, OwnedFd},
    ptr,
    sync::Arc,
};

// 32番までは、ドライバーの定義が引数をポインターとしているので、番号にその大きさが入る
const GET_POOLS: Opcode = opcode::read_write::<usize>(b'k', 25);
const GET_CONFIG: Opcode = opcode::read_write::<usize>(b'k', 28);
const RESERVE: Opcode = opcode::read_write::<usize>(b'k', 29);
const RUN: Opcode = opcode::read::<usize>(b'k', 30);
const WAIT: Opcode = opcode::read::<usize>(b'k', 31);
const RELEASE: Opcode = opcode::read::<usize>(b'k', 32);
// 構造体の大きさは番号に入らないので、間違えてもエラーにならず、別のメモリーが壊れる
const _: () =
    assert!(size_of::<Pools>() == 72 && size_of::<Config>() == 24 && size_of::<Job>() == 16);

const ALLOCATE: Opcode = opcode::read_write::<Memory>(b'k', 36);
const IMPORT: Opcode = opcode::read_write::<DmaBuf>(b'k', 38);

/// ドライバーのcmdbuf_mem_parameter。命令列と、実行した結果の置き場所
#[repr(C)]
#[derive(Default)]
struct Pools {
    commands: Pool,
    results: Pool,
    _base: u64,
}

/// 同じ大きさの区画に分かれたメモリー
#[repr(C)]
#[derive(Default)]
struct Pool {
    _kernel: u64,
    address: u64,
    /// 回路から見たアドレス
    bus: u64,
    size: u32,
    slot: u16,
}

/// ドライバーのconfig_parameter
#[repr(C)]
#[derive(Default)]
struct Config {
    /// 0がH.264のエンコーダー
    _module: u16,
    _cores: u16,
    /// 命令列から見た、エンコーダーのレジスターの番地
    registers: u16,
    _others: [u16; 7],
    version: u32,
}

/// ドライバーのexchange_parameter。1区画分の仕事
#[repr(C)]
#[derive(Default)]
struct Job {
    _time: u32,
    _module: u16,
    size: u16,
    _priority: u16,
    slot: u16,
    _core: u16,
    _node: u16,
}

/// ドライバーのframebuf_parameter
#[repr(C)]
#[derive(Default)]
struct Memory {
    size: u64,
    bus: u64,
}

/// ドライバーのdmabuf_import_parameter
#[repr(C)]
#[derive(Default)]
struct DmaBuf {
    fd: i32,
    bus: u64,
    size: u64,
}

/// 1区画の大きさ
const SLOT: usize = 0x2000;
/// 結果の区画の中で、エンコーダーのレジスターが書き出される位置
const REGISTERS: usize = 0x800;

/// 開いたエンコーダーと、その作業メモリー
pub struct Device {
    fd: OwnedFd,
    session: Arc<()>,
    commands: Mapping,
    results: Mapping,
    results_bus: u64,
    output: Mapping,
    memory_bus: u32,
    pub layout: Layout,
}

impl Device {
    pub fn open(layout: Layout) -> io::Result<Self> {
        let mut options = File::options();
        let fd = OwnedFd::from(options.read(true).write(true).open("/dev/es_venc")?);

        let mut config = Config::default();
        // SAFETY: 28番の引数はConfig
        unsafe { request::<GET_CONFIG, _>(&fd, &mut config)? };
        let mut pools = Pools::default();
        // SAFETY: 25番の引数はPools
        unsafe { request::<GET_POOLS, _>(&fd, &mut pools)? };
        // 命令列は、この版の回路と配置を前提に作っている
        if config.version != 0x4342_1500
            || config.registers != 0x1000
            || usize::from(pools.commands.slot) != SLOT
            || usize::from(pools.results.slot) != SLOT
        {
            return Err(io::Error::other("unsupported encoder"));
        }

        let mut memory = Memory {
            size: layout.size.into(),
            bus: 0,
        };
        // SAFETY: 36番の引数はMemory
        unsafe { request::<ALLOCATE, _>(&fd, &mut memory)? };
        Ok(Self {
            commands: Mapping::new(&fd, pools.commands.address, pools.commands.size)?,
            results: Mapping::new(&fd, pools.results.address, pools.results.size)?,
            results_bus: pools.results.bus,
            output: Mapping::new(&fd, memory.bus, layout.output_size())?,
            memory_bus: bus32(memory.bus, layout.size)?,
            layout,
            fd,
            session: Arc::new(()),
        })
    }

    pub fn import(&self, dmabuf: BorrowedFd<'_>) -> io::Result<Input> {
        let mut buffer = DmaBuf {
            fd: dmabuf.as_raw_fd(),
            ..DmaBuf::default()
        };
        // SAFETY: 38番の引数はDmaBuf
        unsafe { request::<IMPORT, _>(&self.fd, &mut buffer)? };
        let size = self.layout.input_size();
        if buffer.size < size.into() {
            let actual = buffer.size;
            return Err(invalid(format!(
                "input of {actual} bytes is smaller than one frame ({size} bytes)"
            )));
        }
        Ok(Input {
            bus: bus32(buffer.bus, size)?,
            session: self.session.clone(),
        })
    }

    /// 1フレームを符号化し、できたスライスのバイト数を返す
    pub fn run(&mut self, input: &Input, frame: &Frame) -> io::Result<usize> {
        if !Arc::ptr_eq(&input.session, &self.session) {
            return Err(invalid("input was imported into another encoder".into()));
        }
        let mut job = Job::default();
        // SAFETY: 29番の引数はJob
        unsafe { request::<RESERVE, _>(&self.fd, &mut job)? };
        let mut slot = job.slot;
        let size = self.run_in_slot(slot, input, frame);
        // SAFETY: 32番の引数は区画の番号
        let released = unsafe { request::<RELEASE, _>(&self.fd, &mut slot) };
        let size = size?;
        released?;
        Ok(size)
    }

    fn run_in_slot(&self, slot: u16, input: &Input, frame: &Frame) -> io::Result<usize> {
        let start = usize::from(slot) * SLOT;
        if start + SLOT > self.commands.size.min(self.results.size) {
            return Err(io::Error::other(format!("slot out of range: {slot}")));
        }
        let registers = start + REGISTERS;
        // 書き出されなかったときに、前の結果を読まないようにする
        for offset in (0..4 * 512).step_by(8) {
            self.results.write(registers + offset, 0);
        }
        let commands = self.layout.commands(
            self.memory_bus,
            input.bus,
            self.results_bus + registers as u64,
            frame,
        );
        for (i, &[low, high]) in commands.as_chunks().0.iter().enumerate() {
            let pair = u64::from(high) << 32 | u64::from(low);
            self.commands.write(start + 8 * i, pair);
        }

        let mut job = Job {
            size: 4 * commands.len() as u16,
            slot,
            ..Job::default()
        };
        // SAFETY: 30番の引数は、番号の定義とは違ってJob
        unsafe { request::<RUN, _>(&self.fd, &mut job)? };
        let mut result = slot;
        // SAFETY: 31番の引数はu16で、区画の番号を渡すと結果が返る
        unsafe { request::<WAIT, _>(&self.fd, &mut result)? };

        let register = |number: usize| {
            let pair = self.results.read(registers + number / 2 * 8);
            (pair >> (number % 2 * 32)) as u32
        };
        let (status, size) = (register(1), register(9));
        // 0x04は1フレームの完了、0x08から0x40と0x200はエラーや時間切れの印
        if result != 0 || status & 0x27c != 0x04 || size == 0 || size > self.layout.slice_limit {
            return Err(io::Error::other(format!(
                "encoding failed: result {result}, status {status:#x}, {size} bytes"
            )));
        }
        Ok(size as usize)
    }

    /// 直前の`run`でできたスライスを、`out`の末尾に足す
    pub fn read(&self, size: usize, out: &mut Vec<u8>) {
        let end = out.len() + size;
        for offset in (0..size).step_by(8) {
            let bytes = self.output.read(SLICE as usize + offset).to_ne_bytes();
            out.extend_from_slice(&bytes);
        }
        out.truncate(end);
    }
}

/// 取り込んだ入力バッファー。取り込んだエンコーダーでしか使えない。
pub struct Input {
    bus: u32,
    /// 取り込んだエンコーダーの印。Inputが残っている間は、ほかのエンコーダーと重ならない
    session: Arc<()>,
}

/// レジスターは32ビットなので、領域の全体がその範囲にあることを確かめる
fn bus32(bus: u64, size: u32) -> io::Result<u32> {
    u32::try_from(bus)
        .ok()
        .filter(|bus| bus.checked_add(size).is_some())
        .ok_or_else(|| io::Error::other(format!("address does not fit into 32 bits: {bus:#x}")))
}

/// ドライバーに要求を送る。シグナルで中断されたときは、引数が変わっていないので送り直す。
///
/// # Safety
/// `T`は、ドライバーがその番号で読み書きする型でなければならない。
unsafe fn request<const OPCODE: Opcode, T>(fd: &OwnedFd, argument: &mut T) -> io::Result<()> {
    // SAFETY: 型が正しいことは、呼び出し元が保証する
    retry_on_intr(|| unsafe { ioctl(fd, Updater::<OPCODE, T>::new(argument)) })?;
    Ok(())
}

/// 回路と共有するメモリー。
/// CPUのキャッシュを通らず、読むたびに待たされるので、8バイトずつ読み書きする。
struct Mapping {
    start: *mut u64,
    size: usize,
}

impl Mapping {
    /// ドライバーは、バスアドレスをファイルの位置とみなしてマップする
    fn new(fd: &OwnedFd, bus: u64, size: u32) -> io::Result<Self> {
        let size = size as usize;
        let access = ProtFlags::READ | ProtFlags::WRITE;
        // SAFETY: 空いている場所に新しくマップするので、ほかのメモリーには触れない
        let start = unsafe { mmap(ptr::null_mut(), size, access, MapFlags::SHARED, fd, bus)? };
        Ok(Self {
            start: start.cast(),
            size,
        })
    }

    fn at(&self, offset: usize) -> *mut u64 {
        assert!(offset.is_multiple_of(8) && offset + 8 <= self.size);
        self.start.wrapping_add(offset / 8)
    }

    fn read(&self, offset: usize) -> u64 {
        // SAFETY: atが範囲と境界を確かめている
        unsafe { self.at(offset).read_volatile() }
    }

    fn write(&self, offset: usize, value: u64) {
        // SAFETY: atが範囲と境界を確かめている
        unsafe { self.at(offset).write_volatile(value) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        // SAFETY: newでマップした範囲で、このあと使われることはない
        let _ = unsafe { munmap(self.start.cast(), self.size) };
    }
}
