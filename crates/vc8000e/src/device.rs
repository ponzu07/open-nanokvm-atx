//! カーネルドライバーとのやり取り。unsafeなコードはこのモジュールにだけ置く。

use crate::invalid;
use rustix::{
    io::retry_on_intr,
    ioctl::{Opcode, Updater, ioctl, opcode},
    mm::{MapFlags, ProtFlags, mmap, munmap},
};
use std::{
    fs::File,
    io,
    os::fd::{AsRawFd, BorrowedFd, OwnedFd},
    ptr, slice,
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
    module: u16,
    /// 動いている回路の数
    cores: u16,
    /// 命令列から見た、回路のレジスターの番地
    registers: u16,
    _others: [u16; 7],
    version: u32,
}

/// ドライバーのexchange_parameter。1区画分の仕事
#[repr(C)]
#[derive(Default)]
struct Job {
    _time: u32,
    module: u16,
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
/// 結果の区画の中で、回路のレジスターが書き出される位置
const REGISTERS: usize = 0x800;

/// 回路の種類。値はドライバーのmodule_type
#[derive(Clone, Copy)]
pub enum Core {
    Video = 0,
    Jpeg = 3,
}

/// 開いた回路と、その作業メモリー
pub struct Device {
    fd: OwnedFd,
    core: Core,
    session: Arc<()>,
    commands: Mapping,
    results: Mapping,
    results_bus: u64,
    output: Mapping,
    memory_bus: u32,
    /// 動かしている仕事の区画
    slot: Option<u16>,
}

impl Device {
    /// `memory`バイトの作業メモリーを確保する。先頭の`output`バイトに、回路が結果を書く。
    pub fn open(core: Core, memory: u32, output: u32) -> io::Result<Self> {
        let mut options = File::options();
        let fd = OwnedFd::from(options.read(true).write(true).open("/dev/es_venc")?);

        let mut config = Config {
            module: core as u16,
            ..Config::default()
        };
        // SAFETY: 28番の引数はConfig
        unsafe { request::<GET_CONFIG, _>(&fd, &mut config)? };
        if config.cores == 0 {
            return Err(io::Error::other("the core did not start"));
        }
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

        let mut allocated = Memory {
            size: memory.into(),
            bus: 0,
        };
        // SAFETY: 36番の引数はMemory
        unsafe { request::<ALLOCATE, _>(&fd, &mut allocated)? };
        let shared = ProtFlags::READ | ProtFlags::WRITE;
        Ok(Self {
            commands: Mapping::new(&fd, pools.commands.address, pools.commands.size, shared)?,
            results: Mapping::new(&fd, pools.results.address, pools.results.size, shared)?,
            results_bus: pools.results.bus,
            output: Mapping::new(&fd, allocated.bus, output, ProtFlags::READ)?,
            memory_bus: bus32(allocated.bus, memory)?,
            core,
            fd,
            session: Arc::new(()),
            slot: None,
        })
    }

    /// 1フレームが`size`バイトの画像が入るdma-bufを、入力として取り込む。
    pub fn import(&self, dmabuf: BorrowedFd<'_>, size: u32) -> io::Result<Input> {
        let mut buffer = DmaBuf {
            fd: dmabuf.as_raw_fd(),
            ..DmaBuf::default()
        };
        // SAFETY: 38番の引数はDmaBuf
        unsafe { request::<IMPORT, _>(&self.fd, &mut buffer)? };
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

    /// 命令列を動かす。`commands`には、作業メモリー、入力、結果の置き場所のアドレスを渡す。
    pub fn start(
        &mut self,
        input: &Input,
        commands: impl FnOnce(u32, u32, u64) -> Vec<u32>,
    ) -> io::Result<()> {
        if !Arc::ptr_eq(&input.session, &self.session) {
            return Err(invalid("input was imported into another encoder".into()));
        }
        if self.slot.is_some() {
            return Err(invalid("the previous frame is not finished".into()));
        }
        let mut job = Job {
            module: self.core as u16,
            ..Job::default()
        };
        // SAFETY: 29番の引数はJob
        unsafe { request::<RESERVE, _>(&self.fd, &mut job)? };
        let started = self.start_in_slot(job.slot, input, commands);
        if started.is_ok() {
            self.slot = Some(job.slot);
        } else {
            let _ = self.release(job.slot);
        }
        started
    }

    fn start_in_slot(
        &self,
        slot: u16,
        input: &Input,
        commands: impl FnOnce(u32, u32, u64) -> Vec<u32>,
    ) -> io::Result<()> {
        let start = usize::from(slot) * SLOT;
        if start + SLOT > self.commands.size.min(self.results.size) {
            return Err(io::Error::other(format!("slot out of range: {slot}")));
        }
        let registers = start + REGISTERS;
        // 書き出されなかったときに、前の結果を読まないようにする
        for offset in (0..4 * 512).step_by(8) {
            self.results.write(registers + offset, 0);
        }
        let status = self.results_bus + registers as u64;
        let commands = commands(self.memory_bus, input.bus, status);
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
        unsafe { request::<RUN, _>(&self.fd, &mut job) }
    }

    /// `start`で始めた仕事が終わるのを待ち、回路の状態と、書かれたバイト数を返す。
    pub fn finish(&mut self) -> io::Result<(u32, u32)> {
        let Some(slot) = self.slot.take() else {
            return Err(invalid("no frame was started".into()));
        };
        let mut result = slot;
        // SAFETY: 31番の引数はu16で、区画の番号を渡すと結果が返る
        let waited = unsafe { request::<WAIT, _>(&self.fd, &mut result) };
        let registers = usize::from(slot) * SLOT + REGISTERS;
        let register = |number: usize| {
            let pair = self.results.read(registers + number / 2 * 8);
            (pair >> (number % 2 * 32)) as u32
        };
        let (status, size) = (register(1), register(9));
        let released = self.release(slot);
        waited?;
        released?;
        if result != 0 {
            return Err(io::Error::other(format!("encoding failed: {result}")));
        }
        Ok((status, size))
    }

    fn release(&self, mut slot: u16) -> io::Result<()> {
        // SAFETY: 32番の引数は区画の番号
        unsafe { request::<RELEASE, _>(&self.fd, &mut slot) }
    }

    /// 作業メモリーに書かれた結果の、`start`バイト目から`size`バイト
    pub fn output(&self, start: usize, size: usize) -> &[u8] {
        assert!(self.slot.is_none() && start + size <= self.output.size);
        let start = self.output.start.cast::<u8>().wrapping_add(start);
        discard_cache(start, size);
        // SAFETY: 範囲は確かめた。回路は止まっていて、次に動かすには&mut selfが要る
        unsafe { slice::from_raw_parts(start, size) }
    }
}

impl Drop for Device {
    /// 動いている間に閉じると、ドライバーは割り込みを止めたまま、回路が止まるのを待つ。
    fn drop(&mut self) {
        let _ = self.finish();
    }
}

/// 取り込んだ入力バッファー。取り込んだエンコーダーでしか使えない。
#[derive(Clone)]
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
///
/// 命令列と結果の区画は、CPUのキャッシュを通らない。読むたびに待たされるので、8バイトずつ読み書きする。
/// 出力の領域はキャッシュを通り、読むことしかできない。
struct Mapping {
    start: *mut u64,
    size: usize,
}

impl Mapping {
    /// ドライバーは、バスアドレスをファイルの位置とみなしてマップする
    fn new(fd: &OwnedFd, bus: u64, size: u32, access: ProtFlags) -> io::Result<Self> {
        let size = size as usize;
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

/// CPUのキャッシュに残っている、回路が書く前の中身を捨てる。
///
/// CPUから書くことはないので、メモリーに書き戻される古い中身はない。
fn discard_cache(start: *const u8, size: usize) {
    #[cfg(target_arch = "aarch64")]
    {
        const LINE: usize = 64; // Cortex-A53
        let skipped = start.addr() % LINE;
        for offset in (0..skipped + size).step_by(LINE) {
            let line = start.wrapping_sub(skipped).wrapping_add(offset);
            // SAFETY: 読める場所のキャッシュを捨てるだけで、メモリーの中身は変わらない
            unsafe {
                std::arch::asm!("dc civac, {}", in(reg) line, options(nostack, preserves_flags));
            }
        }
        // SAFETY: 捨て終わるのを待つだけ
        unsafe { std::arch::asm!("dsb sy", options(nostack, preserves_flags)) };
    }
    #[cfg(not(target_arch = "aarch64"))]
    let _ = (start, size);
}
