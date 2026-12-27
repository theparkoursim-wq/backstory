//! Compares every sentence of an answer with the fact it names.
//!
//! It finds numbers and names the fact does not have, and sentences without a
//! fact. It cannot tell whether an ordinary sentence exaggerates.

use crate::{
    graph::same,
    profile::Fact,
    words::{number, split},
};
use std::collections::HashSet;

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// Every number and name is in the facts it cites.
    Backed,
    /// These words are not in the facts it cites.
    Missing(Vec<String>),
    /// It cites nothing.
    Unsourced,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Sentence {
    pub text: String,
    pub facts: Vec<usize>,
    pub verdict: Verdict,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Answer {
    pub sentences: Vec<Sentence>,
    /// The facts do not answer this question.
    pub no_fact: bool,
    pub nothing_asked: bool,
}

/// Splits an answer into sentences and checks each. The question is not a
/// source: repeating its words back would make any claim look true.
pub fn check(answer: &str, facts: &[Fact], candidate: &str) -> Answer {
    let mut result = Answer {
        nothing_asked: answer.contains("NOTHING ASKED"),
        no_fact: answer.contains("NO FACT"),
        ..Default::default()
    };
    if result.nothing_asked {
        return result;
    }
    let answer = answer.replace("NO FACT", "");
    let answer = answer.trim_start_matches(|c: char| c.is_whitespace() || ".:,-".contains(c));
    for (text, cited) in sentences(answer) {
        let known: Vec<&Fact> = facts.iter().filter(|f| cited.contains(&f.number)).collect();
        let verdict = if known.is_empty() || known.len() != cited.len() {
            Verdict::Unsourced
        } else {
            let source: Vec<String> = known
                .iter()
                .flat_map(|f| [f.text.as_str(), f.about.as_str()])
                .chain([candidate])
                .flat_map(|t| split(t).map(str::to_string))
                .collect();
            let numbers: HashSet<String> = source.iter().filter_map(|w| number(w)).collect();
            let mut missing = vec![];
            for (i, word) in split(&text).enumerate() {
                let new = match number(word) {
                    // "one" is seldom a number: "one of our customers".
                    Some(n) => word.to_lowercase() != "one" && !numbers.contains(&n),
                    None => i > 0 && is_name(word) && !source.iter().any(|s| same(s, word)),
                };
                if new && !missing.contains(&word.to_string()) {
                    missing.push(word.to_string());
                }
            }
            if missing.is_empty() {
                Verdict::Backed
            } else {
                Verdict::Missing(missing)
            }
        };
        result.sentences.push(Sentence { text, facts: cited, verdict });
    }
    result
}

fn is_name(word: &str) -> bool {
    word.starts_with(char::is_uppercase) && word != "I" && !word.starts_with("I'")
}

/// Cuts after each full stop, giving a sentence the `[2]` marks around its end.
fn sentences(answer: &str) -> Vec<(String, Vec<usize>)> {
    let mut found: Vec<(String, Vec<usize>)> = vec![];
    let (mut text, mut cited) = (String::new(), vec![]);
    let mut rest = answer;
    let mut ended = false;
    while let Some(c) = rest.chars().next() {
        if let Some((mark, after)) = rest
            .strip_prefix('[')
            .and_then(|r| r.split_once(']'))
            .filter(|(m, _)| !m.is_empty() && m.chars().all(|c| c.is_ascii_digit() || ", ".contains(c)))
        {
            cited.extend(mark.split(',').filter_map(|n| n.trim().parse::<usize>().ok()));
            rest = after;
            continue;
        }
        rest = &rest[c.len_utf8()..];
        if ended && !c.is_whitespace() && !".?!\"”)".contains(c) {
            push(&mut found, &mut text, &mut cited);
            ended = false;
        }
        text.push(if c == '\n' { ' ' } else { c });
        // "4.5" and "Node.js" do not end a sentence.
        ended |= c == '\n' || (".?!".contains(c) && rest.chars().next().is_none_or(|n| n.is_whitespace() || "[\"”)".contains(n)));
    }
    push(&mut found, &mut text, &mut cited);
    found
}

fn push(found: &mut Vec<(String, Vec<usize>)>, text: &mut String, cited: &mut Vec<usize>) {
    let words = std::mem::take(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(" .", ".")
        .replace(" ,", ",");
    let mut cited = std::mem::take(cited);
    cited.sort();
    cited.dedup();
    if words.chars().any(char::is_alphanumeric) {
        found.push((words, cited));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::Profile;

    fn facts() -> Vec<Fact> {
        let mut p = Profile::default();
        let text = "# Bike shop help desk\n- Worked 3 years at a help desk, 60 calls a day.\n- Calmed an angry customer whose order was lost twice.\n- Speaks English and Spanish.\n- Built a spreadsheet; repeat calls fell from 18% to 11%.\n";
        p.add(text, "me", std::path::Path::new(".")).unwrap();
        p.facts
    }
    fn verdicts(answer: &str) -> Vec<Verdict> {
        check(answer, &facts(), "Mara").sentences.into_iter().map(|s| s.verdict).collect()
    }

    #[test]
    fn real_answers_pass() {
        // Claude's own answers, captured while building this.
        let said = "I bring three years of help desk experience, handling 60 calls a day. [1] I turn problems around, like calming a customer whose order was lost twice. [2] I cut repeat calls from 18% to 11% with a spreadsheet. [4] I also speak English and Spanish. [3]";
        assert_eq!(verdicts(said), vec![Verdict::Backed; 4]);
    }

    #[test]
    fn inventions_are_caught() {
        assert_eq!(verdicts("I took 90 calls a day [1]."), [Verdict::Missing(vec!["90".into()])]);
        assert_eq!(verdicts("I used Zendesk at the help desk. [1]"), [Verdict::Missing(vec!["Zendesk".into()])]);
        assert_eq!(verdicts("I speak Spanish. [4]"), [Verdict::Missing(vec!["Spanish".into()])]);
        // Words that only the interviewer said.
        assert_eq!(verdicts("I have 10 years of experience. [1]"), [Verdict::Missing(vec!["10".into()])]);
        assert_eq!(verdicts("I have used Salesforce at work. [4]"), [Verdict::Missing(vec!["Salesforce".into()])]);
        assert_eq!(verdicts("I am a natural leader."), [Verdict::Unsourced]);
        assert_eq!(verdicts("I led a team. [9]"), [Verdict::Unsourced]);
    }

    #[test]
    fn a_missing_fact_is_said() {
        let a = check("NO FACT\nI haven't managed a team yet. I did handle 60 calls a day [1].", &facts(), "Mara");
        assert!(a.no_fact);
        assert_eq!(
            a.sentences.iter().map(|s| s.verdict.clone()).collect::<Vec<_>>(),
            [Verdict::Unsourced, Verdict::Backed]
        );
        assert_eq!(a.sentences[0].text, "I haven't managed a team yet.");
    }
}
