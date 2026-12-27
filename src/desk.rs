//! Turns what the interviewer says into questions, and questions into notes.

use crate::{
    check::{check, Answer},
    graph::{Graph, Project},
    profile::{Fact, Profile},
    words::is_question,
    Answerer, Part, Result,
};
use std::{
    sync::{mpsc, Arc, Mutex, MutexGuard},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Waiting,
    Writing,
    Done,
    /// No notes, for this reason. The facts found are still shown.
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct Turn {
    pub question: String,
    /// The facts the graph found, before Claude answers.
    pub near: Vec<Fact>,
    /// What the project graphs added. They count as facts for this turn.
    pub proof: Vec<Fact>,
    pub answer: Answer,
    pub state: State,
    /// From the end of the question to the first word.
    pub first_word: Option<Duration>,
    /// Grows when the interviewer adds to the question; older answers are dropped.
    version: usize,
    asked: Instant,
}

struct Job {
    turn: usize,
    version: usize,
}

type Turns = Arc<Mutex<Vec<Turn>>>;

pub struct Desk {
    pub profile: Profile,
    graph: Graph,
    projects: Vec<Project>,
    turns: Turns,
    /// Closing this ends the worker.
    jobs: Option<mpsc::Sender<Job>>,
    worker: Option<thread::JoinHandle<()>>,
    said: String,
    last: Option<Instant>,
    current: Option<usize>,
}

/// An interviewer who waits longer than this is on to something else.
const SAME_THOUGHT: Duration = Duration::from_secs(4);

impl Desk {
    /// `answerer` is started on its own thread, because it takes a moment.
    pub fn open(profile: Profile, answerer: impl FnOnce(&str) -> Result<Box<dyn Answerer>> + Send + 'static) -> Result<Desk> {
        let projects = profile.graphs.iter().map(|g| Project::read(g)).collect::<Result<_>>()?;
        let turns = Turns::default();
        let (jobs, to_do) = mpsc::channel();
        let (seen, facts, name, told) = (turns.clone(), profile.facts.clone(), profile.name.clone(), profile.instructions());
        let worker = thread::Builder::new()
            .name("notes".into())
            .spawn(move || work(&seen, &facts, &name, &told, answerer, &to_do))?;
        Ok(Desk {
            graph: Graph::new(&profile.facts),
            profile,
            projects,
            turns,
            jobs: Some(jobs),
            worker: Some(worker),
            said: String::new(),
            last: None,
            current: None,
        })
    }

    pub fn turns(&self) -> MutexGuard<'_, Vec<Turn>> {
        self.turns.lock().unwrap()
    }

    /// The interviewer finished a line. It may be part of a longer question.
    pub fn heard(&mut self, line: &str) {
        if self.last.is_none_or(|t| t.elapsed() > SAME_THOUGHT) {
            self.answered();
        }
        self.last = Some(Instant::now());
        self.said = format!("{} {line}", self.said).trim().to_string();
        if !is_question(&self.said) {
            return;
        }
        let question = self.said.clone();
        match self.current {
            Some(turn) => self.put(turn, question),
            None => self.current = Some(self.ask(&question)),
        }
    }

    /// The candidate spoke, so what comes next is a new question.
    pub fn answered(&mut self) {
        self.said.clear();
        self.current = None;
    }

    /// Asks about something typed or chosen, whatever it is.
    pub fn ask(&mut self, question: &str) -> usize {
        let turn = self.turns().len();
        self.put(turn, question.trim().to_string());
        turn
    }

    fn put(&mut self, turn: usize, question: String) {
        let near = self.graph.near(&question, 3).into_iter().cloned().collect();
        let found = self.projects.iter().flat_map(|p| p.near(&question, 3));
        // Numbers no other turn uses, so an old one cannot be cited by mistake.
        let proof = found
            .enumerate()
            .map(|(i, text)| Fact {
                number: (turn + 1) * 1000 + i,
                text,
                about: "Project graph".into(),
                tags: vec![],
                file: String::new(),
                line: 0,
            })
            .collect();
        let mut turns = self.turns();
        let version = turns.get(turn).map_or(0, |t| t.version + 1);
        let new = Turn {
            question,
            near,
            proof,
            answer: Answer::default(),
            state: State::Waiting,
            first_word: None,
            version,
            asked: Instant::now(),
        };
        match turns.get_mut(turn) {
            Some(old) => *old = new,
            None => turns.push(new),
        }
        drop(turns);
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(Job { turn, version });
        }
    }
}

impl Drop for Desk {
    /// Waits for the session to close, so it cleans up after itself.
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// How long to wait for more after a question has grown.
const STILL_TALKING: Duration = Duration::from_millis(900);

fn work(
    turns: &Mutex<Vec<Turn>>,
    facts: &[Fact],
    name: &str,
    instructions: &str,
    answerer: impl FnOnce(&str) -> Result<Box<dyn Answerer>>,
    jobs: &mpsc::Receiver<Job>,
) {
    // The first answer is slow, so one is spent before the interview starts.
    let mut open = answerer(instructions).and_then(|mut a| {
        a.ask("The interview has not started. Write only: NOTHING ASKED", &mut |_| {})?;
        Ok(a)
    });
    while let Ok(job) = jobs.recv() {
        let current = |change: &mut dyn FnMut(&mut Turn)| {
            if let Some(turn) = turns.lock().unwrap().get_mut(job.turn).filter(|t| t.version == job.version) {
                change(turn);
            }
        };
        // Someone still adding to a question may add more. Wait, instead of
        // spending an answer on every piece.
        if job.version > 0 {
            thread::sleep(STILL_TALKING);
        }
        let mut now = None;
        current(&mut |t| now = Some((t.question.clone(), t.proof.clone())));
        // The question has changed since: a newer job is waiting.
        let Some((question, proof)) = now else { continue };
        let answerer = match &mut open {
            Ok(a) => a,
            Err(e) => {
                current(&mut |t| t.state = State::Failed(e.to_string()));
                continue;
            }
        };
        let mut message = format!("The interviewer said: {question}");
        if !proof.is_empty() {
            message += "\n\nFrom graphs of their projects. These count as facts, if they fit the question:\n";
            proof.iter().for_each(|f| message += &format!("[{}] {}\n", f.number, f.text));
        }
        let known: Vec<Fact> = facts.iter().chain(&proof).cloned().collect();
        let mut said = String::new();
        let result = answerer.ask(&message, &mut |Part(part)| {
            said.push_str(part);
            current(&mut |t| {
                t.state = State::Writing;
                t.first_word.get_or_insert(t.asked.elapsed());
                t.answer = check(&said, &known, name);
            });
        });
        current(&mut |t| {
            t.state = match &result {
                Ok(()) => State::Done,
                Err(e) => State::Failed(e.to_string()),
            }
        });
        if let Err(e) = result {
            // A passing error, such as a busy moment, must not end the interview.
            if !answerer.open() {
                open = Err(e);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::claude::read_answer;

    /// Plays back lines in the format Claude Code prints.
    #[derive(Default)]
    struct Recorded {
        broken: bool,
    }
    impl Answerer for Recorded {
        fn ask(&mut self, question: &str, hear: &mut dyn FnMut(Part)) -> Result<()> {
            thread::sleep(Duration::from_millis(40));
            let mut read = |lines: String| {
                let result = read_answer(&mut lines.as_bytes(), hear);
                self.broken = result.is_err();
                result?.map_or(Ok(()), |why| Err(why.into()))
            };
            let answer = match question {
                q if q.contains("not started") => "NOTHING ASKED",
                q if q.contains("limit") => return read("{\"type\":\"result\",\"is_error\":true,\"result\":\"You have reached your limit\"}\n".into()),
                q if q.contains("Salesforce") => return read("{\"type\":\"system\",\"tools\":[\"Bash\"]}\n{\"type\":\"result\",\"is_error\":false}\n".into()),
                q if q.contains("angry") => "I calmed a customer whose order was lost twice. [2]",
                _ => "NO FACT\nI have not done that.",
            };
            let mut lines = String::from("{\"type\":\"system\"}\nnot json\n");
            for piece in answer.split_inclusive(' ') {
                lines += &format!(
                    "{}\n",
                    serde_json::json!({"type": "stream_event", "event": {"delta": {"type": "text_delta", "text": piece}}})
                );
            }
            lines += "{\"type\":\"result\",\"is_error\":false}\n";
            read(lines)
        }
        fn open(&mut self) -> bool {
            !self.broken
        }
    }

    fn desk() -> Desk {
        let profile = Profile::read(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/mara/work.me"))).unwrap();
        Desk::open(profile, |_| Ok(Box::new(Recorded::default()))).unwrap()
    }
    fn wait(desk: &Desk) -> Vec<Turn> {
        for _ in 0..200 {
            thread::sleep(Duration::from_millis(10));
            if desk.turns().iter().all(|t| matches!(t.state, State::Done | State::Failed(_))) {
                break;
            }
        }
        desk.turns().clone()
    }

    #[test]
    fn a_question_cut_in_two_is_one_question() {
        let mut desk = desk();
        desk.heard("Hi Mara thanks for joining");
        assert!(desk.turns().is_empty());
        desk.answered();
        desk.heard("Tell me about a time");
        desk.heard("a customer was angry with you");
        let turns = wait(&desk);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].question, "Tell me about a time a customer was angry with you");
        assert!(turns[0].answer.sentences[0].text.contains("lost twice"), "{turns:?}");
        assert_eq!(turns[0].near[0].number, 2);
    }

    #[test]
    fn one_failed_answer_does_not_end_the_interview() {
        let mut desk = desk();
        desk.ask("what tools do you use, up to your limit");
        desk.ask("have you worked with angry customers");
        let turns = wait(&desk);
        assert_eq!(turns[0].state, State::Failed("Claude could not answer: You have reached your limit".into()));
        assert_eq!(turns[1].state, State::Done);
        assert!(!turns[0].near.is_empty() && !turns[1].near.is_empty());
    }

    #[test]
    fn claude_with_tools_is_never_asked_again() {
        let mut desk = desk();
        desk.ask("have you used Salesforce");
        desk.ask("have you worked with angry customers");
        for turn in wait(&desk) {
            assert!(matches!(&turn.state, State::Failed(why) if why.contains("with tools")), "{turn:?}");
        }
    }
}
