#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;

use backstory::{claude::Claude, desk::Desk, graph, profile::Profile, Result};
use cordboard::{audio, fetch, RATE};
use std::path::Path;

const HELP: &str = "\
backstory [me-file or folder]                          open the window
backstory practice <me> <you.wav> <interviewer.wav>    open it and play a recorded interview
backstory ask <me> \"question\"                          answer one question here
backstory check <me>                                   show the facts it understood
backstory graph <me> <graph.json>                      save the facts as a graph for graphify
backstory get                                          download the caption models (185 MB, once)";

fn main() {
    #[cfg(windows)]
    attach_console();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    if let Err(e) = run(&args) {
        eprintln!("backstory: {e}");
        std::process::exit(1);
    }
}

/// Lets a window program still print when it is started from a terminal.
#[cfg(windows)]
fn attach_console() {
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process: u32) -> i32;
    }
    // SAFETY: takes no pointers; it fails harmlessly when there is no terminal.
    unsafe { AttachConsole(u32::MAX) };
}

fn run(args: &[&str]) -> Result<()> {
    let load = |path: &str| -> Result<Vec<f32>> {
        let (sound, rate) = audio::read_wav(path).map_err(|e| format!("cannot read {path}: {e}"))?;
        Ok(audio::resample(&sound, rate, RATE))
    };
    match args {
        [] => app::open(None, None),
        ["practice", me, you, them] => app::open(Some(me), Some([load(you)?, load(them)?])),
        ["ask", me, question] => ask(Profile::read(Path::new(me))?, question),
        ["check", me] => {
            let profile = Profile::read(Path::new(me))?;
            println!("{}, {}", profile.name, profile.role);
            profile.facts.iter().for_each(|f| println!("[{}] {} ({}:{})", f.number, f.text, f.file, f.line));
            Ok(())
        }
        ["graph", me, to] => {
            let graph = graph::export(&Profile::read(Path::new(me))?);
            std::fs::write(to, serde_json::to_string_pretty(&graph)?)?;
            println!("Saved. Try: graphify explain \"a topic\" --graph {to}");
            Ok(())
        }
        ["get"] => {
            fetch::get_to_listen(|step| println!("{step}"))?;
            println!("Ready.");
            Ok(())
        }
        ["help" | "--help" | "-h"] => {
            println!("{HELP}");
            Ok(())
        }
        [me] if Path::new(me).exists() => app::open(Some(me), None),
        _ => Err(format!("I did not understand that. Try:\n\n{HELP}").into()),
    }
}

fn ask(profile: Profile, question: &str) -> Result<()> {
    use backstory::{check::Verdict, desk::State};
    let mut desk = Desk::open(profile, |told| Ok(Box::new(Claude::start(told)?)))?;
    desk.ask(question);
    let turn = loop {
        std::thread::sleep(std::time::Duration::from_millis(30));
        let turn = desk.turns()[0].clone();
        if matches!(turn.state, State::Done | State::Failed(_)) {
            break turn;
        }
    };
    if let State::Failed(why) = &turn.state {
        println!("{why}\nThe closest facts:");
        turn.near.iter().for_each(|f| println!("[{}] {}", f.number, f.text));
        return Ok(());
    }
    if turn.answer.no_fact {
        println!("Your file has no fact for this.");
    }
    for s in &turn.answer.sentences {
        let note = match &s.verdict {
            Verdict::Backed => format!("{:?}", s.facts),
            Verdict::Missing(words) => format!("NOT IN FACT {:?}: {}", s.facts, words.join(", ")),
            Verdict::Unsourced => "no source: is it true?".into(),
        };
        println!("{}  {note}", s.text);
    }
    Ok(())
}
