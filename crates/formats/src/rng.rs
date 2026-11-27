const FIRST_INCREMENT: u32 = 46_906_481;
const SECOND_INCREMENT: u32 = 103_995_407;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct GameRng {
    state: [u32; 2],
}

impl GameRng {
    pub const fn from_state(first: u32, second: u32) -> Self {
        Self {
            state: [first, second],
        }
    }

    pub const fn state(self) -> [u32; 2] {
        self.state
    }

    pub fn next_u32(&mut self) -> u32 {
        let first = self.state[0].wrapping_add(FIRST_INCREMENT) ^ self.state[1];
        let rotated_second = self.state[1].rotate_left(3);
        let second = rotated_second.wrapping_add(SECOND_INCREMENT) ^ first;
        self.state = [first, second];
        first.wrapping_sub(second)
    }

    pub fn next_range(&mut self, maximum: u32) -> u32 {
        let random = u32::from(self.next_u32() as u16);
        random.wrapping_mul(maximum) >> 16
    }

    pub fn below(&mut self, threshold: u32) -> bool {
        u32::from(self.next_u32() as u16) < threshold
    }
}
