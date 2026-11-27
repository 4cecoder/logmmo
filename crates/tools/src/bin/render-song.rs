use buus_formats::music::{MusicBank, MusicPlayer};
use buus_formats::wav::stereo_i16_wav;
use std::error::Error;
use std::fs;
use std::path::Path;

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() != 3 && args.len() != 4 {
        return Err("usage: render-song <audio-dir> <song-index> <output.wav> [seconds]".into());
    }
    let bank = MusicBank::load(Path::new(&args[0]))?;
    let index: usize = args[1].parse()?;
    let seconds: u32 = match args.get(3) {
        Some(value) => value.parse()?,
        None => 60,
    };
    let mut player = MusicPlayer::new(&bank, index)?;
    let frames = usize::try_from(bank.mix_rate * seconds)?;
    let mut pcm = Vec::new();
    player.render(frames, &mut pcm);
    fs::write(&args[2], stereo_i16_wav(bank.mix_rate, &pcm)?)?;
    println!(
        "song {index}: {seconds} s at {} Hz, {} order loops -> {}",
        bank.mix_rate,
        player.loops(),
        args[2]
    );
    Ok(())
}
