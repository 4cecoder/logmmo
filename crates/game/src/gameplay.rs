use bevy::color::ColorToPacked;
use bevy::image::Image;
use bevy::prelude::{Assets, Color, Handle, Res, ResMut, Resource, Vec2};
use std::f32::consts::FRAC_1_SQRT_2;

use crate::gba::{FRAME_HEIGHT, FRAME_WIDTH};
use crate::input::{GameButton, GameInput};
use crate::player_input::PlayerInput;

const PLAYER_SPEED: f32 = 1.45;
const PLAYER_START: Vec2 = Vec2::new(43.0, 103.0);
const GUIDE: Vec2 = Vec2::new(177.0, 73.0);
const BLOCKERS: [Rect; 7] = [
    Rect::new(35.0, 37.0, 20.0, 18.0),
    Rect::new(91.0, 45.0, 14.0, 13.0),
    Rect::new(144.0, 110.0, 24.0, 17.0),
    Rect::new(208.0, 40.0, 17.0, 19.0),
    Rect::new(25.0, 127.0, 32.0, 12.0),
    Rect::new(112.0, 29.0, 21.0, 11.0),
    Rect::new(72.0, 124.0, 18.0, 15.0),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Facing {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Mode {
    Field,
    Dialogue,
    Battle,
    Defeat,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Rect {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

impl Rect {
    const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    fn overlaps(self, other: Self) -> bool {
        self.x < other.x + other.width
            && self.x + self.width > other.x
            && self.y < other.y + other.height
            && self.y + self.height > other.y
    }
}

#[derive(Resource)]
pub struct GameState {
    player: Vec2,
    facing: Facing,
    mode: Mode,
    dialogue_page: u8,
    enemy_hp: u8,
    enemy_max_hp: u8,
    player_hp: u8,
    player_max_hp: u8,
    energy: u8,
    won: bool,
    animation: u8,
}

#[derive(Resource)]
pub struct GameImage(pub Handle<Image>);

#[derive(Resource, Default)]
pub struct IntroScreen(pub Option<Vec<u8>>);

impl Default for GameState {
    fn default() -> Self {
        Self {
            player: PLAYER_START,
            facing: Facing::Down,
            mode: Mode::Field,
            dialogue_page: 0,
            enemy_hp: 6,
            enemy_max_hp: 6,
            player_hp: 12,
            player_max_hp: 12,
            energy: 3,
            won: false,
            animation: 0,
        }
    }
}

pub fn tick_game(input: Res<PlayerInput>, mut game: ResMut<GameState>) {
    game.animation = game.animation.wrapping_add(1);
    match game.mode {
        Mode::Field => tick_field(&input, &mut game),
        Mode::Dialogue => tick_dialogue(&input, &mut game),
        Mode::Battle => tick_battle(&input, &mut game),
        Mode::Defeat => {
            if input.just_pressed(GameButton::A) || input.just_pressed(GameButton::Start) {
                *game = GameState::default();
            }
        }
    }
}

fn tick_field(input: &GameInput, game: &mut GameState) {
    let mut movement = Vec2::ZERO;
    if input.held(GameButton::Left) {
        movement.x -= 1.0;
        game.facing = Facing::Left;
    }
    if input.held(GameButton::Right) {
        movement.x += 1.0;
        game.facing = Facing::Right;
    }
    if input.held(GameButton::Up) {
        movement.y -= 1.0;
        game.facing = Facing::Up;
    }
    if input.held(GameButton::Down) {
        movement.y += 1.0;
        game.facing = Facing::Down;
    }

    if movement != Vec2::ZERO {
        if movement.length_squared() > 1.0 {
            movement *= FRAC_1_SQRT_2;
        }
        movement *= PLAYER_SPEED;
        try_move(game, Vec2::new(movement.x, 0.0));
        try_move(game, Vec2::new(0.0, movement.y));
    }

    if input.just_pressed(GameButton::A) && distance(game.player, GUIDE) < 20.0 {
        game.dialogue_page = 0;
        game.mode = Mode::Dialogue;
    }
}

fn try_move(game: &mut GameState, delta: Vec2) {
    let next = game.player + delta;
    let body = Rect::new(next.x - 3.0, next.y - 3.0, 6.0, 7.0);
    let in_bounds = body.x >= 7.0
        && body.y >= 26.0
        && body.x + body.width <= (FRAME_WIDTH - 7) as f32
        && body.y + body.height <= (FRAME_HEIGHT - 4) as f32;
    if in_bounds && !BLOCKERS.iter().any(|blocker| body.overlaps(*blocker)) {
        game.player = next;
    }
}

fn tick_dialogue(input: &GameInput, game: &mut GameState) {
    if !input.just_pressed(GameButton::A) && !input.just_pressed(GameButton::B) {
        return;
    }
    if game.won {
        game.mode = Mode::Field;
    } else if game.dialogue_page < 2 {
        game.dialogue_page += 1;
    } else {
        game.mode = Mode::Battle;
    }
}

fn tick_battle(input: &GameInput, game: &mut GameState) {
    if game.enemy_hp == 0 {
        game.won = true;
        game.mode = Mode::Field;
        game.player = PLAYER_START;
        return;
    }
    let damage = if input.just_pressed(GameButton::A) {
        Some(1)
    } else if input.just_pressed(GameButton::B) && game.energy > 0 {
        game.energy -= 1;
        Some(2)
    } else {
        None
    };
    let Some(damage) = damage else {
        return;
    };
    game.enemy_hp = game.enemy_hp.saturating_sub(damage);
    if game.enemy_hp == 0 {
        game.won = true;
        game.mode = Mode::Field;
        game.player = PLAYER_START;
        return;
    }
    game.player_hp = game.player_hp.saturating_sub(1);
    if game.player_hp == 0 {
        game.mode = Mode::Defeat;
    }
}

fn distance(left: Vec2, right: Vec2) -> f32 {
    (left - right).length()
}

struct Canvas<'a> {
    bytes: &'a mut [u8],
}

impl Canvas<'_> {
    fn clear(&mut self, color: Color) {
        let rgba = color.to_srgba().to_u8_array();
        for pixel in self.bytes.as_chunks_mut::<4>().0 {
            pixel.copy_from_slice(&rgba);
        }
    }

    fn rect(&mut self, x: i32, y: i32, width: i32, height: i32, color: Color) {
        let rgba = color.to_srgba().to_u8_array();
        let left = x.clamp(0, FRAME_WIDTH as i32);
        let top = y.clamp(0, FRAME_HEIGHT as i32);
        let right = (x + width).clamp(0, FRAME_WIDTH as i32);
        let bottom = (y + height).clamp(0, FRAME_HEIGHT as i32);
        for row in top..bottom {
            for column in left..right {
                let offset = (row as usize * FRAME_WIDTH + column as usize) * 4;
                self.bytes[offset..offset + 4].copy_from_slice(&rgba);
            }
        }
    }

    fn text(&mut self, x: i32, y: i32, value: &str, color: Color) {
        let mut cursor_x = x;
        for character in value.chars() {
            let glyph = glyph_rows(character);
            for (row, bits) in glyph.into_iter().enumerate() {
                for column in 0..3 {
                    if bits & (1 << (2 - column)) != 0 {
                        self.rect(cursor_x + column, y + row as i32, 1, 1, color);
                    }
                }
            }
            cursor_x += 4;
        }
    }
}

fn draw_field(canvas: &mut Canvas<'_>, game: &GameState) {
    let grass_a = Color::srgb(0.24, 0.52, 0.25);
    let grass_b = Color::srgb(0.27, 0.57, 0.28);
    canvas.clear(grass_a);
    for y in (24..FRAME_HEIGHT as i32).step_by(8) {
        for x in (0..FRAME_WIDTH as i32).step_by(8) {
            if ((x / 8) + (y / 8)) % 2 == 0 {
                canvas.rect(x, y, 8, 8, grass_b);
            }
        }
    }

    canvas.rect(8, 26, 224, 126, Color::srgb(0.31, 0.62, 0.30));
    canvas.rect(8, 78, 224, 18, Color::srgb(0.68, 0.55, 0.36));
    canvas.rect(156, 47, 18, 77, Color::srgb(0.68, 0.55, 0.36));
    for (index, blocker) in BLOCKERS.iter().enumerate() {
        draw_tree(canvas, blocker.x as i32, blocker.y as i32, index as u8);
    }
    draw_person(
        canvas,
        GUIDE.x as i32,
        GUIDE.y as i32,
        Facing::Down,
        true,
        0,
    );
    draw_person(
        canvas,
        game.player.x as i32,
        game.player.y as i32,
        game.facing,
        false,
        game.animation,
    );

    canvas.rect(0, 0, FRAME_WIDTH as i32, 23, Color::srgb(0.08, 0.11, 0.17));
    canvas.text(5, 5, "KI ROAD  /  FIELD 01", Color::srgb(0.95, 0.89, 0.64));
    canvas.text(5, 15, "ARROWS MOVE   X TALK", Color::srgb(0.78, 0.84, 0.91));
    if distance(game.player, GUIDE) < 20.0 && game.mode == Mode::Field {
        canvas.rect(76, 59, 88, 11, Color::srgb(0.08, 0.11, 0.17));
        canvas.text(82, 62, "X  TALK", Color::srgb(1.0, 0.92, 0.54));
    }
    if game.mode == Mode::Dialogue {
        draw_dialogue(canvas, game);
    }
}

fn draw_tree(canvas: &mut Canvas<'_>, x: i32, y: i32, variant: u8) {
    let foliage = if variant.is_multiple_of(2) {
        Color::srgb(0.11, 0.34, 0.17)
    } else {
        Color::srgb(0.14, 0.39, 0.18)
    };
    canvas.rect(x + 5, y + 10, 9, 9, Color::srgb(0.39, 0.24, 0.13));
    canvas.rect(x + 1, y + 4, 17, 8, foliage);
    canvas.rect(x + 4, y, 12, 11, foliage);
    canvas.rect(x + 5, y + 2, 4, 3, Color::srgb(0.24, 0.52, 0.25));
}

fn draw_person(canvas: &mut Canvas<'_>, x: i32, y: i32, facing: Facing, guide: bool, frame: u8) {
    let skin = Color::srgb(0.91, 0.68, 0.49);
    let cloth = if guide {
        Color::srgb(0.18, 0.34, 0.68)
    } else {
        Color::srgb(0.83, 0.30, 0.13)
    };
    let hair = Color::srgb(0.10, 0.10, 0.14);
    let leg_offset = if frame & 8 != 0 { 1 } else { 0 };
    canvas.rect(x - 4, y + 4, 8, 5, cloth);
    canvas.rect(x - 3, y - 2, 6, 6, skin);
    canvas.rect(x - 4, y - 4, 8, 3, hair);
    canvas.rect(x - 3, y + 8, 2, 4 + leg_offset, hair);
    canvas.rect(x + 1, y + 8, 2, 5 - leg_offset, hair);
    let eye_color = Color::srgb(0.08, 0.08, 0.08);
    match facing {
        Facing::Down => {
            canvas.rect(x - 2, y, 1, 1, eye_color);
            canvas.rect(x + 1, y, 1, 1, eye_color);
        }
        Facing::Up => canvas.rect(x - 3, y - 3, 6, 2, hair),
        Facing::Left => canvas.rect(x - 3, y, 1, 1, eye_color),
        Facing::Right => canvas.rect(x + 2, y, 1, 1, eye_color),
    }
}

fn draw_dialogue(canvas: &mut Canvas<'_>, game: &GameState) {
    canvas.rect(4, 112, 232, 44, Color::srgb(0.06, 0.08, 0.15));
    canvas.rect(6, 114, 228, 40, Color::srgb(0.15, 0.20, 0.29));
    let lines: [&str; 3] = if game.won {
        [
            "THE ROAD IS SAFE AGAIN.",
            "THANKS FOR YOUR HELP!",
            "X TO CONTINUE",
        ]
    } else {
        [
            "A FIGHTER BLOCKS THE PASS.",
            "SHOW ME YOUR SPIRIT!",
            "X TO ACCEPT THE CHALLENGE",
        ]
    };
    let line = lines[game.dialogue_page.min(2) as usize];
    canvas.text(12, 121, line, Color::srgb(0.96, 0.94, 0.85));
    canvas.text(12, 139, "X / Z CONTINUE", Color::srgb(0.72, 0.82, 0.95));
}

fn draw_battle(canvas: &mut Canvas<'_>, game: &GameState) {
    canvas.clear(Color::srgb(0.18, 0.22, 0.38));
    canvas.rect(0, 76, FRAME_WIDTH as i32, 84, Color::srgb(0.48, 0.48, 0.47));
    canvas.rect(0, 72, FRAME_WIDTH as i32, 5, Color::srgb(0.63, 0.66, 0.67));
    for x in (0..FRAME_WIDTH as i32).step_by(16) {
        canvas.rect(x, 82 + (x % 3), 8, 1, Color::srgb(0.54, 0.54, 0.54));
    }
    draw_person(canvas, 57, 91, Facing::Right, false, game.animation);
    draw_enemy(canvas, 174, 77);
    canvas.rect(5, 5, 105, 31, Color::srgb(0.07, 0.09, 0.16));
    canvas.text(10, 10, "HERO", Color::srgb(0.96, 0.91, 0.73));
    draw_bar(
        canvas,
        10,
        19,
        86,
        game.player_hp,
        game.player_max_hp,
        Color::srgb(0.26, 0.83, 0.39),
    );
    canvas.text(10, 27, "KI", Color::srgb(0.76, 0.84, 0.97));
    for unit in 0..game.energy {
        canvas.rect(
            23 + unit as i32 * 8,
            27,
            5,
            4,
            Color::srgb(0.23, 0.67, 0.96),
        );
    }
    canvas.rect(132, 5, 102, 31, Color::srgb(0.07, 0.09, 0.16));
    canvas.text(137, 10, "RIVAL", Color::srgb(0.96, 0.91, 0.73));
    draw_bar(
        canvas,
        137,
        19,
        86,
        game.enemy_hp,
        game.enemy_max_hp,
        Color::srgb(0.93, 0.31, 0.23),
    );
    canvas.rect(4, 118, 232, 38, Color::srgb(0.07, 0.09, 0.16));
    canvas.rect(6, 120, 228, 34, Color::srgb(0.15, 0.20, 0.29));
    canvas.text(12, 125, "CHOOSE YOUR MOVE", Color::srgb(0.96, 0.94, 0.85));
    canvas.text(
        12,
        140,
        "X STRIKE     Z KI BLAST",
        Color::srgb(0.79, 0.86, 0.98),
    );
}

fn draw_enemy(canvas: &mut Canvas<'_>, x: i32, y: i32) {
    let purple = Color::srgb(0.52, 0.23, 0.71);
    canvas.rect(x - 8, y - 14, 16, 25, purple);
    canvas.rect(x - 10, y - 5, 20, 5, purple);
    canvas.rect(x - 5, y - 19, 4, 6, Color::srgb(0.86, 0.75, 0.51));
    canvas.rect(x + 2, y - 19, 4, 6, Color::srgb(0.86, 0.75, 0.51));
    canvas.rect(x - 5, y - 8, 2, 2, Color::srgb(1.0, 0.91, 0.55));
    canvas.rect(x + 3, y - 8, 2, 2, Color::srgb(1.0, 0.91, 0.55));
}

fn draw_defeat(canvas: &mut Canvas<'_>) {
    canvas.clear(Color::srgb(0.07, 0.08, 0.14));
    canvas.text(84, 66, "YOU FELL", Color::srgb(0.95, 0.48, 0.37));
    canvas.text(58, 83, "X TO TRY AGAIN", Color::srgb(0.89, 0.91, 0.95));
}

fn draw_bar(canvas: &mut Canvas<'_>, x: i32, y: i32, width: i32, value: u8, max: u8, color: Color) {
    canvas.rect(x, y, width, 5, Color::srgb(0.29, 0.31, 0.36));
    let filled = if max == 0 {
        0
    } else {
        width * value as i32 / max as i32
    };
    canvas.rect(x, y, filled, 5, color);
}

fn glyph_rows(character: char) -> [u8; 5] {
    match character.to_ascii_uppercase() {
        'A' => [2, 5, 7, 5, 5],
        'B' => [6, 5, 6, 5, 6],
        'C' => [3, 4, 4, 4, 3],
        'D' => [6, 5, 5, 5, 6],
        'E' => [7, 4, 6, 4, 7],
        'F' => [7, 4, 6, 4, 4],
        'G' => [3, 4, 5, 5, 3],
        'H' => [5, 5, 7, 5, 5],
        'I' => [7, 2, 2, 2, 7],
        'J' => [1, 1, 1, 5, 2],
        'K' => [5, 5, 6, 5, 5],
        'L' => [4, 4, 4, 4, 7],
        'M' => [5, 7, 7, 5, 5],
        'N' => [5, 7, 7, 7, 5],
        'O' => [2, 5, 5, 5, 2],
        'P' => [6, 5, 6, 4, 4],
        'Q' => [2, 5, 5, 7, 3],
        'R' => [6, 5, 6, 5, 5],
        'S' => [3, 4, 2, 1, 6],
        'T' => [7, 2, 2, 2, 2],
        'U' => [5, 5, 5, 5, 7],
        'V' => [5, 5, 5, 5, 2],
        'W' => [5, 5, 7, 7, 5],
        'X' => [5, 5, 2, 5, 5],
        'Y' => [5, 5, 2, 2, 2],
        'Z' => [7, 1, 2, 4, 7],
        '0' => [7, 5, 5, 5, 7],
        '1' => [2, 6, 2, 2, 7],
        '2' => [6, 1, 2, 4, 7],
        '3' => [6, 1, 2, 1, 6],
        '4' => [5, 5, 7, 1, 1],
        '5' => [7, 4, 6, 1, 6],
        '6' => [3, 4, 6, 5, 2],
        '7' => [7, 1, 2, 2, 2],
        '8' => [2, 5, 2, 5, 2],
        '9' => [2, 5, 3, 1, 6],
        ':' => [0, 2, 0, 2, 0],
        '/' => [1, 1, 2, 4, 4],
        '.' => [0, 0, 0, 0, 2],
        '!' => [2, 2, 2, 0, 2],
        '-' => [0, 0, 7, 0, 0],
        _ => [0; 5],
    }
}

pub fn render_game(
    game: Res<GameState>,
    input: Res<PlayerInput>,
    mut intro: ResMut<IntroScreen>,
    image_handle: Res<GameImage>,
    mut images: ResMut<Assets<Image>>,
) {
    let Some(mut image) = images.get_mut(&image_handle.0) else {
        return;
    };
    let Some(bytes) = image.data.as_mut() else {
        return;
    };
    if let Some(intro_pixels) = intro.0.as_ref() {
        if input.just_pressed(GameButton::Start) || input.just_pressed(GameButton::A) {
            intro.0 = None;
        } else {
            bytes.copy_from_slice(intro_pixels);
            return;
        }
    }
    let mut canvas = Canvas { bytes };
    match game.mode {
        Mode::Field | Mode::Dialogue => draw_field(&mut canvas, &game),
        Mode::Battle => draw_battle(&mut canvas, &game),
        Mode::Defeat => draw_defeat(&mut canvas),
    }
}
