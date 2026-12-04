//! The filters that go in front of LZMA2 in an `.xz` block or a raw stream: delta, and the
//! branch-call-jump (BCJ) filters that turn the relative addresses in machine code into absolute
//! ones, which repeat, for x86, PowerPC, IA-64, ARM, ARM-Thumb, SPARC, ARM64 and RISC-V. Each
//! works in both directions and keeps what it needs between calls, so the data can arrive in
//! pieces.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BcjKind {
    X86,
    PowerPc,
    Ia64,
    Arm,
    ArmThumb,
    Sparc,
    Arm64,
    RiscV,
}

impl BcjKind {
    /// The `.xz` filter ID.
    pub fn id(self) -> u64 {
        match self {
            BcjKind::X86 => 0x04,
            BcjKind::PowerPc => 0x05,
            BcjKind::Ia64 => 0x06,
            BcjKind::Arm => 0x07,
            BcjKind::ArmThumb => 0x08,
            BcjKind::Sparc => 0x09,
            BcjKind::Arm64 => 0x0a,
            BcjKind::RiscV => 0x0b,
        }
    }

    pub fn from_id(id: u64) -> Option<BcjKind> {
        Some(match id {
            0x04 => BcjKind::X86,
            0x05 => BcjKind::PowerPc,
            0x06 => BcjKind::Ia64,
            0x07 => BcjKind::Arm,
            0x08 => BcjKind::ArmThumb,
            0x09 => BcjKind::Sparc,
            0x0a => BcjKind::Arm64,
            0x0b => BcjKind::RiscV,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            BcjKind::X86 => "x86",
            BcjKind::PowerPc => "powerpc",
            BcjKind::Ia64 => "ia64",
            BcjKind::Arm => "arm",
            BcjKind::ArmThumb => "armthumb",
            BcjKind::Sparc => "sparc",
            BcjKind::Arm64 => "arm64",
            BcjKind::RiscV => "riscv",
        }
    }

    pub fn from_name(name: &str) -> Option<BcjKind> {
        Some(match name {
            "x86" => BcjKind::X86,
            "powerpc" | "ppc" => BcjKind::PowerPc,
            "ia64" => BcjKind::Ia64,
            "arm" => BcjKind::Arm,
            "armthumb" | "arm_thumb" => BcjKind::ArmThumb,
            "sparc" => BcjKind::Sparc,
            "arm64" => BcjKind::Arm64,
            "riscv" => BcjKind::RiscV,
            _ => return None,
        })
    }

    /// The start offset must be a multiple of this.
    pub fn alignment(self) -> u32 {
        match self {
            BcjKind::X86 => 1,
            BcjKind::PowerPc | BcjKind::Arm | BcjKind::Sparc | BcjKind::Arm64 => 4,
            BcjKind::ArmThumb | BcjKind::RiscV => 2,
            BcjKind::Ia64 => 16,
        }
    }

    /// How many bytes at the end of the data a filter holds back until more arrive.
    pub fn hold_back(self) -> usize {
        match self {
            BcjKind::X86 => 4,
            BcjKind::Ia64 => 15,
            BcjKind::RiscV => 7,
            BcjKind::Arm | BcjKind::PowerPc | BcjKind::Sparc | BcjKind::Arm64 => 3,
            BcjKind::ArmThumb => 3,
        }
    }
}

/// A BCJ filter in one direction.
pub struct Bcj {
    kind: BcjKind,
    encode: bool,
    now_pos: u32,
    prev_mask: u32,
}

#[inline]
fn r32le(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
#[inline]
fn r32be(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}
#[inline]
fn w32le(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
#[inline]
fn w32be(b: &mut [u8], at: usize, v: u32) {
    b[at..at + 4].copy_from_slice(&v.to_be_bytes());
}

impl Bcj {
    pub fn new(kind: BcjKind, start_offset: u32, encode: bool) -> Bcj {
        Bcj {
            kind,
            encode,
            now_pos: start_offset,
            prev_mask: 0,
        }
    }

    /// Filters the start of `buf` in place and returns how many bytes are finished; the rest
    /// must be presented again, with more bytes after it, or left as they are at the end of
    /// the data.
    pub fn code(&mut self, buf: &mut [u8]) -> usize {
        let done = match self.kind {
            BcjKind::X86 => self.x86(buf),
            BcjKind::PowerPc => self.powerpc(buf),
            BcjKind::Ia64 => self.ia64(buf),
            BcjKind::Arm => self.arm(buf),
            BcjKind::ArmThumb => self.armthumb(buf),
            BcjKind::Sparc => self.sparc(buf),
            BcjKind::Arm64 => self.arm64(buf),
            BcjKind::RiscV => self.riscv(buf),
        };
        self.now_pos = self.now_pos.wrapping_add(done as u32);
        done
    }

    fn x86(&mut self, buf: &mut [u8]) -> usize {
        if buf.len() <= 4 {
            return 0;
        }
        let size = buf.len() - 4;
        let now_pos = self.now_pos.wrapping_add(5);
        let mut prev_mask = self.prev_mask;
        let mut prev_pos = 0usize;
        let msbyte = |b: u8| b.wrapping_add(1) & 0xfe == 0;
        let mut i = 0usize;
        while i < size {
            if buf[i] & 0xfe != 0xe8 {
                i += 1;
                continue;
            }
            let gap = i - prev_pos;
            prev_mask = if gap > 3 { 0 } else { prev_mask >> gap };
            prev_pos = i;
            if msbyte(buf[i + 4])
                && (prev_mask == 0
                    || (prev_mask <= 4
                        && prev_mask != 3
                        && !msbyte(buf[i + 1 + (prev_mask >> 1) as usize])))
            {
                let src = r32le(buf, i + 1);
                let mut pc = now_pos.wrapping_add(i as u32);
                if !self.encode {
                    pc = 0u32.wrapping_sub(pc);
                }
                let mut dest = src.wrapping_add(pc);
                if prev_mask != 0 {
                    let j = (prev_mask & 6) << 2;
                    if msbyte((dest >> j) as u8) {
                        dest ^= (0x100u32 << j) - 1;
                        dest = dest.wrapping_add(pc);
                    }
                }
                dest &= 0x01ff_ffff;
                dest |= 0u32.wrapping_sub(dest & 0x0100_0000);
                w32le(buf, i + 1, dest);
                i += 5;
            } else {
                prev_mask |= 1 << 3;
                i += 1;
            }
        }
        let gap = i - prev_pos;
        self.prev_mask = if gap > 3 { 0 } else { prev_mask >> gap };
        i
    }

    fn arm(&mut self, buf: &mut [u8]) -> usize {
        let mut i = 0;
        while i + 4 <= buf.len() {
            if buf[i + 3] == 0xeb {
                let src =
                    u32::from(buf[i + 2]) << 16 | u32::from(buf[i + 1]) << 8 | u32::from(buf[i]);
                let src = src << 2;
                let pc = self.now_pos.wrapping_add(i as u32 + 8);
                let dest = if self.encode {
                    pc.wrapping_add(src)
                } else {
                    src.wrapping_sub(pc)
                } >> 2;
                buf[i + 2] = (dest >> 16) as u8;
                buf[i + 1] = (dest >> 8) as u8;
                buf[i] = dest as u8;
            }
            i += 4;
        }
        i
    }

    fn armthumb(&mut self, buf: &mut [u8]) -> usize {
        let mut i = 0;
        while i + 4 <= buf.len() {
            if buf[i + 1] & 0xf8 == 0xf0 && buf[i + 3] & 0xf8 == 0xf8 {
                let src = (u32::from(buf[i + 1]) & 7) << 19
                    | u32::from(buf[i]) << 11
                    | (u32::from(buf[i + 3]) & 7) << 8
                    | u32::from(buf[i + 2]);
                let src = src << 1;
                let pc = self.now_pos.wrapping_add(i as u32 + 4);
                let dest = if self.encode {
                    pc.wrapping_add(src)
                } else {
                    src.wrapping_sub(pc)
                } >> 1;
                buf[i + 1] = 0xf0 | ((dest >> 19) & 7) as u8;
                buf[i] = (dest >> 11) as u8;
                buf[i + 3] = 0xf8 | ((dest >> 8) & 7) as u8;
                buf[i + 2] = dest as u8;
                i += 2;
            }
            i += 2;
        }
        i
    }

    fn powerpc(&mut self, buf: &mut [u8]) -> usize {
        let mut i = 0;
        while i + 4 <= buf.len() {
            if buf[i] >> 2 == 0x12 && buf[i + 3] & 3 == 1 {
                let src = (u32::from(buf[i]) & 3) << 24
                    | u32::from(buf[i + 1]) << 16
                    | u32::from(buf[i + 2]) << 8
                    | (u32::from(buf[i + 3]) & !3);
                let pc = self.now_pos.wrapping_add(i as u32);
                let dest = if self.encode {
                    pc.wrapping_add(src)
                } else {
                    src.wrapping_sub(pc)
                };
                buf[i] = 0x48 | ((dest >> 24) & 3) as u8;
                buf[i + 1] = (dest >> 16) as u8;
                buf[i + 2] = (dest >> 8) as u8;
                buf[i + 3] &= 3;
                buf[i + 3] |= dest as u8;
            }
            i += 4;
        }
        i
    }

    fn sparc(&mut self, buf: &mut [u8]) -> usize {
        let mut i = 0;
        while i + 4 <= buf.len() {
            if (buf[i] == 0x40 && buf[i + 1] & 0xc0 == 0x00)
                || (buf[i] == 0x7f && buf[i + 1] & 0xc0 == 0xc0)
            {
                let src = r32be(buf, i) << 2;
                let pc = self.now_pos.wrapping_add(i as u32);
                let dest = if self.encode {
                    pc.wrapping_add(src)
                } else {
                    src.wrapping_sub(pc)
                } >> 2;
                let dest = ((0u32.wrapping_sub((dest >> 22) & 1) << 22) & 0x3fff_ffff)
                    | (dest & 0x3f_ffff)
                    | 0x4000_0000;
                w32be(buf, i, dest);
            }
            i += 4;
        }
        i
    }

    fn ia64(&mut self, buf: &mut [u8]) -> usize {
        const BRANCH_TABLE: [u32; 32] = [
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4, 4, 6, 6, 0, 0, 7, 7, 4, 4, 0, 0, 4,
            4, 0, 0,
        ];
        let mut i = 0;
        while i + 16 <= buf.len() {
            let mask = BRANCH_TABLE[(buf[i] & 0x1f) as usize];
            let mut bit_pos = 5u32;
            for slot in 0..3 {
                if (mask >> slot) & 1 != 0 {
                    let byte_pos = (bit_pos >> 3) as usize;
                    let bit_res = bit_pos & 7;
                    let mut instruction = 0u64;
                    for j in 0..6 {
                        instruction |= u64::from(buf[i + j + byte_pos]) << (8 * j);
                    }
                    let mut norm = instruction >> bit_res;
                    if (norm >> 37) & 0xf == 0x5 && (norm >> 9) & 0x7 == 0 {
                        let mut src = ((norm >> 13) & 0xf_ffff) as u32;
                        src |= (((norm >> 36) & 1) as u32) << 20;
                        src <<= 4;
                        let pc = self.now_pos.wrapping_add(i as u32);
                        let dest = if self.encode {
                            pc.wrapping_add(src)
                        } else {
                            src.wrapping_sub(pc)
                        } >> 4;
                        norm &= !(0x8f_ffffu64 << 13);
                        norm |= u64::from(dest & 0xf_ffff) << 13;
                        norm |= u64::from(dest & 0x10_0000) << (36 - 20);
                        instruction &= (1u64 << bit_res) - 1;
                        instruction |= norm << bit_res;
                        for j in 0..6 {
                            buf[i + j + byte_pos] = (instruction >> (8 * j)) as u8;
                        }
                    }
                }
                bit_pos += 41;
            }
            i += 16;
        }
        i
    }

    fn arm64(&mut self, buf: &mut [u8]) -> usize {
        let size = buf.len() & !3;
        let mut i = 0;
        while i < size {
            let mut pc = self.now_pos.wrapping_add(i as u32);
            let mut instr = r32le(buf, i);
            if instr >> 26 == 0x25 {
                let src = instr;
                instr = 0x9400_0000;
                pc >>= 2;
                if !self.encode {
                    pc = 0u32.wrapping_sub(pc);
                }
                instr |= src.wrapping_add(pc) & 0x03ff_ffff;
                w32le(buf, i, instr);
            } else if instr & 0x9f00_0000 == 0x9000_0000 {
                let src = ((instr >> 29) & 3) | ((instr >> 3) & 0x001f_fffc);
                if src.wrapping_add(0x0002_0000) & 0x001c_0000 != 0 {
                    i += 4;
                    continue;
                }
                instr &= 0x9000_001f;
                pc >>= 12;
                if !self.encode {
                    pc = 0u32.wrapping_sub(pc);
                }
                let dest = src.wrapping_add(pc);
                instr |= (dest & 3) << 29;
                instr |= (dest & 0x0003_fffc) << 3;
                instr |= 0u32.wrapping_sub(dest & 0x0002_0000) & 0x00e0_0000;
                w32le(buf, i, instr);
            }
            i += 4;
        }
        i
    }

    fn riscv(&mut self, buf: &mut [u8]) -> usize {
        if buf.len() < 8 {
            return 0;
        }
        let size = buf.len() - 8;
        let not_auipc_pair =
            |auipc: u32, inst2: u32| ((auipc << 8) ^ inst2.wrapping_sub(3)) & 0xf8003;
        let not_special = |auipc: u32, rs1: u32| (auipc.wrapping_sub(0x3117) << 18) >= (rs1 & 0x1d);
        let mut i = 0usize;
        while i <= size {
            let mut inst = u32::from(buf[i]);
            if inst == 0xef {
                let b1 = u32::from(buf[i + 1]);
                if b1 & 0x0d != 0 {
                    i += 2;
                    continue;
                }
                let b2 = u32::from(buf[i + 2]);
                let b3 = u32::from(buf[i + 3]);
                let pc = self.now_pos.wrapping_add(i as u32);
                if self.encode {
                    let mut addr = (b1 & 0xf0) << 8
                        | (b2 & 0x0f) << 16
                        | (b2 & 0x10) << 7
                        | (b2 & 0xe0) >> 4
                        | (b3 & 0x7f) << 4
                        | (b3 & 0x80) << 13;
                    addr = addr.wrapping_add(pc);
                    buf[i + 1] = ((b1 & 0x0f) | ((addr >> 13) & 0xf0)) as u8;
                    buf[i + 2] = (addr >> 9) as u8;
                    buf[i + 3] = (addr >> 1) as u8;
                } else {
                    let mut addr = (b1 & 0xf0) << 13 | b2 << 9 | b3 << 1;
                    addr = addr.wrapping_sub(pc);
                    buf[i + 1] = ((b1 & 0x0f) | ((addr >> 8) & 0xf0)) as u8;
                    buf[i + 2] =
                        (((addr >> 16) & 0x0f) | ((addr >> 7) & 0x10) | ((addr << 4) & 0xe0)) as u8;
                    buf[i + 3] = (((addr >> 4) & 0x7f) | ((addr >> 13) & 0x80)) as u8;
                }
                i += 4;
            } else if inst & 0x7f == 0x17 {
                inst |= u32::from(buf[i + 1]) << 8;
                inst |= u32::from(buf[i + 2]) << 16;
                inst |= u32::from(buf[i + 3]) << 24;
                let inst2;
                if inst & 0xe80 != 0 {
                    // The rd of the AUIPC is neither x0 nor x2.
                    let second = r32le(buf, i + 4);
                    if not_auipc_pair(inst, second) != 0 {
                        i += 6;
                        continue;
                    }
                    if self.encode {
                        let mut addr = inst & 0xffff_f000;
                        addr =
                            addr.wrapping_add((second >> 20).wrapping_sub((second >> 19) & 0x1000));
                        addr = addr.wrapping_add(self.now_pos.wrapping_add(i as u32));
                        inst = 0x17 | (2 << 7) | (second << 12);
                        w32le(buf, i, inst);
                        w32be(buf, i + 4, addr);
                        i += 8;
                        continue;
                    }
                    let addr = (inst & 0xffff_f000).wrapping_add(second >> 20);
                    inst = 0x17 | (2 << 7) | (second << 12);
                    inst2 = addr;
                } else {
                    let rs1 = inst >> 27;
                    if not_special(inst, rs1) {
                        i += 4;
                        continue;
                    }
                    if self.encode {
                        let fake_addr = r32le(buf, i + 4);
                        let fake_inst2 = (inst >> 12) | (fake_addr << 20);
                        inst = 0x17 | (rs1 << 7) | (fake_addr & 0xffff_f000);
                        w32le(buf, i, inst);
                        w32le(buf, i + 4, fake_inst2);
                        i += 8;
                        continue;
                    }
                    let mut addr = r32be(buf, i + 4);
                    addr = addr.wrapping_sub(self.now_pos.wrapping_add(i as u32));
                    inst2 = (inst >> 12) | (addr << 20);
                    inst = 0x17 | (rs1 << 7) | (addr.wrapping_add(0x800) & 0xffff_f000);
                }
                w32le(buf, i, inst);
                w32le(buf, i + 4, inst2);
                i += 8;
            } else {
                i += 2;
            }
        }
        i
    }
}

/// The delta filter: each byte becomes its difference from the byte `distance` before it.
pub struct Delta {
    distance: usize,
    history: [u8; 256],
    count: usize,
    encode: bool,
}

impl Delta {
    pub fn new(distance: usize, encode: bool) -> Delta {
        Delta {
            distance,
            history: [0; 256],
            count: 0,
            encode,
        }
    }

    pub fn code(&mut self, buf: &mut [u8]) {
        let d = self.distance;
        let mut n = self.count;
        if self.encode {
            for b in buf.iter_mut() {
                let original = *b;
                let before = self.history[n.wrapping_sub(d) & 255];
                self.history[n & 255] = original;
                *b = original.wrapping_sub(before);
                n = n.wrapping_add(1);
            }
        } else {
            for b in buf.iter_mut() {
                let before = self.history[n.wrapping_sub(d) & 255];
                let out = b.wrapping_add(before);
                self.history[n & 255] = out;
                *b = out;
                n = n.wrapping_add(1);
            }
        }
        self.count = n;
    }
}
