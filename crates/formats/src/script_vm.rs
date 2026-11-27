use crate::rng::GameRng;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Execution {
    pub program_counter: usize,
    pub stack: Vec<i32>,
    pub loop_counters: Vec<i32>,
    pub instructions: usize,
}

/// State accessors behind opcodes `0x02`, `0x03` and `0x15`-`0x1A`. A read may push values onto
/// `stack`; a write takes the value already popped by the opcode. Returning `false` makes the
/// opcode fail with `UnsupportedHostAccessor`.
pub trait ScriptHost {
    fn read_accessor(&mut self, index: u8, stack: &mut Vec<i32>) -> bool;
    fn write_accessor(&mut self, index: u8, value: i32) -> bool;
}

/// Outcome of one call to `step`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Step {
    Continue,
    End,
}

struct NoHost;

impl ScriptHost for NoHost {
    fn read_accessor(&mut self, _index: u8, _stack: &mut Vec<i32>) -> bool {
        false
    }

    fn write_accessor(&mut self, _index: u8, _value: i32) -> bool {
        false
    }
}

/// Plain game-state words and bytes behind the accessor indexes that need no object.
///
/// Addresses are the original's IWRAM globals (see `docs/re/script-vm.md`, Accessors).
/// Indexes 4-7 are read through the pointer stored at `0x03001030`; the block it
/// points to is runtime data, so `locals` is a stand-in for that block.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ScriptVariables {
    /// Indexes 0-3: words at `0x03001058 + 4 * index`.
    pub globals_3001058: [i32; 4],
    /// Indexes 4-7: words at `*(0x03001030) + 4 * (index - 4)`.
    pub locals: [i32; 4],
    /// Indexes 8-11: words at `0x03001020 + 4 * (index - 8)`.
    pub globals_3001020: [i32; 4],
    /// Index 16: word at `0x0300155C`. Writes clamp negative values to 0.
    pub global_300155c: i32,
    /// Index 17: byte at `0x03002BB0`. Writes keep the low byte.
    pub global_3002bb0: u8,
    /// Indexes 18-20: bytes at `0x0300197C + (index - 18)`. Read-only (no setter).
    pub globals_300197c: [u8; 3],
    /// Index 21: byte at `0x03001068`, the current character record index. Read-only.
    pub global_3001068: u8,
    /// Index 24: word at `0x03002A60`. Read-only (no setter).
    pub global_3002a60: i32,
}

impl ScriptHost for ScriptVariables {
    fn read_accessor(&mut self, index: u8, stack: &mut Vec<i32>) -> bool {
        let Some(value) = (match index {
            0..=3 => Some(self.globals_3001058[index as usize]),
            4..=7 => Some(self.locals[index as usize - 4]),
            8..=11 => Some(self.globals_3001020[index as usize - 8]),
            16 => Some(self.global_300155c),
            17 => Some(i32::from(self.global_3002bb0)),
            18..=20 => Some(i32::from(self.globals_300197c[index as usize - 18])),
            21 => Some(i32::from(self.global_3001068)),
            24 => Some(self.global_3002a60),
            _ => None,
        }) else {
            return false;
        };
        stack.push(value);
        true
    }

    fn write_accessor(&mut self, index: u8, value: i32) -> bool {
        match index {
            0..=3 => self.globals_3001058[index as usize] = value,
            4..=7 => self.locals[index as usize - 4] = value,
            8..=11 => self.globals_3001020[index as usize - 8] = value,
            16 => self.global_300155c = value.max(0),
            17 => self.global_3002bb0 = value as u8,
            _ => return false,
        }
        true
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CharacterScriptRecord {
    pub character_type: u8,
    pub rebuild_stats: bool,
    pub fields: [i16; 6],
    /// The record flag byte at record `+0x4F8`: bit 0 and bit 1 are the character flags.
    pub flags: u8,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct GameScriptHost {
    pub variables: ScriptVariables,
    pub rng: GameRng,
    pub script_flags: Vec<u8>,
    pub character_records: Vec<CharacterScriptRecord>,
    pub character_modes: Vec<u8>,
    pub character_stats_rebuild_pending: bool,
}

impl ScriptHost for GameScriptHost {
    fn read_accessor(&mut self, index: u8, stack: &mut Vec<i32>) -> bool {
        match index {
            12..=15 => {
                let Some(character) = self.current_character() else {
                    return false;
                };
                let value = match index {
                    12 => i32::from(character.fields[0]),
                    13 => i32::from(character.fields[1]),
                    14 => {
                        let Some(&mode) = self
                            .character_modes
                            .get(usize::from(character.character_type))
                        else {
                            return false;
                        };
                        if mode & 2 != 0 {
                            i32::from(character.fields[5] as u16)
                        } else if mode & 0x80 != 0 {
                            i32::from(character.fields[4] as u16)
                        } else {
                            i32::from(character.fields[2])
                        }
                    }
                    15 => i32::from(character.fields[3]),
                    _ => unreachable!(),
                };
                stack.push(value);
                true
            }
            25 => {
                let Some(bound) = stack.last_mut() else {
                    return false;
                };
                *bound = self.rng.next_range(*bound as u32) as i32;
                true
            }
            26 => {
                let Some(chance) = stack.last_mut() else {
                    return false;
                };
                let threshold = chance.wrapping_mul(167_773) >> 8;
                *chance = i32::from(self.rng.below(threshold as u32));
                true
            }
            27 | 28 => {
                let Some(flag) = stack.last_mut() else {
                    return false;
                };
                let Some((byte_index, mask)) = flag_location(*flag, self.script_flags.len()) else {
                    return false;
                };
                let is_set = self.script_flags[byte_index] & mask != 0;
                *flag = i32::from(if index == 27 { is_set } else { !is_set });
                true
            }
            29 | 30 => {
                let Some(flag) = stack.pop() else {
                    return false;
                };
                let Some((byte_index, mask)) = flag_location(flag, self.script_flags.len()) else {
                    return false;
                };
                if index == 29 {
                    self.script_flags[byte_index] |= mask;
                } else {
                    self.script_flags[byte_index] &= !mask;
                }
                true
            }
            _ => self.variables.read_accessor(index, stack),
        }
    }

    fn write_accessor(&mut self, index: u8, value: i32) -> bool {
        match index {
            12..=15 => {
                let character_index = usize::from(self.variables.global_3001068);
                let mode = (index == 14).then(|| {
                    self.character_records
                        .get(character_index)
                        .and_then(|character| {
                            self.character_modes
                                .get(usize::from(character.character_type))
                                .copied()
                        })
                });
                let mode = match mode {
                    Some(Some(mode)) => mode,
                    Some(None) => return false,
                    None => 0,
                };
                let Some(character) = self.character_records.get_mut(character_index) else {
                    return false;
                };
                match index {
                    12 => {
                        character.fields[0] = if value < 0 {
                            0
                        } else {
                            value.min(i32::from(character.fields[1])) as i16
                        };
                        self.character_stats_rebuild_pending |= character.rebuild_stats;
                    }
                    13 => {
                        character.fields[0] = value as i16;
                        character.fields[1] = value as i16;
                    }
                    14 => {
                        let value = value.max(0);
                        let value = value.min(i32::from(character.fields[3]));
                        let field = if mode & 2 != 0 {
                            5
                        } else if mode & 0x80 != 0 {
                            4
                        } else {
                            2
                        };
                        character.fields[field] = value as i16;
                    }
                    15 => {
                        character.fields[2] = value as i16;
                        character.fields[3] = value as i16;
                    }
                    _ => unreachable!(),
                }
                true
            }
            _ => self.variables.write_accessor(index, value),
        }
    }
}

impl GameScriptHost {
    fn current_character(&self) -> Option<&CharacterScriptRecord> {
        self.character_records
            .get(usize::from(self.variables.global_3001068))
    }

    pub fn take_character_stats_rebuild_request(&mut self) -> bool {
        std::mem::take(&mut self.character_stats_rebuild_pending)
    }
}

fn flag_location(flag: i32, flag_bytes: usize) -> Option<(usize, u8)> {
    let flag = usize::try_from(flag).ok()?;
    let byte_index = flag / 8;
    (byte_index < flag_bytes).then_some((byte_index, 1 << (flag % 8)))
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum VmError {
    ProgramCounterOutOfBounds(usize),
    MissingOperand {
        opcode: u8,
        program_counter: usize,
    },
    StackUnderflow {
        opcode: u8,
        program_counter: usize,
    },
    StackOverflow {
        maximum: usize,
    },
    DivisionByZero {
        opcode: u8,
        program_counter: usize,
    },
    UnsupportedOpcode {
        opcode: u8,
        program_counter: usize,
    },
    UnsupportedHostAccessor {
        index: u8,
        write: bool,
        program_counter: usize,
    },
    InvalidHostStackEffect {
        index: u8,
        expected: usize,
        actual: usize,
        program_counter: usize,
    },
    StepLimitExceeded {
        maximum: usize,
    },
    InvalidBranchTarget {
        program_counter: usize,
        target: usize,
    },
}

pub fn execute_pure(
    program: &[u8],
    maximum_steps: usize,
    maximum_stack: usize,
) -> Result<Execution, VmError> {
    execute(program, maximum_steps, maximum_stack, &mut NoHost)
}

pub fn execute_with_host(
    program: &[u8],
    maximum_steps: usize,
    maximum_stack: usize,
    host: &mut dyn ScriptHost,
) -> Result<Execution, VmError> {
    execute(program, maximum_steps, maximum_stack, host)
}

pub fn step(
    state: &mut Execution,
    program: &[u8],
    host: &mut dyn ScriptHost,
    maximum_stack: usize,
) -> Result<Step, VmError> {
    let opcode = *program
        .get(state.program_counter)
        .ok_or(VmError::ProgramCounterOutOfBounds(state.program_counter))?;
    let opcode_pc = state.program_counter;
    state.program_counter += 1;
    state.instructions += 1;

    match opcode {
        0x00 => {
            let value = read_byte(program, &mut state.program_counter, opcode)? as i32;
            push(&mut state.stack, value, maximum_stack)?;
        }
        0x01 => {
            let value = read_signed_varint(program, &mut state.program_counter, opcode)?;
            push(&mut state.stack, value, maximum_stack)?;
        }
        0x02 => {
            let index = read_byte(program, &mut state.program_counter, opcode)?;
            let supported = host.read_accessor(index, &mut state.stack);
            if !supported {
                return Err(VmError::UnsupportedHostAccessor {
                    index,
                    write: false,
                    program_counter: opcode_pc,
                });
            }
            if state.stack.len() > maximum_stack {
                return Err(VmError::StackOverflow {
                    maximum: maximum_stack,
                });
            }
        }
        0x03 => {
            let index = read_byte(program, &mut state.program_counter, opcode)?;
            let value = pop(&mut state.stack, opcode, opcode_pc)?;
            let written = host.write_accessor(index, value);
            if !written {
                return Err(VmError::UnsupportedHostAccessor {
                    index,
                    write: true,
                    program_counter: opcode_pc,
                });
            }
        }
        0x04 => binary_predicate(&mut state.stack, opcode, opcode_pc, |left, right| {
            left != 0 && right != 0
        })?,
        0x05 => binary_predicate(&mut state.stack, opcode, opcode_pc, |left, right| {
            left != 0 || right != 0
        })?,
        0x06 => {
            let value = top_mut(&mut state.stack, opcode, opcode_pc)?;
            *value = value.wrapping_neg();
        }
        0x07 => binary(&mut state.stack, opcode, opcode_pc, i32::wrapping_add)?,
        0x08 => binary(&mut state.stack, opcode, opcode_pc, i32::wrapping_sub)?,
        0x09 => binary(&mut state.stack, opcode, opcode_pc, i32::wrapping_mul)?,
        0x0a => binary_division(&mut state.stack, opcode, opcode_pc, false)?,
        0x0b => binary_predicate(&mut state.stack, opcode, opcode_pc, |left, right| {
            left == right
        })?,
        0x0c => binary_predicate(&mut state.stack, opcode, opcode_pc, |left, right| {
            left != right
        })?,
        0x0d => binary_predicate(&mut state.stack, opcode, opcode_pc, |left, right| {
            left > right
        })?,
        0x0e => binary_predicate(&mut state.stack, opcode, opcode_pc, |left, right| {
            left >= right
        })?,
        0x0f => binary_predicate(&mut state.stack, opcode, opcode_pc, |left, right| {
            left < right
        })?,
        0x10 => binary_predicate(&mut state.stack, opcode, opcode_pc, |left, right| {
            left <= right
        })?,
        0x11 => {
            return Ok(Step::End);
        }
        0x12 => {
            let offset = read_u16_be(program, &mut state.program_counter, opcode)? as usize;
            state.program_counter =
                checked_branch_target(program, state.program_counter - 2, offset)?;
        }
        0x13 => {
            let condition = pop(&mut state.stack, opcode, opcode_pc)?;
            let offset = read_u16_be(program, &mut state.program_counter, opcode)? as usize;
            if condition == 0 {
                state.program_counter =
                    checked_branch_target(program, state.program_counter - 2, offset)?;
            }
        }
        0x14 => {
            pop(&mut state.stack, opcode, opcode_pc)?;
        }
        0x15 => {
            let index = read_byte(program, &mut state.program_counter, opcode)?;
            let value = read_host_value(host, index, &mut state.stack, maximum_stack, opcode_pc)?;
            pop(&mut state.stack, opcode, opcode_pc)?;
            write_host_value(host, index, value.wrapping_add(1), opcode_pc)?;
        }
        0x16 => {
            let index = read_byte(program, &mut state.program_counter, opcode)?;
            let value = read_host_value(host, index, &mut state.stack, maximum_stack, opcode_pc)?
                .wrapping_add(1);
            *top_mut(&mut state.stack, opcode, opcode_pc)? = value;
            write_host_value(host, index, value, opcode_pc)?;
        }
        0x17 => {
            let index = read_byte(program, &mut state.program_counter, opcode)?;
            let value = read_host_value(host, index, &mut state.stack, maximum_stack, opcode_pc)?;
            write_host_value(host, index, value.wrapping_add(1), opcode_pc)?;
        }
        0x18 => {
            let index = read_byte(program, &mut state.program_counter, opcode)?;
            let value = read_host_value(host, index, &mut state.stack, maximum_stack, opcode_pc)?;
            pop(&mut state.stack, opcode, opcode_pc)?;
            write_host_value(host, index, value.wrapping_sub(1), opcode_pc)?;
        }
        0x19 => {
            let index = read_byte(program, &mut state.program_counter, opcode)?;
            let value = read_host_value(host, index, &mut state.stack, maximum_stack, opcode_pc)?
                .wrapping_sub(1);
            *top_mut(&mut state.stack, opcode, opcode_pc)? = value;
            write_host_value(host, index, value, opcode_pc)?;
        }
        0x1a => {
            let index = read_byte(program, &mut state.program_counter, opcode)?;
            let value = read_host_value(host, index, &mut state.stack, maximum_stack, opcode_pc)?;
            write_host_value(host, index, value.wrapping_sub(1), opcode_pc)?;
        }
        0x1b => {
            let count = pop(&mut state.stack, opcode, opcode_pc)?;
            if state.loop_counters.len() >= maximum_stack {
                return Err(VmError::StackOverflow {
                    maximum: maximum_stack,
                });
            }
            state.loop_counters.push(count);
        }
        0x1c => {
            let loop_counter = state
                .loop_counters
                .last_mut()
                .ok_or(VmError::StackUnderflow {
                    opcode,
                    program_counter: opcode_pc,
                })?;
            let offset_start = state.program_counter;
            let offset = read_u16_be(program, &mut state.program_counter, opcode)? as usize;
            if *loop_counter == 1 {
                state.loop_counters.pop();
            } else {
                *loop_counter = loop_counter.wrapping_sub(1);
                state.program_counter =
                    offset_start
                        .checked_sub(offset)
                        .ok_or(VmError::InvalidBranchTarget {
                            program_counter: offset_start,
                            target: 0,
                        })?;
                if state.program_counter >= program.len() {
                    return Err(VmError::InvalidBranchTarget {
                        program_counter: offset_start,
                        target: state.program_counter,
                    });
                }
            }
        }
        0x1d => {
            let count = read_byte(program, &mut state.program_counter, opcode)? as usize;
            for _ in 0..count {
                let value = read_signed_varint(program, &mut state.program_counter, opcode)?;
                push(&mut state.stack, value, maximum_stack)?;
            }
        }
        0x1e => binary_division(&mut state.stack, opcode, opcode_pc, true)?,
        _ => {
            return Err(VmError::UnsupportedOpcode {
                opcode,
                program_counter: opcode_pc,
            });
        }
    }
    Ok(Step::Continue)
}

fn execute(
    program: &[u8],
    maximum_steps: usize,
    maximum_stack: usize,
    host: &mut dyn ScriptHost,
) -> Result<Execution, VmError> {
    let mut state = Execution::default();
    loop {
        if state.instructions >= maximum_steps {
            return Err(VmError::StepLimitExceeded {
                maximum: maximum_steps,
            });
        }
        if matches!(step(&mut state, program, host, maximum_stack)?, Step::End) {
            return Ok(state);
        }
    }
}

fn read_host_value(
    host: &mut dyn ScriptHost,
    index: u8,
    stack: &mut Vec<i32>,
    maximum_stack: usize,
    program_counter: usize,
) -> Result<i32, VmError> {
    let previous_length = stack.len();
    let supported = host.read_accessor(index, stack);
    if !supported {
        return Err(VmError::UnsupportedHostAccessor {
            index,
            write: false,
            program_counter,
        });
    }
    if stack.len() != previous_length + 1 {
        return Err(VmError::InvalidHostStackEffect {
            index,
            expected: previous_length + 1,
            actual: stack.len(),
            program_counter,
        });
    }
    if stack.len() > maximum_stack {
        return Err(VmError::StackOverflow {
            maximum: maximum_stack,
        });
    }
    stack
        .last()
        .copied()
        .ok_or(VmError::InvalidHostStackEffect {
            index,
            expected: previous_length + 1,
            actual: stack.len(),
            program_counter,
        })
}

fn write_host_value(
    host: &mut dyn ScriptHost,
    index: u8,
    value: i32,
    program_counter: usize,
) -> Result<(), VmError> {
    let written = host.write_accessor(index, value);
    if !written {
        return Err(VmError::UnsupportedHostAccessor {
            index,
            write: true,
            program_counter,
        });
    }
    Ok(())
}

fn read_byte(program: &[u8], program_counter: &mut usize, opcode: u8) -> Result<u8, VmError> {
    let value = *program
        .get(*program_counter)
        .ok_or(VmError::MissingOperand {
            opcode,
            program_counter: *program_counter,
        })?;
    *program_counter += 1;
    Ok(value)
}

fn read_u16_be(program: &[u8], program_counter: &mut usize, opcode: u8) -> Result<u16, VmError> {
    let high = read_byte(program, program_counter, opcode)?;
    let low = read_byte(program, program_counter, opcode)?;
    Ok(u16::from_be_bytes([high, low]))
}

fn read_signed_varint(
    program: &[u8],
    program_counter: &mut usize,
    opcode: u8,
) -> Result<i32, VmError> {
    let mut encoded = 0u32;
    loop {
        let byte = *program
            .get(*program_counter)
            .ok_or(VmError::MissingOperand {
                opcode,
                program_counter: *program_counter,
            })?;
        *program_counter += 1;
        encoded = encoded.wrapping_shl(7) | u32::from(byte & 0x7f);
        if byte & 0x80 == 0 {
            let magnitude = (encoded as i32) >> 1;
            return Ok(if encoded & 1 == 0 {
                magnitude
            } else {
                magnitude.wrapping_neg()
            });
        }
    }
}

fn push(stack: &mut Vec<i32>, value: i32, maximum_stack: usize) -> Result<(), VmError> {
    if stack.len() >= maximum_stack {
        return Err(VmError::StackOverflow {
            maximum: maximum_stack,
        });
    }
    stack.push(value);
    Ok(())
}

fn pop(stack: &mut Vec<i32>, opcode: u8, program_counter: usize) -> Result<i32, VmError> {
    stack.pop().ok_or(VmError::StackUnderflow {
        opcode,
        program_counter,
    })
}

fn top_mut(stack: &mut [i32], opcode: u8, program_counter: usize) -> Result<&mut i32, VmError> {
    stack.last_mut().ok_or(VmError::StackUnderflow {
        opcode,
        program_counter,
    })
}

fn binary(
    stack: &mut Vec<i32>,
    opcode: u8,
    program_counter: usize,
    operation: impl FnOnce(i32, i32) -> i32,
) -> Result<(), VmError> {
    let right = pop(stack, opcode, program_counter)?;
    let left = top_mut(stack, opcode, program_counter)?;
    *left = operation(*left, right);
    Ok(())
}

fn binary_predicate(
    stack: &mut Vec<i32>,
    opcode: u8,
    program_counter: usize,
    operation: impl FnOnce(i32, i32) -> bool,
) -> Result<(), VmError> {
    let right = pop(stack, opcode, program_counter)?;
    let left = top_mut(stack, opcode, program_counter)?;
    *left = i32::from(operation(*left, right));
    Ok(())
}

/// Divide (`0x0A`): `second / top`. The handler passes `r0 = top` to the ARM routine at
/// `0x08046E5C`, which divides `r1` (second) by `r0` (top); its normalisation shifts `r0`, the
/// divisor (`docs/re/shops.md`). Remainder (`0x1E`) calls the same routine with the same
/// registers and keeps `r1`, the remainder of the same division: `second % top`, with the
/// dividend's sign (the routine's tail at `0x08046F20` negates `r1` when the dividend was negative).
fn binary_division(
    stack: &mut Vec<i32>,
    opcode: u8,
    program_counter: usize,
    remainder: bool,
) -> Result<(), VmError> {
    let top = pop(stack, opcode, program_counter)?;
    let second = top_mut(stack, opcode, program_counter)?;
    let (dividend, divisor) = (*second, top);
    if divisor == 0 {
        return Err(VmError::DivisionByZero {
            opcode,
            program_counter,
        });
    }
    *second = if remainder {
        dividend.wrapping_rem(divisor)
    } else {
        dividend.wrapping_div(divisor)
    };
    Ok(())
}

fn checked_branch_target(program: &[u8], base: usize, offset: usize) -> Result<usize, VmError> {
    let target = base
        .checked_add(offset)
        .ok_or(VmError::InvalidBranchTarget {
            program_counter: base,
            target: usize::MAX,
        })?;
    if target >= program.len() {
        return Err(VmError::InvalidBranchTarget {
            program_counter: base,
            target,
        });
    }
    Ok(target)
}

/// Accessor index 39 (`0x27`, `0x08000936` -> `FUN_080096C4`): BG control register write.
pub const ACCESSOR_BG_CONTROL: u8 = 39;
/// Accessor index 49 (`0x31`, `0x0800201E` -> `FUN_0800FDFA` + `FUN_08015B68`): modal camera pan
/// to an actor's bounding-box centre.
pub const ACCESSOR_CAMERA_PAN_ACTOR: u8 = 49;
/// Accessor index 128 (`0x80`, `0x08000B1C`): saturating supply increment + pickup celebration.
pub const ACCESSOR_SUPPLY_ADD: u8 = 128;
/// Accessor index 139 (`0x8B`, `0x08002702` -> `FUN_08008AA0`): area trigger-list refresh with
/// re-entrancy flag (`0x03002A58`).
pub const ACCESSOR_REFRESH_AREA: u8 = 139;
/// Accessor index 161 (`0xA1`, `0x08002D3E`): read actor pixel X (`*(i32 *)(actor + 0x1A0) >> 8`).
pub const ACCESSOR_ACTOR_GET_X: u8 = 161;

/// Half the GBA screen width (240 / 2 = 120 = `0x78`), subtracted in `FUN_0800201E`.
pub const CAMERA_CENTER_OFFSET_X: i32 = 0x78;
/// Half the GBA screen height (160 / 2 = 80 = `0x50`), subtracted in `FUN_0800201E`.
pub const CAMERA_CENTER_OFFSET_Y: i32 = 0x50;
/// IWRAM address of the flag word set to `1` by accessor 139 (`0x08002702`) when `list+0xCC`
/// (`list[0x33]`, trigger walk in progress) is nonzero.
pub const ACCESSOR_139_REFRESH_FLAG_ADDR: u32 = 0x0300_2A58;

/// Actor footprint rectangle returned by `FUN_0800FDFA` (`x = +0x1A0 >> 8`, `y = +0x1A4 >> 8`,
/// `width = *(u8 *)(+0x19C)`, `height = *(u8 *)(+0x19D)`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActorFootprintRect {
    pub x: i32,
    pub y: i32,
    pub width: u8,
    pub height: u8,
}

impl ActorFootprintRect {
    /// Builds a footprint rect from 8.8 fixed-point actor coordinates (`+0x1A0`, `+0x1A4`) and
    /// byte dimensions (`+0x19C`, `+0x19D`), matching `FUN_0800FDFA`.
    #[must_use]
    pub const fn from_actor_fields(fixed_x: i32, fixed_y: i32, width: u8, height: u8) -> Self {
        Self {
            x: actor_fixed_to_pixel(fixed_x),
            y: actor_fixed_to_pixel(fixed_y),
            width,
            height,
        }
    }

    /// Computes the `(target_x, target_y)` camera scroll passed to `FUN_08015B68` by accessor 49
    /// (`0x0800201E`): `((x + (x + width)) >> 1) - 0x78`, `((y + (y + height)) >> 1) - 0x50`.
    #[must_use]
    pub const fn camera_pan_target(self) -> (i32, i32) {
        let x1 = self.x + (self.width as i32);
        let y1 = self.y + (self.height as i32);
        let center_x = (self.x + x1) >> 1;
        let center_y = (self.y + y1) >> 1;
        (
            center_x - CAMERA_CENTER_OFFSET_X,
            center_y - CAMERA_CENTER_OFFSET_Y,
        )
    }
}

/// Converts an actor's 8.8 fixed-point coordinate (`+0x1A0` for X, `+0x1A4` for Y) to whole
/// pixels (`FUN_08002D3E`, accessor 161, and `FUN_0800FDFA`).
#[must_use]
pub const fn actor_fixed_to_pixel(fixed_8_8: i32) -> i32 {
    fixed_8_8 >> 8
}

/// Computes the 16-bit `BG(layer)CNT` hardware register value written by accessor 39
/// (`0x08000936` -> `FUN_080096C4`): `(base_entry + value as i16) as u16`.
#[must_use]
pub const fn compute_bg_control_register(base_entry: i16, offset: i32) -> u16 {
    base_entry.wrapping_add(offset as i16) as u16
}

/// Saturating `+1` supply count update performed by accessor 128 (`0x08000B1C`, capped at `0xFF`).
#[must_use]
pub const fn saturating_add_supply(current: u8) -> u8 {
    current.saturating_add(1)
}

/// Returns whether accessor 139 (`0x08002702`) sets `*(u32 *)0x03002A58 = 1` before calling
/// `FUN_08008AA0(global + 0x0C, 0)` (true iff `list[0x33]` / `list + 0xCC` is nonzero).
#[must_use]
pub const fn accessor_139_sets_refresh_flag(trigger_walk_in_progress: bool) -> bool {
    trigger_walk_in_progress
}

#[cfg(test)]
mod tests {
    use super::*;

    const STEPS: usize = 1_000;
    const STACK: usize = 64;

    fn run(program: &[u8]) -> Result<Execution, VmError> {
        execute_pure(program, STEPS, STACK)
    }

    fn stack_after(program: &[u8]) -> Vec<i32> {
        let mut terminated = program.to_vec();
        terminated.push(0x11);
        run(&terminated).expect("script runs").stack
    }

    fn run_with_variables(
        program: &[u8],
        variables: &mut ScriptVariables,
    ) -> Result<Execution, VmError> {
        execute_with_host(program, STEPS, STACK, variables)
    }

    #[test]
    fn opcode_00_pushes_unsigned_byte() {
        assert_eq!(stack_after(&[0x00, 0xff, 0x11]), vec![255]);
    }

    #[test]
    fn opcode_01_pushes_signed_varint() {
        assert_eq!(
            stack_after(&[0x01, 0x84, 0x58, 0x01, 0x0b, 0x11]),
            vec![300, -5]
        );
    }

    #[test]
    fn opcode_01_five_byte_varint_shifts_magnitude_arithmetically() {
        let execution = run(&[0x01, 0x88, 0x80, 0x80, 0x80, 0x00, 0x11]).expect("script runs");
        assert_eq!(execution.stack, vec![-1_073_741_824]);
        assert_eq!(execution.program_counter, 7);
    }

    #[test]
    fn opcode_01_overlong_varint_wraps_to_32_bits() {
        let execution =
            run(&[0x01, 0x81, 0x80, 0x80, 0x80, 0x80, 0x00, 0x11]).expect("script runs");
        assert_eq!(execution.stack, vec![0]);
        assert_eq!(execution.program_counter, 8);
    }

    #[test]
    fn opcode_02_reads_host_accessor() {
        let mut variables = ScriptVariables::default();
        variables.globals_3001058[0] = 42;
        let execution =
            run_with_variables(&[0x02, 0x00, 0x11], &mut variables).expect("script runs");
        assert_eq!(execution.stack, vec![42]);
    }

    #[test]
    fn opcode_03_writes_host_accessor_and_pops() {
        let mut variables = ScriptVariables::default();
        let execution =
            run_with_variables(&[0x00, 9, 0x03, 0x00, 0x11], &mut variables).expect("script runs");
        assert_eq!(variables.globals_3001058[0], 9);
        assert!(execution.stack.is_empty());
    }

    #[test]
    fn opcode_04_logical_and_on_truthiness() {
        assert_eq!(stack_after(&[0x00, 2, 0x00, 0, 0x04]), vec![0]);
        assert_eq!(stack_after(&[0x00, 2, 0x00, 3, 0x04]), vec![1]);
    }

    #[test]
    fn opcode_05_logical_or_on_truthiness() {
        assert_eq!(stack_after(&[0x00, 0, 0x00, 0, 0x05]), vec![0]);
        assert_eq!(stack_after(&[0x00, 0, 0x00, 7, 0x05]), vec![1]);
    }

    #[test]
    fn opcode_06_negates_top() {
        assert_eq!(stack_after(&[0x00, 5, 0x06]), vec![-5]);
    }

    #[test]
    fn opcode_07_adds_top_to_second() {
        assert_eq!(stack_after(&[0x00, 10, 0x00, 3, 0x07]), vec![13]);
    }

    #[test]
    fn opcode_08_subtracts_top_from_second() {
        assert_eq!(stack_after(&[0x00, 10, 0x00, 3, 0x08]), vec![7]);
    }

    #[test]
    fn opcode_09_multiplies() {
        assert_eq!(stack_after(&[0x00, 6, 0x00, 7, 0x09]), vec![42]);
    }

    #[test]
    fn opcode_0a_divides_second_by_top() {
        assert_eq!(stack_after(&[0x00, 20, 0x00, 3, 0x0a]), vec![6]);
        assert_eq!(stack_after(&[0x00, 20, 0x01, 0x29, 0x0a]), vec![-1]);
        assert_eq!(stack_after(&[0x00, 3, 0x00, 20, 0x0a]), vec![0]);
    }

    #[test]
    fn opcode_0a_divide_by_zero_is_an_error() {
        assert_eq!(
            run(&[0x00, 5, 0x00, 0, 0x0a]),
            Err(VmError::DivisionByZero {
                opcode: 0x0a,
                program_counter: 4,
            })
        );
    }

    #[test]
    fn opcode_0b_compares_raw_values_for_equality() {
        assert_eq!(stack_after(&[0x00, 2, 0x00, 2, 0x0b]), vec![1]);
        assert_eq!(stack_after(&[0x00, 2, 0x00, 3, 0x0b]), vec![0]);
    }

    #[test]
    fn opcode_0c_compares_raw_values_for_inequality() {
        assert_eq!(stack_after(&[0x00, 2, 0x00, 3, 0x0c]), vec![1]);
        assert_eq!(stack_after(&[0x00, 2, 0x00, 2, 0x0c]), vec![0]);
    }

    #[test]
    fn opcode_0d_tests_second_greater_than_top_signed() {
        assert_eq!(stack_after(&[0x00, 3, 0x00, 2, 0x0d]), vec![1]);
        assert_eq!(stack_after(&[0x00, 2, 0x00, 3, 0x0d]), vec![0]);
        assert_eq!(stack_after(&[0x00, 0, 0x01, 0x03, 0x0d]), vec![1]);
    }

    #[test]
    fn opcode_0e_tests_second_greater_or_equal_top() {
        assert_eq!(stack_after(&[0x00, 2, 0x00, 2, 0x0e]), vec![1]);
        assert_eq!(stack_after(&[0x00, 2, 0x00, 3, 0x0e]), vec![0]);
    }

    #[test]
    fn opcode_0f_tests_second_less_than_top() {
        assert_eq!(stack_after(&[0x00, 2, 0x00, 3, 0x0f]), vec![1]);
        assert_eq!(stack_after(&[0x00, 3, 0x00, 3, 0x0f]), vec![0]);
    }

    #[test]
    fn opcode_10_tests_second_less_or_equal_top() {
        assert_eq!(stack_after(&[0x00, 3, 0x00, 3, 0x10]), vec![1]);
        assert_eq!(stack_after(&[0x00, 4, 0x00, 3, 0x10]), vec![0]);
    }

    #[test]
    fn opcode_11_ends_script() {
        let execution = run(&[0x00, 4, 0x11, 0x00, 9]).expect("script runs");
        assert_eq!(execution.stack, vec![4]);
        assert_eq!(execution.program_counter, 3);
    }

    #[test]
    fn opcode_12_jumps_forward_from_operand() {
        let execution = run(&[0x12, 0x00, 0x04, 0x00, 0x07, 0x11]).expect("script runs");
        assert!(execution.stack.is_empty());
        assert_eq!(execution.program_counter, 6);
    }

    #[test]
    fn opcode_13_branches_when_popped_value_is_zero() {
        let taken = run(&[0x00, 0, 0x13, 0x00, 0x04, 0x00, 0x07, 0x11]).expect("script runs");
        assert!(taken.stack.is_empty());
        assert_eq!(taken.program_counter, 8);

        let not_taken = run(&[0x00, 1, 0x13, 0x00, 0x04, 0x00, 0x07, 0x11]).expect("script runs");
        assert_eq!(not_taken.stack, vec![7]);
        assert_eq!(not_taken.program_counter, 8);
    }

    #[test]
    fn opcode_14_pops_top() {
        assert_eq!(stack_after(&[0x00, 5, 0x00, 6, 0x14, 0x11]), vec![5]);
    }

    #[test]
    fn opcode_15_increments_accessor_and_pops() {
        let mut variables = ScriptVariables::default();
        variables.globals_3001058[0] = 10;
        let execution =
            run_with_variables(&[0x15, 0x00, 0x11], &mut variables).expect("script runs");
        assert_eq!(variables.globals_3001058[0], 11);
        assert!(execution.stack.is_empty());
    }

    #[test]
    fn opcode_16_increments_accessor_and_keeps_new_value() {
        let mut variables = ScriptVariables::default();
        variables.globals_3001058[0] = 10;
        let execution =
            run_with_variables(&[0x16, 0x00, 0x11], &mut variables).expect("script runs");
        assert_eq!(variables.globals_3001058[0], 11);
        assert_eq!(execution.stack, vec![11]);
    }

    #[test]
    fn opcode_17_increments_accessor_and_keeps_old_value() {
        let mut variables = ScriptVariables::default();
        variables.globals_3001058[0] = 10;
        let execution =
            run_with_variables(&[0x17, 0x00, 0x11], &mut variables).expect("script runs");
        assert_eq!(variables.globals_3001058[0], 11);
        assert_eq!(execution.stack, vec![10]);
    }

    #[test]
    fn opcode_18_decrements_accessor_and_pops() {
        let mut variables = ScriptVariables::default();
        variables.globals_3001058[0] = 10;
        let execution =
            run_with_variables(&[0x18, 0x00, 0x11], &mut variables).expect("script runs");
        assert_eq!(variables.globals_3001058[0], 9);
        assert!(execution.stack.is_empty());
    }

    #[test]
    fn opcode_19_decrements_accessor_and_keeps_new_value() {
        let mut variables = ScriptVariables::default();
        variables.globals_3001058[0] = 10;
        let execution =
            run_with_variables(&[0x19, 0x00, 0x11], &mut variables).expect("script runs");
        assert_eq!(variables.globals_3001058[0], 9);
        assert_eq!(execution.stack, vec![9]);
    }

    #[test]
    fn opcode_1a_decrements_accessor_and_keeps_old_value() {
        let mut variables = ScriptVariables::default();
        variables.globals_3001058[0] = 10;
        let execution =
            run_with_variables(&[0x1a, 0x00, 0x11], &mut variables).expect("script runs");
        assert_eq!(variables.globals_3001058[0], 9);
        assert_eq!(execution.stack, vec![10]);
    }

    #[test]
    fn opcode_1b_moves_top_to_loop_counter_stack() {
        let execution = run(&[0x00, 3, 0x1b, 0x11]).expect("script runs");
        assert!(execution.stack.is_empty());
        assert_eq!(execution.loop_counters, vec![3]);
    }

    #[test]
    fn opcode_1c_repeats_body_until_counter_expires() {
        let execution =
            run(&[0x00, 3, 0x1b, 0x00, 1, 0x1c, 0x00, 0x03, 0x11]).expect("script runs");
        assert_eq!(execution.stack, vec![1, 1, 1]);
        assert!(execution.loop_counters.is_empty());
        assert_eq!(execution.program_counter, 9);
    }

    #[test]
    fn opcode_1d_pushes_counted_varints() {
        let execution = run(&[0x1d, 0x02, 0x0b, 0x84, 0x58, 0x11]).expect("script runs");
        assert_eq!(execution.stack, vec![-5, 300]);
        assert_eq!(execution.program_counter, 6);
    }

    #[test]
    fn opcode_1e_takes_remainder_of_second_by_top() {
        assert_eq!(stack_after(&[0x00, 20, 0x00, 3, 0x1e]), vec![2]);
    }

    fn read(host: &mut dyn ScriptHost, index: u8) -> Option<i32> {
        let mut stack = Vec::new();
        host.read_accessor(index, &mut stack).then(|| stack[0])
    }

    fn host_with_records() -> GameScriptHost {
        GameScriptHost {
            variables: ScriptVariables {
                global_3001068: 1,
                ..ScriptVariables::default()
            },
            script_flags: vec![0; 4],
            character_records: vec![
                CharacterScriptRecord::default(),
                CharacterScriptRecord {
                    character_type: 0,
                    rebuild_stats: false,
                    fields: [11, 12, 13, 14, 15, 16],
                    flags: 0,
                },
            ],
            character_modes: vec![0],
            ..GameScriptHost::default()
        }
    }

    #[test]
    fn accessor_16_is_clamped_at_zero_on_write() {
        let mut variables = ScriptVariables::default();
        assert!(variables.write_accessor(16, -5));
        assert_eq!(read(&mut variables, 16), Some(0));
        assert!(variables.write_accessor(16, 7));
        assert_eq!(read(&mut variables, 16), Some(7));
    }

    #[test]
    fn accessor_17_is_a_byte_that_keeps_the_low_byte() {
        let mut variables = ScriptVariables::default();
        assert!(variables.write_accessor(17, 0x1ff));
        assert_eq!(read(&mut variables, 17), Some(0xff));
        assert!(variables.write_accessor(17, -1));
        assert_eq!(read(&mut variables, 17), Some(0xff));
    }

    #[test]
    fn accessors_18_to_20_read_bytes_and_have_no_setter() {
        let mut variables = ScriptVariables {
            globals_300197c: [1, 2, 255],
            ..ScriptVariables::default()
        };
        assert_eq!(read(&mut variables, 18), Some(1));
        assert_eq!(read(&mut variables, 19), Some(2));
        assert_eq!(read(&mut variables, 20), Some(255));
        assert!(!variables.write_accessor(18, 5));
        assert!(!variables.write_accessor(20, 5));
    }

    #[test]
    fn accessor_21_is_the_character_index_byte() {
        let mut variables = ScriptVariables {
            global_3001068: 0x80,
            ..ScriptVariables::default()
        };
        assert_eq!(read(&mut variables, 21), Some(0x80));
        assert!(!variables.write_accessor(21, 1));
    }

    #[test]
    fn accessor_24_is_a_read_only_word() {
        let mut variables = ScriptVariables {
            global_3002a60: -1234,
            ..ScriptVariables::default()
        };
        assert_eq!(read(&mut variables, 24), Some(-1234));
        assert!(!variables.write_accessor(24, 1));
    }

    #[test]
    fn accessor_8_to_11_and_0_to_3_are_words_at_their_globals() {
        let mut variables = ScriptVariables::default();
        assert!(variables.write_accessor(3, 9));
        assert!(variables.write_accessor(11, -2));
        assert_eq!(variables.globals_3001058[3], 9);
        assert_eq!(variables.globals_3001020[3], -2);
        assert_eq!(read(&mut variables, 3), Some(9));
        assert_eq!(read(&mut variables, 11), Some(-2));
    }

    #[test]
    fn accessor_25_is_bounded_rng_draw() {
        let mut host = GameScriptHost {
            rng: GameRng::from_state(1, 2),
            ..GameScriptHost::default()
        };
        let mut expected_rng = host.rng;
        let expected = (u32::from(expected_rng.next_u32() as u16) * 100) >> 16;
        let mut stack = vec![100];
        assert!(host.read_accessor(25, &mut stack));
        assert_eq!(stack, vec![expected as i32]);
        assert!(!host.read_accessor(25, &mut Vec::new()));
    }

    #[test]
    fn accessor_26_is_a_percent_roll() {
        let mut host = GameScriptHost::default();
        let mut never = vec![0];
        let mut always = vec![100];
        assert!(host.read_accessor(26, &mut never));
        assert!(host.read_accessor(26, &mut always));
        assert_eq!(never, vec![0]);
        assert_eq!(always, vec![1]);
    }

    #[test]
    fn accessors_27_and_28_test_flag_bits() {
        let mut host = host_with_records();
        host.script_flags[0] = 0b0000_0100;
        let mut set = vec![2];
        let mut clear = vec![2];
        let mut other = vec![3];
        assert!(host.read_accessor(27, &mut set));
        assert!(host.read_accessor(28, &mut clear));
        assert!(host.read_accessor(27, &mut other));
        assert_eq!(set, vec![1]);
        assert_eq!(clear, vec![0]);
        assert_eq!(other, vec![0]);
    }

    #[test]
    fn accessors_29_and_30_set_and_clear_flag_bits() {
        let mut host = host_with_records();
        assert!(host.read_accessor(29, &mut vec![9]));
        assert_eq!(host.script_flags[1], 0b10);
        assert!(host.read_accessor(30, &mut vec![9]));
        assert_eq!(host.script_flags[1], 0);
        assert!(!host.read_accessor(29, &mut vec![64]));
    }

    #[test]
    fn accessors_12_to_15_read_the_current_character_record() {
        let mut host = host_with_records();
        assert_eq!(read(&mut host, 12), Some(11));
        assert_eq!(read(&mut host, 13), Some(12));
        assert_eq!(read(&mut host, 14), Some(13));
        assert_eq!(read(&mut host, 15), Some(14));
        host.variables.global_3001068 = 0;
        assert_eq!(read(&mut host, 12), Some(0));
    }

    #[test]
    fn unmapped_accessor_indexes_are_unsupported() {
        let mut variables = ScriptVariables::default();
        for index in [22, 23, 31, 32, 255] {
            assert_eq!(read(&mut variables, index), None);
            assert!(!variables.write_accessor(index, 1));
        }
    }

    #[test]
    fn decoded_play_accessors_39_49_128_139_161_match_decomp() {
        // Accessor 39: BG(a)CNT = base + (i16)value
        assert_eq!(compute_bg_control_register(0x1400, 2), 0x1402);
        assert_eq!(compute_bg_control_register(0x1402, -2), 0x1400);

        // Accessor 49 & 161: FUN_0800FDFA + FUN_0800201E centre - (120, 80)
        assert_eq!(actor_fixed_to_pixel(200 << 8), 200);
        assert_eq!(actor_fixed_to_pixel(-256), -1);
        let rect = ActorFootprintRect::from_actor_fields(176 << 8, 208 << 8, 16, 8);
        assert_eq!(rect.camera_pan_target(), (184 - 120, 212 - 80));

        // Accessor 128: saturating u8 supply increment
        assert_eq!(saturating_add_supply(0), 1);
        assert_eq!(saturating_add_supply(254), 255);
        assert_eq!(saturating_add_supply(255), 255);

        // Accessor 139: flag word 0x03002A58 written iff trigger walk is in progress
        assert!(!accessor_139_sets_refresh_flag(false));
        assert!(accessor_139_sets_refresh_flag(true));
    }
}
