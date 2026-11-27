//! ARM (32-bit ARM7TDMI) instruction decoder for the static recompiler. Pure logic: it reads words
//! the caller supplies and never touches a ROM.
//!
//! This slice decodes the single load/store (`LDR`, `STR`, `LDRB`, `STRB`) with immediate and
//! register offsets, and the halfword and signed load/store (`LDRH`, `STRH`, `LDRSB`, `LDRSH`).
//! Every other word, and every encoding that is undefined or unpredictable, decodes to
//! [`Insn::Unhandled`]. The Thumb decoder in [`crate::thumb`] shares the [`SignExtOp`] opcode.

use crate::thumb::SignExtOp;

/// A general-purpose register, r0 to r15. Valid by construction: only [`Reg::from_bits`] builds one,
/// and it keeps the low four bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reg(u8);

impl Reg {
    /// Reads a four-bit register field.
    #[must_use]
    #[allow(clippy::cast_possible_truncation)] // Masked to four bits, so the value fits in u8.
    pub fn from_bits(bits: u32) -> Self {
        // Keep the low four bits; the value is always 0..=15 so the cast cannot truncate.
        Self((bits & 0xF) as u8)
    }

    /// The register number, 0 to 15.
    #[must_use]
    pub fn index(self) -> u8 {
        self.0
    }
}

/// The shift applied to a register offset, `[Rn, Rm, <shift>]`. Immediate shift amounts follow the
/// ARM ARM: `LSR #0` and `ASR #0` mean a shift of 32, `ROR #0` is `RRX`, and `LSL #0` is no shift.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shift {
    /// `LSL #n`, n in 0..=31. `Lsl(0)` is an unshifted register.
    Lsl(u8),
    /// `LSR #n`, n in 1..=32.
    Lsr(u8),
    /// `ASR #n`, n in 1..=32.
    Asr(u8),
    /// `ROR #n`, n in 1..=31.
    Ror(u8),
    /// `RRX`: rotate right by one through the carry flag.
    Rrx,
}

/// The offset of a single load/store (format `LDR`, `STR`, `LDRB`, `STRB`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Offset {
    /// A 12-bit unsigned magnitude in bytes. The sign comes from the `up` flag on the instruction.
    Immediate(u16),
    /// A register `Rm`, shifted by `shift`. The sign comes from the `up` flag on the instruction.
    Register { rm: Reg, shift: Shift },
}

/// The addressing mode, from the P and W bits. Writeback is part of the mode, so an instruction
/// cannot ask for writeback in a mode that has none.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Indexing {
    /// `[Rn, #offset]`: P=1, W=0. The address is `Rn +/- offset` and `Rn` is not written.
    Offset,
    /// `[Rn, #offset]!`: P=1, W=1. The address is `Rn +/- offset` and `Rn` is written back with it.
    PreIndexed,
    /// `[Rn], #offset`: P=0 (W=0). The address is `Rn`, then `Rn` is written back as `Rn +/- offset`.
    PostIndexed,
}

impl Indexing {
    /// Whether the base register `Rn` is written back.
    #[must_use]
    pub fn writes_back(self) -> bool {
        match self {
            Self::Offset => false,
            Self::PreIndexed | Self::PostIndexed => true,
        }
    }
}

/// The offset of a halfword or signed load/store. The immediate is unscaled: it is a byte offset.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HalfOffset {
    /// An 8-bit unsigned magnitude in bytes, from the split `imm4H:imm4L` field. The sign comes from
    /// the `up` flag.
    Immediate(u8),
    /// A register `Rm` with no shift. The sign comes from the `up` flag.
    Register(Reg),
}

/// One decoded ARM instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Insn {
    /// `LDR`, `STR`, `LDRB` or `STRB`, with the condition code `cond` (0 to 14; 14 is AL).
    /// `load` is L, `byte` is B, `up` is U (the offset is added when set, subtracted when clear).
    SingleLoadStore {
        cond: u8,
        load: bool,
        byte: bool,
        indexing: Indexing,
        up: bool,
        rn: Reg,
        rd: Reg,
        offset: Offset,
    },
    /// `STRH`, `LDRH`, `LDRSB` or `LDRSH`, with the condition code `cond` (0 to 14; 14 is AL).
    /// `up` is U (the offset is added when set, subtracted when clear).
    HalfwordLoadStore {
        cond: u8,
        op: SignExtOp,
        indexing: Indexing,
        up: bool,
        rn: Reg,
        rd: Reg,
        offset: HalfOffset,
    },
    /// A word this slice does not decode. The raw value is kept so the lifter can report it.
    Unhandled { raw: u32 },
}

/// Decodes one ARM word. Never fails: anything outside this slice is [`Insn::Unhandled`].
#[must_use]
#[allow(clippy::cast_possible_truncation)] // The condition is bits 31-28, so it fits in u8.
pub fn decode(word: u32) -> Insn {
    let cond = (word >> 28) as u8;
    // Condition 1111 is not an ARMv4T condition. Every class below is conditional.
    if cond == 0b1111 {
        return Insn::Unhandled { raw: word };
    }
    match (word >> 25) & 0b111 {
        // Bits 27-26 are 01: single load/store. Bit 25 is I (0 = immediate, 1 = register).
        0b010 | 0b011 => decode_single(word, cond),
        // Bits 27-25 are 000 with bits 7 and 4 set: multiply, swap, and halfword transfers. The SH
        // field (bits 6-5) separates the halfword forms from multiply and swap (SH=00).
        0b000 if (word >> 7) & 1 == 1 && (word >> 4) & 1 == 1 => decode_halfword(word, cond),
        _ => Insn::Unhandled { raw: word },
    }
}

/// The addressing mode from the P and W bits (bits 24 and 21). `P=0, W=1` is the unprivileged
/// `LDRT`/`STRT` form, which is outside this slice, so it returns `None`.
fn indexing(word: u32) -> Option<Indexing> {
    let pre = (word >> 24) & 1 == 1;
    let writeback = (word >> 21) & 1 == 1;
    match (pre, writeback) {
        (false, false) => Some(Indexing::PostIndexed),
        (true, false) => Some(Indexing::Offset),
        (true, true) => Some(Indexing::PreIndexed),
        (false, true) => None,
    }
}

/// Decodes a single load/store word (`LDR`, `STR`, `LDRB`, `STRB`).
#[allow(clippy::cast_possible_truncation)] // Every cast here is masked to its field width.
fn decode_single(word: u32, cond: u8) -> Insn {
    let immediate = (word >> 25) & 1 == 0;
    // Register-specified shifts (bit 4 with I=1) are undefined for single load/store.
    if !immediate && (word >> 4) & 1 == 1 {
        return Insn::Unhandled { raw: word };
    }
    let Some(indexing) = indexing(word) else {
        return Insn::Unhandled { raw: word };
    };
    let rn = Reg::from_bits(word >> 16);
    let rd = Reg::from_bits(word >> 12);
    // With writeback, LDR and STR are UNPREDICTABLE when Rn and Rd are the same register.
    if indexing.writes_back() && rn == rd {
        return Insn::Unhandled { raw: word };
    }
    let offset = if immediate {
        // The low 12 bits are the magnitude. The mask keeps the value within a u16.
        Offset::Immediate((word & 0xFFF) as u16)
    } else {
        Offset::Register {
            rm: Reg::from_bits(word),
            shift: decode_shift((word >> 5) & 0b11, (word >> 7) & 0b1_1111),
        }
    };
    Insn::SingleLoadStore {
        cond,
        load: (word >> 20) & 1 == 1,
        byte: (word >> 22) & 1 == 1,
        indexing,
        up: (word >> 23) & 1 == 1,
        rn,
        rd,
        offset,
    }
}

/// Decodes a shift type (bits 6-5) and an immediate amount (bits 11-7) into a [`Shift`]. A zero
/// amount is special for LSR, ASR and ROR, as the ARM ARM defines.
fn decode_shift(kind: u32, amount: u32) -> Shift {
    // The caller masks the amount to five bits, so the cast cannot truncate.
    #[allow(clippy::cast_possible_truncation)]
    let amount = amount as u8;
    match kind {
        0b00 => Shift::Lsl(amount),
        0b01 => Shift::Lsr(if amount == 0 { 32 } else { amount }),
        0b10 => Shift::Asr(if amount == 0 { 32 } else { amount }),
        _ => {
            if amount == 0 {
                Shift::Rrx
            } else {
                Shift::Ror(amount)
            }
        }
    }
}

/// Decodes a halfword or signed transfer word (`STRH`, `LDRH`, `LDRSB`, `LDRSH`).
#[allow(clippy::cast_possible_truncation)] // The immediate is built from two masked nibbles, so it fits in u8.
fn decode_halfword(word: u32, cond: u8) -> Insn {
    let load = (word >> 20) & 1 == 1;
    // SH (bits 6-5) selects the transfer. Store with SH=10 or 11 is LDRD/STRD (ARMv5TE), and
    // SH=00 is multiply or swap; neither is in this slice.
    let op = match ((word >> 5) & 0b11, load) {
        (0b01, false) => SignExtOp::Strh,
        (0b01, true) => SignExtOp::Ldrh,
        (0b10, true) => SignExtOp::Ldsb,
        (0b11, true) => SignExtOp::Ldsh,
        _ => return Insn::Unhandled { raw: word },
    };
    let Some(indexing) = indexing(word) else {
        return Insn::Unhandled { raw: word };
    };
    let rn = Reg::from_bits(word >> 16);
    let rd = Reg::from_bits(word >> 12);
    if indexing.writes_back() && rn == rd {
        return Insn::Unhandled { raw: word };
    }
    let offset = if (word >> 22) & 1 == 1 {
        // imm4H (bits 11-8) is the high nibble of the 8-bit offset, imm4L (bits 3-0) the low one.
        HalfOffset::Immediate((((word >> 4) & 0xF0) | (word & 0xF)) as u8)
    } else {
        // The register form has bits 11-8 as SBZ (should be zero). A nonzero value is UNPREDICTABLE.
        if (word >> 8) & 0xF != 0 {
            return Insn::Unhandled { raw: word };
        }
        HalfOffset::Register(Reg::from_bits(word))
    };
    Insn::HalfwordLoadStore {
        cond,
        op,
        indexing,
        up: (word >> 23) & 1 == 1,
        rn,
        rd,
        offset,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Evidence for every word below: the words were written little-endian to
    // an llvm-objdump listing (see arm/mod.rs for how to reproduce)
    // wrapped with `objcopy -I binary -O elf32-little --rename-section .data=.text,alloc,load,readonly,code,contents`,
    // and disassembled with `/usr/lib/llvm/20/bin/llvm-objdump --triple=armv4t -d`. The output is
    // arm-load-store/arm-load-store.dis in the same directory. Each test cites its line.

    fn reg(index: u8) -> Reg {
        Reg::from_bits(u32::from(index))
    }

    // Single load/store, immediate offset.

    #[test]
    fn ldr_r0_pre_offset_positive_immediate() {
        // Format LDR/STR, I=0 P=1 U=1 B=0 W=0 L=1, Rn=r1, Rd=r0, imm12=4. Rn is r1.
        // llvm-objdump line: `0: e5910004  ldr r0, [r1, #0x4]`.
        assert_eq!(
            decode(0xE591_0004),
            Insn::SingleLoadStore {
                cond: 14,
                load: true,
                byte: false,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Immediate(4),
            }
        );
    }

    #[test]
    fn ldr_r0_pre_offset_negative_immediate() {
        // U=0 subtracts the offset. llvm-objdump line: `4: e5110004  ldr r0, [r1, #-0x4]`.
        assert_eq!(
            decode(0xE511_0004),
            Insn::SingleLoadStore {
                cond: 14,
                load: true,
                byte: false,
                indexing: Indexing::Offset,
                up: false,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Immediate(4),
            }
        );
    }

    #[test]
    fn str_r0_pre_indexed_writeback_positive_immediate() {
        // P=1 W=1: writeback. llvm-objdump line: `8: e5a10004  str r0, [r1, #0x4]!`.
        assert_eq!(
            decode(0xE5A1_0004),
            Insn::SingleLoadStore {
                cond: 14,
                load: false,
                byte: false,
                indexing: Indexing::PreIndexed,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Immediate(4),
            }
        );
    }

    #[test]
    fn ldr_r0_post_indexed_positive_immediate() {
        // P=0 with an immediate offset. llvm-objdump line: `c: e4910004  ldr r0, [r1], #4`.
        assert_eq!(
            decode(0xE491_0004),
            Insn::SingleLoadStore {
                cond: 14,
                load: true,
                byte: false,
                indexing: Indexing::PostIndexed,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Immediate(4),
            }
        );
    }

    #[test]
    fn ldr_r0_post_indexed_negative_immediate() {
        // P=0 U=0. llvm-objdump line: `4c: e4110004  ldr r0, [r1], #-4`.
        assert_eq!(
            decode(0xE411_0004),
            Insn::SingleLoadStore {
                cond: 14,
                load: true,
                byte: false,
                indexing: Indexing::PostIndexed,
                up: false,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Immediate(4),
            }
        );
    }

    #[test]
    fn ldrb_r0_pre_offset_immediate_is_byte() {
        // B=1. llvm-objdump line: `10: e5d10001  ldrb r0, [r1, #0x1]`.
        assert_eq!(
            decode(0xE5D1_0001),
            Insn::SingleLoadStore {
                cond: 14,
                load: true,
                byte: true,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Immediate(1),
            }
        );
    }

    #[test]
    fn strb_r0_pre_indexed_negative_writeback() {
        // B=1, U=0, W=1. llvm-objdump line: `14: e5610001  strb r0, [r1, #-0x1]!`.
        assert_eq!(
            decode(0xE561_0001),
            Insn::SingleLoadStore {
                cond: 14,
                load: false,
                byte: true,
                indexing: Indexing::PreIndexed,
                up: false,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Immediate(1),
            }
        );
    }

    #[test]
    fn conditional_ldr_eq_is_cond_zero() {
        // The condition field is 0000 (EQ). llvm-objdump line: `50: 05910004  ldreq r0, [r1, #0x4]`.
        assert_eq!(
            decode(0x0591_0004),
            Insn::SingleLoadStore {
                cond: 0,
                load: true,
                byte: false,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Immediate(4),
            }
        );
    }

    // Single load/store, register offset (I=1, bits 11-4 are the shifted register operand).

    #[test]
    fn ldr_r0_register_offset_unshifted() {
        // I=1, shift type LSL, amount 0, Rm=r2. llvm-objdump line: `18: e7910002  ldr r0, [r1, r2]`.
        assert_eq!(
            decode(0xE791_0002),
            Insn::SingleLoadStore {
                cond: 14,
                load: true,
                byte: false,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Register {
                    rm: reg(2),
                    shift: Shift::Lsl(0),
                },
            }
        );
    }

    #[test]
    fn ldr_r0_register_offset_subtracted() {
        // U=0 subtracts the register. llvm-objdump line: `1c: e7110002  ldr r0, [r1, -r2]`.
        assert_eq!(
            decode(0xE711_0002),
            Insn::SingleLoadStore {
                cond: 14,
                load: true,
                byte: false,
                indexing: Indexing::Offset,
                up: false,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Register {
                    rm: reg(2),
                    shift: Shift::Lsl(0),
                },
            }
        );
    }

    #[test]
    fn ldr_r0_register_offset_lsl_2() {
        // Shift type LSL, amount 2. llvm-objdump line: `20: e7910102  ldr r0, [r1, r2, lsl #2]`.
        assert_eq!(
            decode(0xE791_0102),
            Insn::SingleLoadStore {
                cond: 14,
                load: true,
                byte: false,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Register {
                    rm: reg(2),
                    shift: Shift::Lsl(2),
                },
            }
        );
    }

    #[test]
    fn ldr_r0_register_offset_lsr_4_pre_indexed_writeback() {
        // Shift type LSR, amount 4, P=1 W=1. llvm-objdump line:
        // `24: e7b10222  ldr r0, [r1, r2, lsr #4]!`.
        assert_eq!(
            decode(0xE7B1_0222),
            Insn::SingleLoadStore {
                cond: 14,
                load: true,
                byte: false,
                indexing: Indexing::PreIndexed,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Register {
                    rm: reg(2),
                    shift: Shift::Lsr(4),
                },
            }
        );
    }

    #[test]
    fn str_r0_register_post_indexed() {
        // P=0, register offset. llvm-objdump line: `28: e6810002  str r0, [r1], r2`.
        assert_eq!(
            decode(0xE681_0002),
            Insn::SingleLoadStore {
                cond: 14,
                load: false,
                byte: false,
                indexing: Indexing::PostIndexed,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Register {
                    rm: reg(2),
                    shift: Shift::Lsl(0),
                },
            }
        );
    }

    #[test]
    fn ldr_r0_register_offset_asr_3() {
        // Shift type ASR, amount 3. llvm-objdump line: `54: e79101c2  ldr r0, [r1, r2, asr #3]`.
        assert_eq!(
            decode(0xE791_01C2),
            Insn::SingleLoadStore {
                cond: 14,
                load: true,
                byte: false,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Register {
                    rm: reg(2),
                    shift: Shift::Asr(3),
                },
            }
        );
    }

    #[test]
    fn ldr_r0_register_offset_ror_5() {
        // Shift type ROR, amount 5. llvm-objdump line: `58: e79102e2  ldr r0, [r1, r2, ror #5]`.
        assert_eq!(
            decode(0xE791_02E2),
            Insn::SingleLoadStore {
                cond: 14,
                load: true,
                byte: false,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Register {
                    rm: reg(2),
                    shift: Shift::Ror(5),
                },
            }
        );
    }

    #[test]
    fn ldr_r0_register_offset_rrx() {
        // Shift type ROR with amount 0 is RRX. llvm-objdump line: `5c: e7910062  ldr r0, [r1, r2, rrx]`.
        assert_eq!(
            decode(0xE791_0062),
            Insn::SingleLoadStore {
                cond: 14,
                load: true,
                byte: false,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Register {
                    rm: reg(2),
                    shift: Shift::Rrx,
                },
            }
        );
    }

    #[test]
    fn ldr_r0_register_offset_lsr_32() {
        // Shift type LSR with amount 0 is LSR #32. llvm-objdump line:
        // `60: e7910022  ldr r0, [r1, r2, lsr #32]`.
        assert_eq!(
            decode(0xE791_0022),
            Insn::SingleLoadStore {
                cond: 14,
                load: true,
                byte: false,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Register {
                    rm: reg(2),
                    shift: Shift::Lsr(32),
                },
            }
        );
    }

    #[test]
    fn ldr_r0_register_offset_asr_32() {
        // Shift type ASR with amount 0 is ASR #32. llvm-objdump line:
        // `64: e7910042  ldr r0, [r1, r2, asr #32]`.
        assert_eq!(
            decode(0xE791_0042),
            Insn::SingleLoadStore {
                cond: 14,
                load: true,
                byte: false,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: Offset::Register {
                    rm: reg(2),
                    shift: Shift::Asr(32),
                },
            }
        );
    }

    // Halfword and signed load/store (bits 27-25 are 000, bits 7 and 4 are 1, SH is nonzero).
    // The immediate form has bit 22 set: the offset is imm4H:imm4L, unscaled.

    #[test]
    fn strh_r0_immediate_offset() {
        // SH=01, L=0, I=1. llvm-objdump line: `2c: e1c100b2  strh r0, [r1, #2]`.
        assert_eq!(
            decode(0xE1C1_00B2),
            Insn::HalfwordLoadStore {
                cond: 14,
                op: SignExtOp::Strh,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: HalfOffset::Immediate(2),
            }
        );
    }

    #[test]
    fn ldrh_r0_immediate_subtracted() {
        // SH=01, L=1, I=1, U=0. llvm-objdump line: `30: e15100b2  ldrh r0, [r1, #-2]`.
        assert_eq!(
            decode(0xE151_00B2),
            Insn::HalfwordLoadStore {
                cond: 14,
                op: SignExtOp::Ldrh,
                indexing: Indexing::Offset,
                up: false,
                rn: reg(1),
                rd: reg(0),
                offset: HalfOffset::Immediate(2),
            }
        );
    }

    #[test]
    fn ldrh_r0_register_offset() {
        // I=0 (register form), SH=01, L=1, Rm=r2. llvm-objdump line: `34: e19100b2  ldrh r0, [r1, r2]`.
        assert_eq!(
            decode(0xE191_00B2),
            Insn::HalfwordLoadStore {
                cond: 14,
                op: SignExtOp::Ldrh,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: HalfOffset::Register(reg(2)),
            }
        );
    }

    #[test]
    fn ldrsb_r0_register_offset() {
        // SH=10, L=1, I=0, Rm=r2. llvm-objdump line: `38: e19100d2  ldrsb r0, [r1, r2]`.
        assert_eq!(
            decode(0xE191_00D2),
            Insn::HalfwordLoadStore {
                cond: 14,
                op: SignExtOp::Ldsb,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: HalfOffset::Register(reg(2)),
            }
        );
    }

    #[test]
    fn ldrsb_r0_immediate_offset() {
        // SH=10, L=1, I=1, imm8=2. llvm-objdump line: `74: e1d100d2  ldrsb r0, [r1, #2]`.
        assert_eq!(
            decode(0xE1D1_00D2),
            Insn::HalfwordLoadStore {
                cond: 14,
                op: SignExtOp::Ldsb,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: HalfOffset::Immediate(2),
            }
        );
    }

    #[test]
    fn ldrsh_r0_immediate_offset() {
        // SH=11, L=1, I=1, imm8=6. llvm-objdump line: `3c: e1d100f6  ldrsh r0, [r1, #6]`.
        assert_eq!(
            decode(0xE1D1_00F6),
            Insn::HalfwordLoadStore {
                cond: 14,
                op: SignExtOp::Ldsh,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: HalfOffset::Immediate(6),
            }
        );
    }

    #[test]
    fn strh_r0_register_offset() {
        // SH=01, L=0, I=0, Rm=r2. llvm-objdump line: `40: e18100b2  strh r0, [r1, r2]`.
        assert_eq!(
            decode(0xE181_00B2),
            Insn::HalfwordLoadStore {
                cond: 14,
                op: SignExtOp::Strh,
                indexing: Indexing::Offset,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: HalfOffset::Register(reg(2)),
            }
        );
    }

    #[test]
    fn ldrh_r0_pre_indexed_writeback() {
        // P=1 W=1, I=1. llvm-objdump line: `44: e1f100b2  ldrh r0, [r1, #2]!`.
        assert_eq!(
            decode(0xE1F1_00B2),
            Insn::HalfwordLoadStore {
                cond: 14,
                op: SignExtOp::Ldrh,
                indexing: Indexing::PreIndexed,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: HalfOffset::Immediate(2),
            }
        );
    }

    #[test]
    fn ldrh_r0_post_indexed_immediate() {
        // P=0, I=1, U=1. llvm-objdump line: `48: e0d100b2  ldrh r0, [r1], #2`.
        assert_eq!(
            decode(0xE0D1_00B2),
            Insn::HalfwordLoadStore {
                cond: 14,
                op: SignExtOp::Ldrh,
                indexing: Indexing::PostIndexed,
                up: true,
                rn: reg(1),
                rd: reg(0),
                offset: HalfOffset::Immediate(2),
            }
        );
    }

    #[test]
    fn ldrh_r0_post_indexed_subtracted_immediate() {
        // P=0, I=1, U=0. llvm-objdump line: `70: e05100b2  ldrh r0, [r1], #-2`.
        assert_eq!(
            decode(0xE051_00B2),
            Insn::HalfwordLoadStore {
                cond: 14,
                op: SignExtOp::Ldrh,
                indexing: Indexing::PostIndexed,
                up: false,
                rn: reg(1),
                rd: reg(0),
                offset: HalfOffset::Immediate(2),
            }
        );
    }

    // Words that stay Unhandled in this slice.

    #[test]
    fn ldrt_post_indexed_is_unhandled() {
        // P=0 W=1 is the unprivileged LDRT form, outside this slice. llvm-objdump line:
        // `68: e4b10004  ldrt r0, [r1], #4`.
        assert_eq!(decode(0xE4B1_0004), Insn::Unhandled { raw: 0xE4B1_0004 });
    }

    #[test]
    fn strd_encoding_is_unhandled_on_armv4t() {
        // SH=11 with L=0 is STRD, which ARMv5TE adds. llvm-objdump with armv4t line:
        // `6c: e1c100f2  <unknown>`, so it is not an ARMv4T instruction.
        assert_eq!(decode(0xE1C1_00F2), Insn::Unhandled { raw: 0xE1C1_00F2 });
    }

    #[test]
    fn never_execute_condition_is_unhandled_on_armv4t() {
        // Condition 1111 is not an ARMv4T condition. llvm-objdump line: `78: f5910004  <unknown>`.
        assert_eq!(decode(0xF591_0004), Insn::Unhandled { raw: 0xF591_0004 });
    }

    #[test]
    fn writeback_with_rn_equal_rd_is_unhandled() {
        // LDR with writeback and Rn == Rd is UNPREDICTABLE (ARM ARM, LDR/STR). llvm-objdump line
        // `7c: e5b11004  ldr r1, [r1, #0x4]!` shows llvm accepts the encoding, so llvm does not settle
        // the result. The decoder keeps it Unhandled and the lifter must not guess it.
        assert_eq!(decode(0xE5B1_1004), Insn::Unhandled { raw: 0xE5B1_1004 });
    }

    #[test]
    fn halfword_writeback_with_rn_equal_rd_is_unhandled() {
        // Same rule for LDRH. llvm-objdump line: `80: e1f110b2  ldrh r1, [r1, #2]!`.
        assert_eq!(decode(0xE1F1_10B2), Insn::Unhandled { raw: 0xE1F1_10B2 });
    }

    #[test]
    fn halfword_register_form_with_nonzero_sbz_is_unhandled() {
        // In the register form bits 11-8 must be zero. llvm-objdump ignores them and prints
        // `84: e19101b2  ldrh r0, [r1, r2]`, so llvm does not settle this case. Left Unhandled.
        assert_eq!(decode(0xE191_01B2), Insn::Unhandled { raw: 0xE191_01B2 });
    }
}
