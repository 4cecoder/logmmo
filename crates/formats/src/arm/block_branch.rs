//! ARM (32-bit ARM7TDMI) instruction decoder for the static recompiler. Pure logic: it reads
//! words the caller supplies and never touches a ROM.
//!
//! This slice decodes the block transfer forms (LDM and STM with the four addressing modes),
//! branch and branch-with-link (B and BL with 24-bit signed offsets), BX, and SWI. Every other
//! word is kept as [`Insn::Unhandled`]. Branch offsets are byte offsets from `address + 8`, which
//! is the ARM PC value; [`branch_target`] applies that rule.

/// A general register, r0 to r15. Valid by construction: only [`Reg::from_bits`] builds one, and
/// it keeps the low four bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reg(u8);

impl Reg {
    /// Reads a four-bit register field.
    #[must_use]
    pub fn from_bits(bits: u32) -> Self {
        // Keep the low four bits; the value is always 0..=15 so the cast cannot truncate.
        Self((bits & 0b1111) as u8)
    }

    /// The register number, 0 to 15.
    #[must_use]
    pub fn index(self) -> u8 {
        self.0
    }
}

/// The addressing mode of a block transfer, from the P (before) and U (up) bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockMode {
    /// P=0, U=1: increment after. Printed as `ldm`/`stm` with no suffix.
    Ia,
    /// P=1, U=1: increment before. Printed as `ldmib`/`stmib`.
    Ib,
    /// P=0, U=0: decrement after. Printed as `ldmda`/`stmda`.
    Da,
    /// P=1, U=0: decrement before. Printed as `ldmdb`/`stmdb`.
    Db,
}

/// One decoded ARM instruction. `cond` is the four-bit condition field, 0 (EQ) to 14 (AL).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Insn {
    /// `B<cond> label`. Offset is in bytes: the 24-bit field, sign-extended, times four.
    Branch { cond: u8, offset: i32 },
    /// `BL<cond> label`. Offset is in bytes, computed the same way as [`Insn::Branch`].
    BranchLink { cond: u8, offset: i32 },
    /// `BX<cond> Rm`.
    Bx { cond: u8, rm: Reg },
    /// `SWI<cond> comment24`, a software interrupt. `comment` is the 24-bit number.
    Swi { cond: u8, comment: u32 },
    /// `LDM<mode><cond> Rn{!}, {rlist}` when `load` is set, `STM<mode><cond> Rn{!}, {rlist}`
    /// otherwise. `rlist` is the 16-bit register bitmask, bit n for rn.
    BlockTransfer {
        cond: u8,
        load: bool,
        mode: BlockMode,
        writeback: bool,
        rn: Reg,
        rlist: u16,
    },
    /// A word this slice does not decode yet. The raw value is kept so the lifter can report it.
    Unhandled { raw: u32 },
}

/// Sign-extends the low `bits` bits of `value`.
fn sign_extend(value: u32, bits: u32) -> i32 {
    let shift = 32 - bits;
    (value << shift).cast_signed() >> shift
}

/// Decodes one ARM word. Returns [`Insn::Unhandled`] for every form outside this slice.
#[must_use]
pub fn decode(word: u32) -> Insn {
    let cond_bits = word >> 28;
    // Condition 1111 is the unconditional space. ARMv4T does not define it here, so it is kept
    // Unhandled rather than guessed at.
    let Ok(cond) = u8::try_from(cond_bits) else {
        return Insn::Unhandled { raw: word };
    };
    if cond == 0b1111 {
        return Insn::Unhandled { raw: word };
    }
    // BX: cond 0001 0010 1111 1111 1111 0001 Rm. Its fixed bits (27 to 4) make it disjoint from
    // the B, BL, LDM/STM and SWI prefixes below.
    if word & 0x0FFF_FFF0 == 0x012F_FF10 {
        return Insn::Bx {
            cond,
            rm: Reg::from_bits(word),
        };
    }
    match (word >> 25) & 0b111 {
        // B and BL: cond 101 L imm24. Bit 24 is L.
        0b101 => {
            let offset = sign_extend(word & 0x00FF_FFFF, 24) << 2;
            if (word >> 24) & 1 == 1 {
                Insn::BranchLink { cond, offset }
            } else {
                Insn::Branch { cond, offset }
            }
        }
        // LDM/STM: cond 100 P U S W L Rn rlist. S (bit 22) and an empty list are not settled, and
        // neither is a PC base, so those stay Unhandled.
        0b100 => {
            let p = (word >> 24) & 1 == 1;
            let u = (word >> 23) & 1 == 1;
            let s = (word >> 22) & 1 == 1;
            let rn = Reg::from_bits(word >> 16);
            let Ok(rlist) = u16::try_from(word & 0xFFFF) else {
                return Insn::Unhandled { raw: word };
            };
            if s || rlist == 0 || rn.index() == 15 {
                return Insn::Unhandled { raw: word };
            }
            let mode = match (p, u) {
                (false, true) => BlockMode::Ia,
                (true, true) => BlockMode::Ib,
                (false, false) => BlockMode::Da,
                (true, false) => BlockMode::Db,
            };
            Insn::BlockTransfer {
                cond,
                load: (word >> 20) & 1 == 1,
                mode,
                writeback: (word >> 21) & 1 == 1,
                rn,
                rlist,
            }
        }
        // SWI: cond 1111 comment24. The 0b1111 condition case returned above, so bits 27 to 24
        // being 1111 is the SWI prefix here.
        _ if (word >> 24) & 0xF == 0xF => Insn::Swi {
            cond,
            comment: word & 0x00FF_FFFF,
        },
        _ => Insn::Unhandled { raw: word },
    }
}

/// The branch target for a branch at `address`: the ARM PC is `address + 8`, plus `offset`.
#[must_use]
pub fn branch_target(address: u32, offset: i32) -> u32 {
    address.wrapping_add(8).wrapping_add_signed(offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Evidence for every word below. Each word was written as a little-endian binary to
    // an llvm-objdump listing (see arm/mod.rs for how to reproduce),
    // wrapped with `objcopy -I binary -O elf32-little` into `words.elf`, and disassembled with
    // `/usr/lib/llvm/20/bin/llvm-objdump --triple=armv4t -D`. The full listing is `words.disasm`
    // in the same directory. Each test cites its own listing line, given as `address: word text`.
    // The field layout comes from the ARM Architecture Reference Manual (`ARMv4T`) for the B,
    // BL, BX, SWI, and LDM/STM encodings.

    fn one(word: u32) -> Insn {
        decode(word)
    }

    #[test]
    fn b_zero_offset_targets_address_plus_eight() {
        // llvm-objdump line `0: ea000000 b 0x8`. Offset 0 from PC = address + 8.
        assert_eq!(
            one(0xEA00_0000),
            Insn::Branch {
                cond: 14,
                offset: 0
            }
        );
        assert_eq!(branch_target(0x0, 0), 0x8);
    }

    #[test]
    fn b_two_words_is_eight_bytes_of_offset() {
        // llvm-objdump line `4: ea000002 b 0x14 @ imm = #0x8`. imm24=2 gives offset 8.
        assert_eq!(
            one(0xEA00_0002),
            Insn::Branch {
                cond: 14,
                offset: 8
            }
        );
        assert_eq!(branch_target(0x4, 8), 0x14);
    }

    #[test]
    fn b_to_self_is_minus_eight() {
        // llvm-objdump line `8: eafffffe b 0x8 @ imm = #-0x8`. imm24=-2 gives offset -8, so the
        // branch targets its own address.
        assert_eq!(
            one(0xEAFF_FFFE),
            Insn::Branch {
                cond: 14,
                offset: -8
            }
        );
        assert_eq!(branch_target(0x8, -8), 0x8);
    }

    #[test]
    fn bl_zero_offset_targets_address_plus_eight() {
        // llvm-objdump line `c: eb000000 bl 0x14 @ imm = #0x0`.
        assert_eq!(
            one(0xEB00_0000),
            Insn::BranchLink {
                cond: 14,
                offset: 0
            }
        );
        assert_eq!(branch_target(0xC, 0), 0x14);
    }

    #[test]
    fn bl_minus_one_word_is_minus_four_bytes() {
        // llvm-objdump line `10: ebffffff bl 0x14 @ imm = #-0x4`.
        assert_eq!(
            one(0xEBFF_FFFF),
            Insn::BranchLink {
                cond: 14,
                offset: -4
            }
        );
        assert_eq!(branch_target(0x10, -4), 0x14);
    }

    #[test]
    fn b_largest_positive_offset_is_24_bit_sign_extended_and_shifted() {
        // llvm-objdump line `14: ea7fffff b 0x2000018 @ imm = #0x1fffffc`. imm24=0x7FFFFF gives
        // offset 0x1FFFFFC.
        assert_eq!(
            one(0xEA7F_FFFF),
            Insn::Branch {
                cond: 14,
                offset: 0x01FF_FFFC
            }
        );
        assert_eq!(branch_target(0x14, 0x01FF_FFFC), 0x0200_0018);
    }

    #[test]
    fn b_largest_negative_offset_is_24_bit_sign_extended_and_shifted() {
        // llvm-objdump line `18: ea800000 b 0xfe000020 @ imm = #-0x2000000`. imm24=0x800000 gives
        // offset -0x2000000; the target wraps past zero as llvm prints it.
        assert_eq!(
            one(0xEA80_0000),
            Insn::Branch {
                cond: 14,
                offset: -0x0200_0000
            }
        );
        assert_eq!(branch_target(0x18, -0x0200_0000), 0xFE00_0020);
    }

    #[test]
    fn beq_keeps_its_condition_field() {
        // llvm-objdump line `1c: 0a000000 beq 0x24 @ imm = #0x0`. Condition 0000 is EQ.
        assert_eq!(one(0x0A00_0000), Insn::Branch { cond: 0, offset: 0 });
        assert_eq!(branch_target(0x1C, 0), 0x24);
    }

    #[test]
    fn bx_lr_is_format_bx_with_rm_14() {
        // llvm-objdump line `20: e12fff1e bx lr`.
        assert_eq!(
            one(0xE12F_FF1E),
            Insn::Bx {
                cond: 14,
                rm: Reg::from_bits(14)
            }
        );
    }

    #[test]
    fn bx_r0_is_bx_with_rm_0() {
        // llvm-objdump line `24: e12fff10 bx r0`.
        assert_eq!(
            one(0xE12F_FF10),
            Insn::Bx {
                cond: 14,
                rm: Reg::from_bits(0)
            }
        );
    }

    #[test]
    fn swi_zero_is_swi_with_comment_zero() {
        // llvm-objdump line `28: ef000000 svc #0x0`. llvm names the SWI mnemonic `svc`.
        assert_eq!(
            one(0xEF00_0000),
            Insn::Swi {
                cond: 14,
                comment: 0
            }
        );
    }

    #[test]
    fn swi_takes_a_24_bit_comment() {
        // llvm-objdump line `2c: ef123456 svc #0x123456`.
        assert_eq!(
            one(0xEF12_3456),
            Insn::Swi {
                cond: 14,
                comment: 0x12_3456
            }
        );
    }

    #[test]
    fn stmia_with_writeback_is_block_transfer_mode_ia() {
        // llvm-objdump line `30: e8a0000e stm r0!, {r1, r2, r3}`. llvm prints IA with no suffix.
        assert_eq!(
            one(0xE8A0_000E),
            Insn::BlockTransfer {
                cond: 14,
                load: false,
                mode: BlockMode::Ia,
                writeback: true,
                rn: Reg::from_bits(0),
                rlist: 0x000E,
            }
        );
    }

    #[test]
    fn ldmib_with_writeback_is_block_transfer_mode_ib() {
        // llvm-objdump line `34: e9b24030 ldmib r2!, {r4, r5, lr}`.
        assert_eq!(
            one(0xE9B2_4030),
            Insn::BlockTransfer {
                cond: 14,
                load: true,
                mode: BlockMode::Ib,
                writeback: true,
                rn: Reg::from_bits(2),
                rlist: 0x4030,
            }
        );
    }

    #[test]
    fn ldmda_without_writeback_is_block_transfer_mode_da() {
        // llvm-objdump line `38: e81d0003 ldmda sp, {r0, r1}`. W=0, so the base is not written.
        assert_eq!(
            one(0xE81D_0003),
            Insn::BlockTransfer {
                cond: 14,
                load: true,
                mode: BlockMode::Da,
                writeback: false,
                rn: Reg::from_bits(13),
                rlist: 0x0003,
            }
        );
    }

    #[test]
    fn stmdb_sp_writeback_is_block_transfer_mode_db() {
        // llvm-objdump line `3c: e92d4010 push {r4, lr}`. llvm prints STMDB SP! as push; this is
        // the same instruction as the classic ARM prologue `stmdb sp!, {r4, lr}`.
        assert_eq!(
            one(0xE92D_4010),
            Insn::BlockTransfer {
                cond: 14,
                load: false,
                mode: BlockMode::Db,
                writeback: true,
                rn: Reg::from_bits(13),
                rlist: 0x4010,
            }
        );
    }

    #[test]
    fn ldmia_sp_writeback_is_block_transfer_mode_ia() {
        // llvm-objdump line `40: e8bd8010 pop {r4, pc}`. Same instruction as `ldmia sp!, {r4, pc}`.
        assert_eq!(
            one(0xE8BD_8010),
            Insn::BlockTransfer {
                cond: 14,
                load: true,
                mode: BlockMode::Ia,
                writeback: true,
                rn: Reg::from_bits(13),
                rlist: 0x8010,
            }
        );
    }

    #[test]
    fn block_transfer_with_s_bit_stays_unhandled() {
        // llvm-objdump line `44: e8d00001 ldm r0, {r0} ^`. The S bit selects the user bank or
        // loads CPSR, which this slice does not settle, so it stays Unhandled.
        assert_eq!(one(0xE8D0_0001), Insn::Unhandled { raw: 0xE8D0_0001 });
    }

    #[test]
    fn block_transfer_with_empty_list_stays_unhandled() {
        // llvm-objdump line `48: e8900000 <unknown>`. llvm cannot print an empty list, so the
        // decoder does not settle its behaviour either.
        assert_eq!(one(0xE890_0000), Insn::Unhandled { raw: 0xE890_0000 });
    }

    #[test]
    fn data_processing_word_stays_unhandled() {
        // llvm-objdump line `4c: e3a00000 mov r0, #0`. Data processing is a later slice.
        assert_eq!(one(0xE3A0_0000), Insn::Unhandled { raw: 0xE3A0_0000 });
    }

    #[test]
    fn cond_f_word_stays_unhandled() {
        // llvm-objdump line `50: fa000000 blx 0x58 @ imm = #0x0`. Condition 1111 is the
        // unconditional space; llvm's armv4t triple still prints it as blx, which ARMv4T does not
        // define. Leaving it Unhandled is a choice, listed as an open question.
        assert_eq!(one(0xFA00_0000), Insn::Unhandled { raw: 0xFA00_0000 });
    }
}
