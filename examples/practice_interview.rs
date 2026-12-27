//! Makes the invented interview used for practice, with two synthetic voices.
//!
//! practice_interview <voice.onnx> <interviewer.bin> <candidate.bin> <out folder>

use cordboard::{audio, voice::*, RATE};
use std::path::Path;

/// Who speaks, what they say, and the seconds of silence after it.
const TALK: &[(bool, &str, f32)] = &[
    (true, "Hi Mara, thanks for joining us today.", 0.8),
    (false, "Thank you, I am happy to be here.", 0.8),
    (true, "Tell me about a time you dealt with an angry customer.", 5.0),
    (false, "Yes, a customer called because we lost the same order twice.", 1.0),
    (true, "Great. Have you ever managed a team?", 6.0),
    (false, "Not yet, but I trained two new agents in their first week.", 1.0),
    (true, "And what tools have you used at work?", 6.0),
];

fn main() -> backstory::Result<()> {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let [model, them, you, out] = &a[..] else {
        return Err("four paths are needed".into());
    };
    let open = |speaker: &str| Voice::open(Path::new(model), Path::new(speaker), 4);
    let (them, you) = (open(them)?, open(you)?);
    let (mut a, mut b) = (vec![], vec![]);
    for (interviewer, line, after) in TALK {
        let mut sound = audio::resample(&if *interviewer { &them } else { &you }.say(line, 1.0)?, VOICE_RATE, RATE);
        sound.extend(vec![0.0; (RATE as f32 * after) as usize]);
        let silence = vec![0.0; sound.len()];
        a.extend_from_slice(if *interviewer { &sound } else { &silence });
        b.extend_from_slice(if *interviewer { &silence } else { &sound });
    }
    audio::write_wav(Path::new(out).join("interviewer.wav"), &a, RATE)?;
    audio::write_wav(Path::new(out).join("candidate.wav"), &b, RATE)
}
