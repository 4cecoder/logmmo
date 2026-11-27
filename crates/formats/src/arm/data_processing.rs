//! ARM (32-bit) instruction decoder for the static recompiler. Pure logic: it reads words the
//! caller supplies and never touches a ROM.
//!
//! This slice decodes the data-processing family: `AND` to `MVN` with an immediate or a register
//! second operand, the shifter operand (`LSL`, `LSR`, `ASR`, `ROR`, `RRX`, by immediate or by
//! register), the S bit and the condition field. Everything else is [`Insn::Unhandled`].
//!
//! Test words come from known ARM encodings, and each test cites its llvm-objdump line from the
//! scratchpad listing an llvm-objdump listing (see arm/mod.rs for how to reproduce)
//! (word offset in that listing is given in each test).

/// A general-purpose register, r0 to r15. Valid by construction: only [`Reg::from_bits`] builds one,
/// and it keeps the low four bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reg(u8);

impl Reg {
    /// Reads a four-bit register field.
    #[must_use]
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

/// The condition field, bits 31 to 28. Value 0b1111 is not a condition and is not decoded here.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Cond {
    Eq,
    Ne,
    Cs,
    Cc,
    Mi,
    Pl,
    Vs,
    Vc,
    Hi,
    Ls,
    Ge,
    Lt,
    Gt,
    Le,
    Al,
}

impl Cond {
    /// Reads the four-bit condition field. Returns `None` for 0b1111.
    #[must_use]
    pub fn from_bits(bits: u32) -> Option<Self> {
        const CONDS: [Option<Cond>; 16] = [
            Some(Cond::Eq),
            Some(Cond::Ne),
            Some(Cond::Cs),
            Some(Cond::Cc),
            Some(Cond::Mi),
            Some(Cond::Pl),
            Some(Cond::Vs),
            Some(Cond::Vc),
            Some(Cond::Hi),
            Some(Cond::Ls),
            Some(Cond::Ge),
            Some(Cond::Lt),
            Some(Cond::Gt),
            Some(Cond::Le),
            Some(Cond::Al),
            None,
        ];
        CONDS[(bits & 0xF) as usize]
    }
}

/// The sixteen data-processing opcodes, bits 24 to 21.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DpOp {
    And,
    Eor,
    Sub,
    Rsb,
    Add,
    Adc,
    Sbc,
    Rsc,
    Tst,
    Teq,
    Cmp,
    Cmn,
    Orr,
    Mov,
    Bic,
    Mvn,
}

impl DpOp {
    /// Reads the four-bit opcode field.
    #[must_use]
    pub fn from_bits(bits: u32) -> Self {
        const OPS: [DpOp; 16] = [
            DpOp::And,
            DpOp::Eor,
            DpOp::Sub,
            DpOp::Rsb,
            DpOp::Add,
            DpOp::Adc,
            DpOp::Sbc,
            DpOp::Rsc,
            DpOp::Tst,
            DpOp::Teq,
            DpOp::Cmp,
            DpOp::Cmn,
            DpOp::Orr,
            DpOp::Mov,
            DpOp::Bic,
            DpOp::Mvn,
        ];
        OPS[(bits & 0xF) as usize]
    }
}

/// A barrel-shifter operation, bits 6 to 5 of a register operand.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShiftOp {
    Lsl,
    Lsr,
    Asr,
    Ror,
}

/// How the second register operand is shifted.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shift {
    /// No shift: a plain register operand, or `LSL #0`.
    None,
    /// Shift by an immediate. `amount` is 1 to 32. The encoded 0 for `LSR` and `ASR` means 32.
    Imm { op: ShiftOp, amount: u8 },
    /// `RRX`: rotate right by one through the carry flag. Encoded as `ROR #0`.
    Rrx,
    /// Shift by the bottom byte of register `rs`.
    ByReg { op: ShiftOp, rs: Reg },
}

/// The second operand of a data-processing instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Operand2 {
    /// An 8-bit immediate rotated right by an even amount, already expanded to its 32-bit value.
    Immediate(u32),
    /// A register `rm` with a shift applied.
    Register { rm: Reg, shift: Shift },
}

/// One decoded ARM instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Insn {
    /// Data processing: `op{cond}{S} rd, rn, operand2`. For `TST`, `TEQ`, `CMP` and `CMN` the
    /// `set_flags` is always true and `rd` is the encoded (unused) field. For `MOV` and `MVN`
    /// the `rn` is the encoded (unused) field.
    DataProcessing {
        cond: Cond,
        op: DpOp,
        set_flags: bool,
        rn: Reg,
        rd: Reg,
        operand: Operand2,
    },
    /// A word this slice does not decode yet. The raw value is kept so the lifter can report it.
    Unhandled { raw: u32 },
}

/// Decodes one 32-bit ARM instruction word.
#[must_use]
pub fn decode(word: u32) -> Insn {
    let unhandled = Insn::Unhandled { raw: word };
    let Some(cond) = Cond::from_bits(word >> 28) else {
        return unhandled;
    };
    // Data processing has bits 27 and 26 both clear. Other patterns are other instruction groups.
    if (word >> 26) & 0b11 != 0 {
        return unhandled;
    }
    let op = DpOp::from_bits(word >> 21);
    let set_flags = (word >> 20) & 1 == 1;
    // TST, TEQ, CMP and CMN without S are the miscellaneous group (MRS, MSR, BX and others).
    let is_compare = matches!(op, DpOp::Tst | DpOp::Teq | DpOp::Cmp | DpOp::Cmn);
    if is_compare && !set_flags {
        return unhandled;
    }
    let rn = Reg::from_bits(word >> 16);
    let rd = Reg::from_bits(word >> 12);
    let operand = if (word >> 25) & 1 == 1 {
        // The 8-bit immediate is rotated right by twice the four-bit rotate field.
        let rotate = ((word >> 8) & 0xF) * 2;
        Operand2::Immediate((word & 0xFF).rotate_right(rotate))
    } else {
        // Bit 4 with bit 7 set is the multiply, swap and halfword space, not data processing.
        if word & 0x90 == 0x90 {
            return unhandled;
        }
        Operand2::Register {
            rm: Reg::from_bits(word),
            shift: decode_shift(word),
        }
    };
    Insn::DataProcessing {
        cond,
        op,
        set_flags,
        rn,
        rd,
        operand,
    }
}

/// Decodes the shifter applied to a register operand, from bits 11 to 4 of the word.
fn decode_shift(word: u32) -> Shift {
    const SHIFT_OPS: [ShiftOp; 4] = [ShiftOp::Lsl, ShiftOp::Lsr, ShiftOp::Asr, ShiftOp::Ror];
    let op = SHIFT_OPS[((word >> 5) & 0b11) as usize];
    if word & 0x10 != 0 {
        return Shift::ByReg {
            op,
            rs: Reg::from_bits(word >> 8),
        };
    }
    // The immediate amount is 5 bits. A zero amount is special for each shift type.
    let amount = ((word >> 7) & 0b1_1111) as u8;
    match (op, amount) {
        (ShiftOp::Lsl, 0) => Shift::None,
        (ShiftOp::Ror, 0) => Shift::Rrx,
        (ShiftOp::Lsr | ShiftOp::Asr, 0) => Shift::Imm { op, amount: 32 },
        _ => Shift::Imm { op, amount },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reg(index: u8) -> Reg {
        Reg::from_bits(u32::from(index))
    }

    #[test]
    fn and_r0_r1_immediate_one() {
        // Known encoding: AND Rd, Rn, #imm with cond=AL, I=1, opcode=0000, S=0.
        // llvm-objdump line (objdump.txt offset 0x00): `0: e2010001  and r0, r1, #1`.
        assert_eq!(
            decode(0xE201_0001),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::And,
                set_flags: false,
                rn: reg(1),
                rd: reg(0),
                operand: Operand2::Immediate(1),
            }
        );
    }

    #[test]
    fn eor_r2_r3_r4_register() {
        // Known encoding: EOR Rd, Rn, Rm with I=0, opcode=0001, no shift.
        // llvm-objdump line (offset 0x04): `4: e0232004  eor r2, r3, r4`.
        assert_eq!(
            decode(0xE023_2004),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Eor,
                set_flags: false,
                rn: reg(3),
                rd: reg(2),
                operand: Operand2::Register {
                    rm: reg(4),
                    shift: Shift::None,
                },
            }
        );
    }

    #[test]
    fn subs_r3_r4_immediate_five_sets_flags() {
        // Known encoding: SUBS Rd, Rn, #imm with opcode=0010, S=1.
        // llvm-objdump line (offset 0x08): `8: e2543005  subs r3, r4, #5`.
        assert_eq!(
            decode(0xE254_3005),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Sub,
                set_flags: true,
                rn: reg(4),
                rd: reg(3),
                operand: Operand2::Immediate(5),
            }
        );
    }

    #[test]
    fn rsb_r0_r1_immediate_zero() {
        // Known encoding: RSB Rd, Rn, #0 (negate) with opcode=0011.
        // llvm-objdump line (offset 0x0c): `c: e2610000  rsb r0, r1, #0`.
        assert_eq!(
            decode(0xE261_0000),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Rsb,
                set_flags: false,
                rn: reg(1),
                rd: reg(0),
                operand: Operand2::Immediate(0),
            }
        );
    }

    #[test]
    fn add_r0_r1_immediate_one() {
        // Known encoding: ADD Rd, Rn, #imm with opcode=0100.
        // llvm-objdump line (offset 0x10): `10: e2810001  add r0, r1, #1`.
        assert_eq!(
            decode(0xE281_0001),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Add,
                set_flags: false,
                rn: reg(1),
                rd: reg(0),
                operand: Operand2::Immediate(1),
            }
        );
    }

    #[test]
    fn adc_r0_r1_r2_register() {
        // Known encoding: ADC Rd, Rn, Rm with opcode=0101.
        // llvm-objdump line (offset 0x14): `14: e0a10002  adc r0, r1, r2`.
        assert_eq!(
            decode(0xE0A1_0002),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Adc,
                set_flags: false,
                rn: reg(1),
                rd: reg(0),
                operand: Operand2::Register {
                    rm: reg(2),
                    shift: Shift::None,
                },
            }
        );
    }

    #[test]
    fn sbc_r0_r1_r2_register() {
        // Known encoding: SBC Rd, Rn, Rm with opcode=0110.
        // llvm-objdump line (offset 0x18): `18: e0c10002  sbc r0, r1, r2`.
        assert_eq!(
            decode(0xE0C1_0002),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Sbc,
                set_flags: false,
                rn: reg(1),
                rd: reg(0),
                operand: Operand2::Register {
                    rm: reg(2),
                    shift: Shift::None,
                },
            }
        );
    }

    #[test]
    fn rsc_r0_r1_r2_register() {
        // Known encoding: RSC Rd, Rn, Rm with opcode=0111.
        // llvm-objdump line (offset 0x1c): `1c: e0e10002  rsc r0, r1, r2`.
        assert_eq!(
            decode(0xE0E1_0002),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Rsc,
                set_flags: false,
                rn: reg(1),
                rd: reg(0),
                operand: Operand2::Register {
                    rm: reg(2),
                    shift: Shift::None,
                },
            }
        );
    }

    #[test]
    fn tst_r0_immediate_one_sets_flags() {
        // Known encoding: TST Rn, #imm with opcode=1000, S=1 (required for TST).
        // llvm-objdump line (offset 0x20): `20: e3100001  tst r0, #1`.
        assert_eq!(
            decode(0xE310_0001),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Tst,
                set_flags: true,
                rn: reg(0),
                rd: reg(0),
                operand: Operand2::Immediate(1),
            }
        );
    }

    #[test]
    fn teq_r0_r1_register_sets_flags() {
        // Known encoding: TEQ Rn, Rm with opcode=1001, S=1.
        // llvm-objdump line (offset 0x24): `24: e1300001  teq r0, r1`.
        assert_eq!(
            decode(0xE130_0001),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Teq,
                set_flags: true,
                rn: reg(0),
                rd: reg(0),
                operand: Operand2::Register {
                    rm: reg(1),
                    shift: Shift::None,
                },
            }
        );
    }

    #[test]
    fn cmp_r0_immediate_one_sets_flags() {
        // Known encoding: CMP Rn, #imm with opcode=1010, S=1.
        // llvm-objdump line (offset 0x28): `28: e3500001  cmp r0, #1`.
        assert_eq!(
            decode(0xE350_0001),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Cmp,
                set_flags: true,
                rn: reg(0),
                rd: reg(0),
                operand: Operand2::Immediate(1),
            }
        );
    }

    #[test]
    fn cmn_r1_r2_register_sets_flags() {
        // Known encoding: CMN Rn, Rm with opcode=1011, S=1.
        // llvm-objdump line (offset 0x2c): `2c: e1710002  cmn r1, r2`.
        assert_eq!(
            decode(0xE171_0002),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Cmn,
                set_flags: true,
                rn: reg(1),
                rd: reg(0),
                operand: Operand2::Register {
                    rm: reg(2),
                    shift: Shift::None,
                },
            }
        );
    }

    #[test]
    fn orr_r0_r1_r2_lsl_three() {
        // Known encoding: ORR with a register operand shifted by LSL #3 (shift type 00, imm5=3).
        // llvm-objdump line (offset 0x30): `30: e1810182  orr r0, r1, r2, lsl #3`.
        assert_eq!(
            decode(0xE181_0182),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Orr,
                set_flags: false,
                rn: reg(1),
                rd: reg(0),
                operand: Operand2::Register {
                    rm: reg(2),
                    shift: Shift::Imm {
                        op: ShiftOp::Lsl,
                        amount: 3,
                    },
                },
            }
        );
    }

    #[test]
    fn mov_r0_r1_lsl_two() {
        // Known encoding: MOV Rd, Rm, LSL #2 (opcode=1101, Rn is unused).
        // llvm-objdump prints the alias (offset 0x34): `34: e1a00101  lsl r0, r1, #2`.
        assert_eq!(
            decode(0xE1A0_0101),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Mov,
                set_flags: false,
                rn: reg(0),
                rd: reg(0),
                operand: Operand2::Register {
                    rm: reg(1),
                    shift: Shift::Imm {
                        op: ShiftOp::Lsl,
                        amount: 2,
                    },
                },
            }
        );
    }

    #[test]
    fn bic_r0_r0_immediate_0xff() {
        // Known encoding: BIC Rd, Rn, #imm with opcode=1110.
        // llvm-objdump line (offset 0x38): `38: e3c000ff  bic r0, r0, #255`.
        assert_eq!(
            decode(0xE3C0_00FF),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Bic,
                set_flags: false,
                rn: reg(0),
                rd: reg(0),
                operand: Operand2::Immediate(0xFF),
            }
        );
    }

    #[test]
    fn mvn_r0_immediate_zero() {
        // Known encoding: MVN Rd, #imm with opcode=1111 (Rn is unused).
        // llvm-objdump line (offset 0x3c): `3c: e3e00000  mvn r0, #0`.
        assert_eq!(
            decode(0xE3E0_0000),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Mvn,
                set_flags: false,
                rn: reg(0),
                rd: reg(0),
                operand: Operand2::Immediate(0),
            }
        );
    }

    #[test]
    fn shift_lsr_by_zero_encodes_thirty_two() {
        // Shift type 01 with imm5=0 is LSR #32.
        // llvm-objdump line (offset 0x40): `40: e1a00021  lsr r0, r1, #32`.
        assert_eq!(
            decode(0xE1A0_0021),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Mov,
                set_flags: false,
                rn: reg(0),
                rd: reg(0),
                operand: Operand2::Register {
                    rm: reg(1),
                    shift: Shift::Imm {
                        op: ShiftOp::Lsr,
                        amount: 32,
                    },
                },
            }
        );
    }

    #[test]
    fn shift_asr_by_one() {
        // Shift type 10 with imm5=1 is ASR #1.
        // llvm-objdump line (offset 0x44): `44: e1a000c1  asr r0, r1, #1`.
        assert_eq!(
            decode(0xE1A0_00C1),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Mov,
                set_flags: false,
                rn: reg(0),
                rd: reg(0),
                operand: Operand2::Register {
                    rm: reg(1),
                    shift: Shift::Imm {
                        op: ShiftOp::Asr,
                        amount: 1,
                    },
                },
            }
        );
    }

    #[test]
    fn shift_ror_by_three() {
        // Shift type 11 with imm5=3 is ROR #3.
        // llvm-objdump line (offset 0x48): `48: e1a001e1  ror r0, r1, #3`.
        assert_eq!(
            decode(0xE1A0_01E1),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Mov,
                set_flags: false,
                rn: reg(0),
                rd: reg(0),
                operand: Operand2::Register {
                    rm: reg(1),
                    shift: Shift::Imm {
                        op: ShiftOp::Ror,
                        amount: 3,
                    },
                },
            }
        );
    }

    #[test]
    fn shift_rrx_is_ror_by_zero() {
        // Shift type 11 with imm5=0 is RRX.
        // llvm-objdump line (offset 0x4c): `4c: e1a00061  rrx r0, r1`.
        assert_eq!(
            decode(0xE1A0_0061),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Mov,
                set_flags: false,
                rn: reg(0),
                rd: reg(0),
                operand: Operand2::Register {
                    rm: reg(1),
                    shift: Shift::Rrx,
                },
            }
        );
    }

    #[test]
    fn shift_lsl_by_zero_is_no_shift() {
        // Shift type 00 with imm5=0 is a plain register operand.
        // llvm-objdump line (offset 0x70): `70: e1a00001  mov r0, r1`.
        assert_eq!(
            decode(0xE1A0_0001),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Mov,
                set_flags: false,
                rn: reg(0),
                rd: reg(0),
                operand: Operand2::Register {
                    rm: reg(1),
                    shift: Shift::None,
                },
            }
        );
    }

    #[test]
    fn add_r0_r1_r2_lsl_by_register_r3() {
        // Register-specified shift: bit 4 set, Rs in bits 11 to 8, shift type 00 (LSL).
        // llvm-objdump line (offset 0x50): `50: e0810312  add r0, r1, r2, lsl r3`.
        assert_eq!(
            decode(0xE081_0312),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Add,
                set_flags: false,
                rn: reg(1),
                rd: reg(0),
                operand: Operand2::Register {
                    rm: reg(2),
                    shift: Shift::ByReg {
                        op: ShiftOp::Lsl,
                        rs: reg(3),
                    },
                },
            }
        );
    }

    #[test]
    fn mov_r0_r1_ror_by_register_r2() {
        // Register-specified ROR, printed by llvm as the MOV alias.
        // llvm-objdump line (offset 0x64): `64: e1a00271  ror r0, r1, r2`.
        assert_eq!(
            decode(0xE1A0_0271),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Mov,
                set_flags: false,
                rn: reg(0),
                rd: reg(0),
                operand: Operand2::Register {
                    rm: reg(1),
                    shift: Shift::ByReg {
                        op: ShiftOp::Ror,
                        rs: reg(2),
                    },
                },
            }
        );
    }

    #[test]
    fn add_r0_r0_rotated_immediate_256() {
        // Rotated immediate: rot=12 (bits 11 to 8), imm8=1, value 1 ROR 24 = 0x100.
        // llvm-objdump line (offset 0x54): `54: e2800c01  add r0, r0, #256`.
        assert_eq!(
            decode(0xE280_0C01),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Add,
                set_flags: false,
                rn: reg(0),
                rd: reg(0),
                operand: Operand2::Immediate(0x100),
            }
        );
    }

    #[test]
    fn mov_r0_rotated_immediate_0xff000000() {
        // Rotated immediate: rot=4, imm8=0xFF, value 0xFF ROR 8 = 0xFF00_0000.
        // llvm-objdump line (offset 0x58): `58: e3a004ff  mov r0, #-16777216`.
        assert_eq!(
            decode(0xE3A0_04FF),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Mov,
                set_flags: false,
                rn: reg(0),
                rd: reg(0),
                operand: Operand2::Immediate(0xFF00_0000),
            }
        );
    }

    #[test]
    fn addeq_r0_r1_immediate_one_has_eq_condition() {
        // Same ADD as offset 0x10, with the condition field 0000 (EQ).
        // llvm-objdump line (offset 0x5c): `5c: 02810001  addeq r0, r1, #1`.
        assert_eq!(
            decode(0x0281_0001),
            Insn::DataProcessing {
                cond: Cond::Eq,
                op: DpOp::Add,
                set_flags: false,
                rn: reg(1),
                rd: reg(0),
                operand: Operand2::Immediate(1),
            }
        );
    }

    #[test]
    fn movs_r0_immediate_zero_sets_flags() {
        // Known encoding: MOVS Rd, #imm with S=1.
        // llvm-objdump line (offset 0x60): `60: e3b00000  movs r0, #0`.
        assert_eq!(
            decode(0xE3B0_0000),
            Insn::DataProcessing {
                cond: Cond::Al,
                op: DpOp::Mov,
                set_flags: true,
                rn: reg(0),
                rd: reg(0),
                operand: Operand2::Immediate(0),
            }
        );
    }

    #[test]
    fn ldr_r0_from_r1_is_not_data_processing() {
        // Single data transfer (bits 27 to 26 = 01), not in this slice.
        // llvm-objdump line (offset 0x68): `68: e5910000  ldr r0, [r1]`.
        assert_eq!(decode(0xE591_0000), Insn::Unhandled { raw: 0xE591_0000 });
    }

    #[test]
    fn bx_lr_is_not_data_processing() {
        // BX is in the TST/TEQ/CMP/CMN space with S=0, which is the miscellaneous group.
        // llvm-objdump line (offset 0x6c): `6c: e12fff1e  bx lr`.
        assert_eq!(decode(0xE12F_FF1E), Insn::Unhandled { raw: 0xE12F_FF1E });
    }
}
