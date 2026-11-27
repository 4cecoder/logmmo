//! Thumb (16-bit ARM7TDMI) instruction decoder for the static recompiler. Pure logic: it reads
//! halfwords the caller supplies and never touches a ROM.
//!
//! Decodes every ARM7TDMI Thumb format: the ALU, move, branch and call formats (1-5, 16, 18,
//! 19), SWI (17), the load/store formats (6-10), and the SP-relative, stack and multiple-transfer
//! formats (11-15). Branch offsets are byte offsets from `address + 4`, which is the Thumb PC value;
//! [`branch_target`] applies that rule.
//! `docs/recomp.md`). Branch offsets are byte offsets from `address + 4`, which is the Thumb PC
//! value; [`branch_target`] applies that rule.

/// A low register, r0 to r7. Valid by construction: only [`LoReg::from_bits`] builds one, and it
/// keeps the low three bits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LoReg(u8);

impl LoReg {
    /// Reads a three-bit register field.
    pub fn from_bits(bits: u16) -> Self {
        // Keep the low three bits; the value is always 0..=7 so the cast cannot truncate.
        Self((bits & 0b111) as u8)
    }

    /// The register number, 0 to 7.
    pub fn index(self) -> u8 {
        self.0
    }
}

/// A high-or-low register, r0 to r15, from a Format 5 operand (H bit plus three-bit field).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Reg(u8);

impl Reg {
    /// The register number, 0 to 15.
    pub fn index(self) -> u8 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShiftOp {
    Lsl,
    Lsr,
    Asr,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddSubOperand {
    Register(LoReg),
    Immediate(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Imm8Op {
    Mov,
    Cmp,
    Add,
    Sub,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AluOp {
    And,
    Eor,
    Lsl,
    Lsr,
    Asr,
    Adc,
    Sbc,
    Ror,
    Tst,
    Neg,
    Cmp,
    Cmn,
    Orr,
    Mul,
    Bic,
    Mvn,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HiOp {
    Add,
    Cmp,
    Mov,
}

/// Format 8 opcode, selected by the H and S bits: `STRH`, `LDRH`, `LDSB` or `LDSH`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignExtOp {
    Strh,
    Ldrh,
    Ldsb,
    Ldsh,
}

/// One decoded Thumb instruction.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Insn {
    /// Format 1: `LSL/LSR/ASR Rd, Rs, #imm5`.
    Shift {
        op: ShiftOp,
        rd: LoReg,
        rs: LoReg,
        imm5: u8,
    },
    /// Format 2: `ADD/SUB Rd, Rs, Rn` or `ADD/SUB Rd, Rs, #imm3`.
    AddSub {
        subtract: bool,
        rd: LoReg,
        rs: LoReg,
        operand: AddSubOperand,
    },
    /// Format 3: `MOV/CMP/ADD/SUB Rd, #imm8`.
    Imm8 { op: Imm8Op, rd: LoReg, imm8: u8 },
    /// Format 4: register ALU operation, `Rd op= Rs` (or a flag-only compare).
    Alu { op: AluOp, rd: LoReg, rs: LoReg },
    /// Format 5: high-register `ADD/CMP/MOV`.
    HiReg { op: HiOp, rd: Reg, rs: Reg },
    /// Format 5: `BX Rs`.
    Bx { rs: Reg },
    /// Format 16: `B<cond> label`. `cond` is 0 to 13 (EQ to LE). Offset is in bytes.
    CondBranch { cond: u8, offset: i32 },
    /// Format 18: `B label`. Offset is in bytes.
    Branch { offset: i32 },
    /// Format 19: `BL label`, a two-halfword instruction. Offset is in bytes.
    BranchLink { offset: i32 },
    /// Format 17: `SWI comment8`, a software interrupt (BIOS call). `comment` is the 8-bit number.
    Swi { comment: u8 },
    /// Format 6: `LDR Rd, [PC, #offset]`. Offset is in bytes (imm8 * 4) from the word-aligned PC.
    PcLoad { rd: LoReg, offset: u16 },
    /// Format 7: `LDR/LDRB/STR/STRB Rd, [Rb, Ro]`. `load` is L, `byte` is B.
    RegLoadStore {
        load: bool,
        byte: bool,
        ro: LoReg,
        rb: LoReg,
        rd: LoReg,
    },
    /// Format 8: `STRH/LDRH/LDSB/LDSH Rd, [Rb, Ro]`.
    SignExtLoadStore {
        op: SignExtOp,
        ro: LoReg,
        rb: LoReg,
        rd: LoReg,
    },
    /// Format 9: `LDR/LDRB/STR/STRB Rd, [Rb, #offset]`. Offset is in bytes: imm5 * 4 for a word,
    /// imm5 for a byte. `load` is L, `byte` is B.
    ImmLoadStore {
        load: bool,
        byte: bool,
        offset: u8,
        rb: LoReg,
        rd: LoReg,
    },
    /// Format 10: `LDRH/STRH Rd, [Rb, #offset]`. Offset is in bytes (imm5 * 2). `load` is L.
    HalfLoadStore {
        load: bool,
        offset: u8,
        rb: LoReg,
        rd: LoReg,
    },
    /// Format 11: `LDR/STR Rd, [SP, #imm8 << 2]`. `offset` is the byte offset.
    SpLoadStore { load: bool, rd: LoReg, offset: u16 },
    /// Format 12: `ADD Rd, PC, #imm8 << 2` when `from_sp` is false, `ADD Rd, SP, #imm8 << 2` when
    /// true. `offset` is the byte offset.
    LoadAddress {
        from_sp: bool,
        rd: LoReg,
        offset: u16,
    },
    /// Format 13: `ADD SP, #imm7 << 2` or `SUB SP, #imm7 << 2`, as a signed byte offset.
    AdjustSp { offset: i32 },
    /// Format 14: `PUSH {rlist}`, with LR added when `lr` is set. `rlist` is the r0 to r7 bitmask.
    Push { lr: bool, rlist: u8 },
    /// Format 14: `POP {rlist}`, with PC added when `pc` is set. `rlist` is the r0 to r7 bitmask.
    Pop { pc: bool, rlist: u8 },
    /// Format 15: `LDMIA Rb!, {rlist}` when `load` is set, `STMIA Rb!, {rlist}` otherwise.
    MultipleLoadStore { load: bool, rb: LoReg, rlist: u8 },
    /// A halfword this slice does not decode yet. The raw value is kept so the lifter can report it.
    Unhandled { raw: u16 },
}

/// Sign-extends the low `bits` bits of `value`.
fn sign_extend(value: u32, bits: u32) -> i32 {
    let shift = 32 - bits;
    ((value << shift) as i32) >> shift
}

/// Decodes the instruction at the start of `code`. Returns the instruction and how many halfwords
/// it used (1, or 2 for `BL`). Returns `None` if `code` is empty.
pub fn decode(code: &[u16]) -> Option<(Insn, usize)> {
    let hw = *code.first()?;
    let insn = match hw {
        // Format 2 has its own prefix (00011) and must be checked before format 1.
        _ if hw >> 11 == 0b00011 => {
            let subtract = (hw >> 9) & 1 == 1;
            let immediate = (hw >> 10) & 1 == 1;
            let field = (hw >> 6) & 0b111;
            let operand = if immediate {
                AddSubOperand::Immediate(field as u8)
            } else {
                AddSubOperand::Register(LoReg::from_bits(field))
            };
            Insn::AddSub {
                subtract,
                rd: LoReg::from_bits(hw),
                rs: LoReg::from_bits(hw >> 3),
                operand,
            }
        }
        _ if hw >> 13 == 0b000 => {
            let op = match (hw >> 11) & 0b11 {
                0b00 => ShiftOp::Lsl,
                0b01 => ShiftOp::Lsr,
                _ => ShiftOp::Asr,
            };
            Insn::Shift {
                op,
                rd: LoReg::from_bits(hw),
                rs: LoReg::from_bits(hw >> 3),
                imm5: ((hw >> 6) & 0b1_1111) as u8,
            }
        }
        _ if hw >> 13 == 0b001 => {
            let op = match (hw >> 11) & 0b11 {
                0b00 => Imm8Op::Mov,
                0b01 => Imm8Op::Cmp,
                0b10 => Imm8Op::Add,
                _ => Imm8Op::Sub,
            };
            Insn::Imm8 {
                op,
                rd: LoReg::from_bits(hw >> 8),
                imm8: (hw & 0xFF) as u8,
            }
        }
        _ if hw >> 10 == 0b010000 => {
            let op = match (hw >> 6) & 0b1111 {
                0b0000 => AluOp::And,
                0b0001 => AluOp::Eor,
                0b0010 => AluOp::Lsl,
                0b0011 => AluOp::Lsr,
                0b0100 => AluOp::Asr,
                0b0101 => AluOp::Adc,
                0b0110 => AluOp::Sbc,
                0b0111 => AluOp::Ror,
                0b1000 => AluOp::Tst,
                0b1001 => AluOp::Neg,
                0b1010 => AluOp::Cmp,
                0b1011 => AluOp::Cmn,
                0b1100 => AluOp::Orr,
                0b1101 => AluOp::Mul,
                0b1110 => AluOp::Bic,
                _ => AluOp::Mvn,
            };
            Insn::Alu {
                op,
                rd: LoReg::from_bits(hw),
                rs: LoReg::from_bits(hw >> 3),
            }
        }
        _ if hw >> 10 == 0b010001 => {
            let h1 = (hw >> 7) & 1;
            let h2 = (hw >> 6) & 1;
            let rs = Reg(((h2 << 3) | ((hw >> 3) & 0b111)) as u8);
            let rd = Reg(((h1 << 3) | (hw & 0b111)) as u8);
            match (hw >> 8) & 0b11 {
                0b00 => Insn::HiReg {
                    op: HiOp::Add,
                    rd,
                    rs,
                },
                0b01 => Insn::HiReg {
                    op: HiOp::Cmp,
                    rd,
                    rs,
                },
                0b10 => Insn::HiReg {
                    op: HiOp::Mov,
                    rd,
                    rs,
                },
                _ => {
                    if h1 == 0 {
                        Insn::Bx { rs }
                    } else {
                        Insn::Unhandled { raw: hw }
                    }
                }
            }
        }
        // Format 17: 1101 1111 comment8. The cond field 0b1111 is SWI, not a conditional branch.
        _ if hw >> 8 == 0b1101_1111 => Insn::Swi {
            comment: (hw & 0xFF) as u8,
        },
        _ if hw >> 12 == 0b1101 && ((hw >> 8) & 0b1111) < 0b1110 => Insn::CondBranch {
            cond: ((hw >> 8) & 0b1111) as u8,
            offset: sign_extend(u32::from(hw & 0xFF), 8) << 1,
        },
        // Format 11: `1001 L Rd imm8`, SP-relative word load or store.
        _ if hw >> 12 == 0b1001 => Insn::SpLoadStore {
            load: (hw >> 11) & 1 == 1,
            rd: LoReg::from_bits(hw >> 8),
            offset: (hw & 0xFF) << 2,
        },
        // Format 12: `1010 SP Rd imm8`, load address from PC (SP=0) or SP (SP=1).
        _ if hw >> 12 == 0b1010 => Insn::LoadAddress {
            from_sp: (hw >> 11) & 1 == 1,
            rd: LoReg::from_bits(hw >> 8),
            offset: (hw & 0xFF) << 2,
        },
        // Format 13: `1011 0000 S imm7`, ADD or SUB on SP. Format 13 has bits 10-9 clear, so it
        // cannot overlap format 14, which needs bits 10-9 to be `10`.
        _ if hw >> 8 == 0b1011_0000 => {
            let magnitude = i32::from(hw & 0x7F) << 2;
            let offset = if (hw >> 7) & 1 == 1 {
                -magnitude
            } else {
                magnitude
            };
            Insn::AdjustSp { offset }
        }
        // Format 14: `1011 L 10 R rlist`. L=0 is PUSH (R adds LR), L=1 is POP (R adds PC). An empty
        // list with no R bit (`hw & 0x1FF == 0`) is not settled, so it falls through to Unhandled.
        _ if hw >> 12 == 0b1011 && (hw >> 9) & 0b11 == 0b10 && hw & 0x1FF != 0 => {
            let rlist = (hw & 0xFF) as u8;
            let extra = (hw >> 8) & 1 == 1;
            if (hw >> 11) & 1 == 0 {
                Insn::Push { lr: extra, rlist }
            } else {
                Insn::Pop { pc: extra, rlist }
            }
        }
        // Format 15: `1100 L Rb rlist`, LDMIA or STMIA with writeback. An empty list is not settled,
        // so it falls through to Unhandled.
        _ if hw >> 12 == 0b1100 && hw & 0xFF != 0 => Insn::MultipleLoadStore {
            load: (hw >> 11) & 1 == 1,
            rb: LoReg::from_bits(hw >> 8),
            rlist: (hw & 0xFF) as u8,
        },
        _ if hw >> 11 == 0b11100 => Insn::Branch {
            offset: sign_extend(u32::from(hw & 0x7FF), 11) << 1,
        },
        _ if hw >> 11 == 0b11110 => {
            let next = match code.get(1) {
                Some(next) if next >> 11 == 0b11111 => *next,
                _ => return Some((Insn::Unhandled { raw: hw }, 1)),
            };
            let high = u32::from(hw & 0x7FF);
            let low = u32::from(next & 0x7FF);
            return Some((
                Insn::BranchLink {
                    offset: sign_extend((high << 11) | low, 22) << 1,
                },
                2,
            ));
        }
        // Format 6: 01001 Rd word8. The address is PC (word-aligned) plus imm8 * 4.
        _ if hw >> 11 == 0b01001 => Insn::PcLoad {
            rd: LoReg::from_bits(hw >> 8),
            offset: (hw & 0xFF) << 2,
        },
        // Format 7: 0101 L B 0 Ro Rb Rd. Bit 9 is 0 here; format 8 has it set.
        _ if hw >> 12 == 0b0101 && (hw >> 9) & 1 == 0 => Insn::RegLoadStore {
            load: (hw >> 11) & 1 == 1,
            byte: (hw >> 10) & 1 == 1,
            ro: LoReg::from_bits(hw >> 6),
            rb: LoReg::from_bits(hw >> 3),
            rd: LoReg::from_bits(hw),
        },
        // Format 8: 0101 H S 1 Ro Rb Rd. The two bits (H, S) read as 0..=3 select the opcode.
        _ if hw >> 12 == 0b0101 => {
            let op = match (hw >> 10) & 0b11 {
                0b00 => SignExtOp::Strh,
                0b01 => SignExtOp::Ldsb,
                0b10 => SignExtOp::Ldrh,
                _ => SignExtOp::Ldsh,
            };
            Insn::SignExtLoadStore {
                op,
                ro: LoReg::from_bits(hw >> 6),
                rb: LoReg::from_bits(hw >> 3),
                rd: LoReg::from_bits(hw),
            }
        }
        // Format 9: 011 B L imm5 Rb Rd. The 5-bit immediate is scaled by 4 for a word, 1 for a byte.
        _ if hw >> 13 == 0b011 => {
            let byte = (hw >> 12) & 1 == 1;
            let imm5 = ((hw >> 6) & 0b1_1111) as u8;
            Insn::ImmLoadStore {
                load: (hw >> 11) & 1 == 1,
                byte,
                offset: if byte { imm5 } else { imm5 << 2 },
                rb: LoReg::from_bits(hw >> 3),
                rd: LoReg::from_bits(hw),
            }
        }
        // Format 10: 1000 L imm5 Rb Rd. The 5-bit immediate is scaled by 2 for a halfword.
        _ if hw >> 12 == 0b1000 => {
            let imm5 = ((hw >> 6) & 0b1_1111) as u8;
            Insn::HalfLoadStore {
                load: (hw >> 11) & 1 == 1,
                offset: imm5 << 1,
                rb: LoReg::from_bits(hw >> 3),
                rd: LoReg::from_bits(hw),
            }
        }
        _ => Insn::Unhandled { raw: hw },
    };
    Some((insn, 1))
}

/// The branch target for a branch at `address`: the Thumb PC is `address + 4`, plus `offset`.
pub fn branch_target(address: u32, offset: i32) -> u32 {
    address.wrapping_add(4).wrapping_add_signed(offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(hw: u16) -> Insn {
        decode(&[hw])
            .map(|(insn, _)| insn)
            .unwrap_or(Insn::Unhandled { raw: hw })
    }

    #[test]
    fn mov_r0_immediate_one_is_format_3() {
        // ARM7TDMI format 3: 001 op=00 Rd=000 imm8=0x01 encodes MOV r0, #1.
        assert_eq!(
            one(0x2001),
            Insn::Imm8 {
                op: Imm8Op::Mov,
                rd: LoReg::from_bits(0),
                imm8: 1
            }
        );
    }

    #[test]
    fn add_r1_r2_immediate_3_is_format_2() {
        // ARM7TDMI format 2: 00011 I=1 op=0 imm3=3 Rs=r2 Rd=r1 encodes ADD r1, r2, #3.
        assert_eq!(
            one(0x1CD1),
            Insn::AddSub {
                subtract: false,
                rd: LoReg::from_bits(1),
                rs: LoReg::from_bits(2),
                operand: AddSubOperand::Immediate(3),
            }
        );
    }

    #[test]
    fn lsl_r0_r1_by_4_is_format_1() {
        // Format 1: 000 op=00 imm5=4 Rs=r1 Rd=r0 encodes LSL r0, r1, #4.
        assert_eq!(
            one(0x0108),
            Insn::Shift {
                op: ShiftOp::Lsl,
                rd: LoReg::from_bits(0),
                rs: LoReg::from_bits(1),
                imm5: 4,
            }
        );
    }

    #[test]
    fn bx_lr_is_format_5() {
        // The standard return sequence: BX lr is 0x4770 (Rs = r14).
        assert_eq!(one(0x4770), Insn::Bx { rs: Reg(14) });
    }

    #[test]
    fn beq_zero_offset_is_format_16_with_cond_zero() {
        // Format 16: 1101 cond=0000 soff8=0 encodes BEQ with a zero branch offset.
        assert_eq!(one(0xD000), Insn::CondBranch { cond: 0, offset: 0 });
    }

    #[test]
    fn b_to_self_is_a_negative_offset_of_minus_four() {
        // 0xE7FE is the classic "b ." loop: offset11 = -2, so the byte offset is -4 from address+4.
        assert_eq!(one(0xE7FE), Insn::Branch { offset: -4 });
        assert_eq!(branch_target(0x0800_0100, -4), 0x0800_0100);
    }

    #[test]
    fn bl_with_zero_offset_uses_two_halfwords() {
        // BL is 0xF000 then 0xF800 (both halves with zero offset): the call is pc-relative to +4.
        assert_eq!(
            decode(&[0xF000, 0xF800]),
            Some((Insn::BranchLink { offset: 0 }, 2))
        );
        assert_eq!(branch_target(0x0800_0000, 0), 0x0800_0004);
    }

    #[test]
    fn a_bl_first_half_without_its_second_half_is_unhandled() {
        assert_eq!(
            decode(&[0xF000, 0x0000]),
            Some((Insn::Unhandled { raw: 0xF000 }, 1))
        );
    }

    #[test]
    fn empty_input_decodes_to_nothing() {
        assert_eq!(decode(&[]), None);
    }

    // Evidence for every halfword below: each was written to the scratchpad directory
    // /tmp/claude-1001/-home-fource-bytecats/8c63c311-cb7c-4e2d-9a7a-7b28feec4272/scratchpad/thumb-stack-multi
    // as a little-endian binary, wrapped with `objcopy -I binary -O elf32-little`, and disassembled
    // with `/usr/lib/llvm/20/bin/llvm-objdump --triple=thumbv4t -d`. The llvm-objdump line is cited
    // in each test. The field layout comes from the ARM7TDMI formats 11 to 15 in the GBA manual.

    /// Renders a register list the way llvm-objdump does: `{r4, r5, lr}`.
    fn render_list(rlist: u8, extra: Option<&str>) -> String {
        let mut regs: Vec<String> = (0..8u8)
            .filter(|i| rlist & (1 << i) != 0)
            .map(|i| format!("r{i}"))
            .collect();
        if let Some(name) = extra {
            regs.push(name.to_string());
        }
        format!("{{{}}}", regs.join(", "))
    }

    /// Re-encodes a PUSH halfword (format 14, L=0) from its decoded fields.
    fn encode_push(lr: bool, rlist: u8) -> u16 {
        0xB400 | (u16::from(lr) << 8) | u16::from(rlist)
    }

    /// Re-encodes a POP halfword (format 14, L=1) from its decoded fields.
    fn encode_pop(pc: bool, rlist: u8) -> u16 {
        0xBC00 | (u16::from(pc) << 8) | u16::from(rlist)
    }

    // Format 11: SP-relative LDR/STR, `1001 L Rd imm8`, offset is imm8 << 2.

    #[test]
    fn swi_decodes_to_its_eight_bit_comment() {
        // Format 17 (ARM7TDMI Technical Manual, SWI): 1101 1111 comment8. The comment is the
        // number n of `SWI n`. Evidence (scratchpad /tmp/claude-1001/-home-fource-bytecats/
        // 8c63c311-cb7c-4e2d-9a7a-7b28feec4272/scratchpad/thumb-swi/cases.dis, llvm-objdump
        // --triple=thumbv4t): `0: df05 svc #0x5`, `2: df00 svc #0x0`, `4: dfff svc #0xff`.
        assert_eq!(one(0xDF05), Insn::Swi { comment: 5 });
        assert_eq!(one(0xDF00), Insn::Swi { comment: 0 });
        assert_eq!(one(0xDFFF), Insn::Swi { comment: 0xFF });
    }

    #[test]
    fn ldr_r0_from_sp_offset_zero_is_format_11() {
        // Format 11 with L=1, Rd=0, imm8=0. llvm-objdump line: `0: 9800  ldr r0, [sp]`.
        assert_eq!(
            one(0x9800),
            Insn::SpLoadStore {
                load: true,
                rd: LoReg::from_bits(0),
                offset: 0
            }
        );
    }

    #[test]
    fn str_r1_to_sp_offset_four_is_format_11() {
        // Format 11 with L=0, Rd=1, imm8=1 (offset 1 << 2 = 4).
        // llvm-objdump line: `2: 9101  str r1, [sp, #0x4]`.
        assert_eq!(
            one(0x9101),
            Insn::SpLoadStore {
                load: false,
                rd: LoReg::from_bits(1),
                offset: 4
            }
        );
    }

    #[test]
    fn ldr_r3_from_sp_max_offset_is_format_11() {
        // Format 11 with L=1, Rd=3, imm8=0xFF (offset 0xFF << 2 = 1020, the largest reach).
        // llvm-objdump line: `4: 9bff  ldr r3, [sp, #0x3fc]`.
        assert_eq!(
            one(0x9BFF),
            Insn::SpLoadStore {
                load: true,
                rd: LoReg::from_bits(3),
                offset: 1020
            }
        );
    }

    // Format 12: load address, `1010 SP Rd imm8`. SP=0 reads PC, SP=1 reads SP. Offset is imm8 << 2.

    #[test]
    fn adr_r2_from_pc_offset_eight_is_format_12() {
        // Format 12 with SP=0, Rd=2, imm8=2 (offset 8). llvm-objdump line: `0: a202  adr r2, #8`.
        assert_eq!(
            one(0xA202),
            Insn::LoadAddress {
                from_sp: false,
                rd: LoReg::from_bits(2),
                offset: 8
            }
        );
    }

    #[test]
    fn add_r2_sp_offset_eight_is_format_12() {
        // Format 12 with SP=1, Rd=2, imm8=2 (offset 8). llvm-objdump line: `2: aa02  add r2, sp, #0x8`.
        assert_eq!(
            one(0xAA02),
            Insn::LoadAddress {
                from_sp: true,
                rd: LoReg::from_bits(2),
                offset: 8
            }
        );
    }

    // Format 13: `1011 0000 S imm7`. S=0 is ADD SP, S=1 is SUB SP. Offset is imm7 << 2.

    #[test]
    fn add_sp_eight_is_format_13() {
        // Format 13 with S=0, imm7=2 (offset 8). llvm-objdump line: `0: b002  add sp, #0x8`.
        assert_eq!(one(0xB002), Insn::AdjustSp { offset: 8 });
    }

    #[test]
    fn sub_sp_eight_is_format_13_with_negative_offset() {
        // Format 13 with S=1, imm7=2. llvm-objdump line: `2: b082  sub sp, #0x8`.
        assert_eq!(one(0xB082), Insn::AdjustSp { offset: -8 });
    }

    #[test]
    fn add_sp_max_offset_is_format_13() {
        // Format 13 with S=0, imm7=0x7F (offset 0x7F << 2 = 508). llvm-objdump line:
        // `4: b07f  add sp, #0x1fc`.
        assert_eq!(one(0xB07F), Insn::AdjustSp { offset: 508 });
    }

    // Format 14: PUSH/POP, `1011 L 10 R rlist`. L=0 is PUSH (R adds LR), L=1 is POP (R adds PC).

    #[test]
    fn push_r4_r5_lr_is_format_14_with_lr_and_list() {
        // Format 14 with L=0, R=1, rlist=0x30 (r4, r5). llvm-objdump line:
        // `0: b530  push {r4, r5, lr}`.
        assert_eq!(
            one(0xB530),
            Insn::Push {
                lr: true,
                rlist: 0x30
            }
        );
    }

    #[test]
    fn push_lr_alone_is_format_14_with_empty_list() {
        // Format 14 with L=0, R=1, rlist=0. llvm-objdump line: `2: b500  push {lr}`.
        assert_eq!(one(0xB500), Insn::Push { lr: true, rlist: 0 });
    }

    #[test]
    fn push_all_low_registers_is_format_14_without_lr() {
        // Format 14 with L=0, R=0, rlist=0xFF (r0 to r7). llvm-objdump line:
        // `8: b4ff  push {r0, r1, r2, r3, r4, r5, r6, r7}`.
        assert_eq!(
            one(0xB4FF),
            Insn::Push {
                lr: false,
                rlist: 0xFF
            }
        );
    }

    #[test]
    fn pop_r4_r5_pc_is_format_14_with_pc_and_list() {
        // Format 14 with L=1, R=1, rlist=0x30 (r4, r5). llvm-objdump line:
        // `4: bd30  pop {r4, r5, pc}`.
        assert_eq!(
            one(0xBD30),
            Insn::Pop {
                pc: true,
                rlist: 0x30
            }
        );
    }

    #[test]
    fn pop_pc_alone_is_format_14_with_empty_list() {
        // Format 14 with L=1, R=1, rlist=0. llvm-objdump line: `6: bd00  pop {pc}`.
        assert_eq!(one(0xBD00), Insn::Pop { pc: true, rlist: 0 });
    }

    #[test]
    fn push_and_pop_round_trip_against_llvm_objdump_text() {
        // Each row: halfword, then the llvm-objdump operand text for it (see the cited lines above).
        // Decode, re-encode the halfword from the decoded fields, and render the register list
        // back to llvm-objdump text. Both must match the original.
        let pushes: [(u16, &str); 3] = [
            (0xB530, "push {r4, r5, lr}"),
            (0xB500, "push {lr}"),
            (0xB4FF, "push {r0, r1, r2, r3, r4, r5, r6, r7}"),
        ];
        for (hw, text) in pushes {
            match one(hw) {
                Insn::Push { lr, rlist } => {
                    assert_eq!(encode_push(lr, rlist), hw, "re-encode of {hw:#06x}");
                    let extra = lr.then_some("lr");
                    assert_eq!(format!("push {}", render_list(rlist, extra)), text);
                }
                other => panic!("{hw:#06x} decoded as {other:?}, expected Push"),
            }
        }
        let pops: [(u16, &str); 2] = [(0xBD30, "pop {r4, r5, pc}"), (0xBD00, "pop {pc}")];
        for (hw, text) in pops {
            match one(hw) {
                Insn::Pop { pc, rlist } => {
                    assert_eq!(encode_pop(pc, rlist), hw, "re-encode of {hw:#06x}");
                    let extra = pc.then_some("pc");
                    assert_eq!(format!("pop {}", render_list(rlist, extra)), text);
                }
                other => panic!("{hw:#06x} decoded as {other:?}, expected Pop"),
            }
        }
    }

    // Format 15: LDMIA/STMIA, `1100 L Rb rlist`. Rb is a low register; the list is r0 to r7.

    #[test]
    fn stmia_r0_r1_r2_is_format_15() {
        // Format 15 with L=0, Rb=0, rlist=0x06 (r1, r2). llvm-objdump line:
        // `0: c006  stm r0!, {r1, r2}`.
        assert_eq!(
            one(0xC006),
            Insn::MultipleLoadStore {
                load: false,
                rb: LoReg::from_bits(0),
                rlist: 0x06
            }
        );
    }

    #[test]
    fn ldmia_r3_r0_r7_is_format_15() {
        // Format 15 with L=1, Rb=3, rlist=0x81 (r0, r7). llvm-objdump line:
        // `2: cb81  ldm r3!, {r0, r7}`.
        assert_eq!(
            one(0xCB81),
            Insn::MultipleLoadStore {
                load: true,
                rb: LoReg::from_bits(3),
                rlist: 0x81
            }
        );
    }

    // Empty register lists are not settled by a known encoding, so they stay Unhandled.
    // llvm-objdump (`--triple=thumbv4t -d`, scratchpad thumb-stack-multi/empty_lists.elf) prints
    // `<unknown>` for each of these halfwords:
    //   0: b400  <unknown>   (PUSH with R=0 and an empty list)
    //   2: bc00  <unknown>   (POP with R=0 and an empty list)
    //   4: c000  <unknown>   (STMIA r0! with an empty list)

    #[test]
    fn push_with_empty_list_and_no_lr_stays_unhandled() {
        assert_eq!(one(0xB400), Insn::Unhandled { raw: 0xB400 });
    }

    #[test]
    fn pop_with_empty_list_and_no_pc_stays_unhandled() {
        assert_eq!(one(0xBC00), Insn::Unhandled { raw: 0xBC00 });
    }

    #[test]
    fn stmia_with_empty_list_stays_unhandled() {
        assert_eq!(one(0xC000), Insn::Unhandled { raw: 0xC000 });
    }

    // Load/store test halfwords. Each source is the llvm-objdump line for that halfword, produced
    // by writing it little-endian to /tmp/claude-1001/-home-fource-bytecats/8c63c311-cb7c-4e2d-9a7a-7b28feec4272/scratchpad/thumb-load-store/hw_<HEX>.bin,
    // `objcopy -I binary -O elf32-little --rename-section .data=.text,alloc,load,readonly,code,contents`,
    // then `/usr/lib/llvm/20/bin/llvm-objdump --triple=thumbv4t -d`.

    #[test]
    fn ldr_from_pc_is_format_6() {
        // llvm-objdump (hw_4B02.bin): `0: 4b02  ldr r3, [pc, #0x8]`.
        assert_eq!(
            one(0x4B02),
            Insn::PcLoad {
                rd: LoReg::from_bits(3),
                offset: 8
            }
        );
        // llvm-objdump (hw_4800.bin): `0: 4800  ldr r0, [pc, #0x0]`.
        assert_eq!(
            one(0x4800),
            Insn::PcLoad {
                rd: LoReg::from_bits(0),
                offset: 0
            }
        );
    }

    #[test]
    fn register_offset_load_store_is_format_7() {
        // llvm-objdump (hw_5088.bin): `0: 5088  str r0, [r1, r2]`.
        assert_eq!(
            one(0x5088),
            Insn::RegLoadStore {
                load: false,
                byte: false,
                ro: LoReg::from_bits(2),
                rb: LoReg::from_bits(1),
                rd: LoReg::from_bits(0),
            }
        );
        // llvm-objdump (hw_5888.bin): `0: 5888  ldr r0, [r1, r2]`.
        assert_eq!(
            one(0x5888),
            Insn::RegLoadStore {
                load: true,
                byte: false,
                ro: LoReg::from_bits(2),
                rb: LoReg::from_bits(1),
                rd: LoReg::from_bits(0),
            }
        );
        // llvm-objdump (hw_5488.bin): `0: 5488  strb r0, [r1, r2]`.
        assert_eq!(
            one(0x5488),
            Insn::RegLoadStore {
                load: false,
                byte: true,
                ro: LoReg::from_bits(2),
                rb: LoReg::from_bits(1),
                rd: LoReg::from_bits(0),
            }
        );
        // llvm-objdump (hw_5C88.bin): `0: 5c88  ldrb r0, [r1, r2]`.
        assert_eq!(
            one(0x5C88),
            Insn::RegLoadStore {
                load: true,
                byte: true,
                ro: LoReg::from_bits(2),
                rb: LoReg::from_bits(1),
                rd: LoReg::from_bits(0),
            }
        );
    }

    #[test]
    fn sign_extended_and_halfword_register_load_store_is_format_8() {
        // llvm-objdump (hw_5288.bin): `0: 5288  strh r0, [r1, r2]`.
        assert_eq!(
            one(0x5288),
            Insn::SignExtLoadStore {
                op: SignExtOp::Strh,
                ro: LoReg::from_bits(2),
                rb: LoReg::from_bits(1),
                rd: LoReg::from_bits(0),
            }
        );
        // llvm-objdump (hw_5A88.bin): `0: 5a88  ldrh r0, [r1, r2]`.
        assert_eq!(
            one(0x5A88),
            Insn::SignExtLoadStore {
                op: SignExtOp::Ldrh,
                ro: LoReg::from_bits(2),
                rb: LoReg::from_bits(1),
                rd: LoReg::from_bits(0),
            }
        );
        // llvm-objdump (hw_5688.bin): `0: 5688  ldrsb r0, [r1, r2]`.
        assert_eq!(
            one(0x5688),
            Insn::SignExtLoadStore {
                op: SignExtOp::Ldsb,
                ro: LoReg::from_bits(2),
                rb: LoReg::from_bits(1),
                rd: LoReg::from_bits(0),
            }
        );
        // llvm-objdump (hw_5E88.bin): `0: 5e88  ldrsh r0, [r1, r2]`.
        assert_eq!(
            one(0x5E88),
            Insn::SignExtLoadStore {
                op: SignExtOp::Ldsh,
                ro: LoReg::from_bits(2),
                rb: LoReg::from_bits(1),
                rd: LoReg::from_bits(0),
            }
        );
    }

    #[test]
    fn immediate_offset_word_and_byte_load_store_is_format_9() {
        // llvm-objdump (hw_6000.bin): `0: 6000  str r0, [r0]`.
        assert_eq!(
            one(0x6000),
            Insn::ImmLoadStore {
                load: false,
                byte: false,
                offset: 0,
                rb: LoReg::from_bits(0),
                rd: LoReg::from_bits(0),
            }
        );
        // llvm-objdump (hw_6848.bin): `0: 6848  ldr r0, [r1, #0x4]`. imm5 = 1, so offset is 4.
        assert_eq!(
            one(0x6848),
            Insn::ImmLoadStore {
                load: true,
                byte: false,
                offset: 4,
                rb: LoReg::from_bits(1),
                rd: LoReg::from_bits(0),
            }
        );
        // llvm-objdump (hw_7048.bin): `0: 7048  strb r0, [r1, #0x1]`. imm5 = 1, so offset is 1.
        assert_eq!(
            one(0x7048),
            Insn::ImmLoadStore {
                load: false,
                byte: true,
                offset: 1,
                rb: LoReg::from_bits(1),
                rd: LoReg::from_bits(0),
            }
        );
    }

    #[test]
    fn immediate_offset_halfword_load_store_is_format_10() {
        // llvm-objdump (hw_8048.bin): `0: 8048  strh r0, [r1, #0x2]`. imm5 = 1, so offset is 2.
        assert_eq!(
            one(0x8048),
            Insn::HalfLoadStore {
                load: false,
                offset: 2,
                rb: LoReg::from_bits(1),
                rd: LoReg::from_bits(0),
            }
        );
        // llvm-objdump (hw_8848.bin): `0: 8848  ldrh r0, [r1, #0x2]`.
        assert_eq!(
            one(0x8848),
            Insn::HalfLoadStore {
                load: true,
                offset: 2,
                rb: LoReg::from_bits(1),
                rd: LoReg::from_bits(0),
            }
        );
    }
}
