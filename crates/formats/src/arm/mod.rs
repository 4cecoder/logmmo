//! ARM (32-bit ARM7TDMI) instruction decoder for the static recompiler. Pure logic: it reads words
//! the caller supplies and never touches a ROM.
//!
//! The decoder is split by instruction class. [`load_store`] (single and halfword/signed transfers),
//! [`data_processing`] (AND to MVN with the shifter operand), and [`block_branch`] (LDM/STM, B/BL,
//! BX, SWI) each decode their own forms and return `Unhandled` for the rest. [`decode`] tries them in
//! that order: the halfword transfers sit in the data-processing bit space, so load/store is tried
//! first.
//!
//! Evidence for each test word is an llvm-objdump line. To reproduce one, write the 4 bytes
//! little-endian to a file, wrap it with `objcopy -I binary -O elf32-little` (renaming `.data` to
//! `.text`), and disassemble with `llvm-objdump --triple=armv4t -d`.

pub mod block_branch;
pub mod data_processing;
pub mod load_store;

/// One decoded ARM instruction, from whichever class decoder accepted the word.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Insn {
    /// Single and halfword/signed load/store.
    LoadStore(load_store::Insn),
    /// Data-processing (AND to MVN).
    DataProcessing(data_processing::Insn),
    /// Block transfer, branch, BX, and SWI.
    BlockBranch(block_branch::Insn),
    /// A word no class decoder accepts yet (multiply, swap, PSR transfer, coprocessor, undefined).
    Unhandled { raw: u32 },
}

/// Decodes one ARM word. Never fails: a word no decoder accepts is [`Insn::Unhandled`].
pub fn decode(word: u32) -> Insn {
    match load_store::decode(word) {
        load_store::Insn::Unhandled { .. } => {}
        insn => return Insn::LoadStore(insn),
    }
    match data_processing::decode(word) {
        data_processing::Insn::Unhandled { .. } => {}
        insn => return Insn::DataProcessing(insn),
    }
    match block_branch::decode(word) {
        block_branch::Insn::Unhandled { .. } => {}
        insn => return Insn::BlockBranch(insn),
    }
    Insn::Unhandled { raw: word }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_single_transfer_word_goes_to_load_store() {
        // E5910004: LDR r0, [r1, #4].
        assert!(matches!(decode(0xE591_0004), Insn::LoadStore(_)));
    }

    #[test]
    fn an_add_immediate_goes_to_data_processing() {
        // E2810001: ADD r0, r1, #1.
        assert!(matches!(decode(0xE281_0001), Insn::DataProcessing(_)));
    }

    #[test]
    fn a_branch_goes_to_block_branch() {
        // EA000000: B to address + 8.
        assert!(matches!(decode(0xEA00_0000), Insn::BlockBranch(_)));
    }

    #[test]
    fn a_multiply_is_unhandled_by_every_class() {
        // E0000291: MUL, not in any slice yet.
        assert_eq!(decode(0xE000_0291), Insn::Unhandled { raw: 0xE000_0291 });
    }
}
