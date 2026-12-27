//! Just enough English to compare a question with a fact.

const SMALL: &str = "a about all also am an and any are as at be been being but by can could did do does doing done each ever every for from \
    get give go had has have having he her here him his how i if in into is it its just know let like make many me more most much my no not \
    now of off on once one only or other our out over own please really right say she so some something such tell than that the their them \
    then there these they thing things this those through time to too up us very want was we well were what when where which while who why \
    will with work worked working would yes you your";

/// Words an interviewer uses for the same idea.
const ALIKE: &[&[&str]] = &[
    &["angry", "upset", "furious", "difficult", "frustrated", "unhappy", "complaint"],
    &["customer", "client", "caller"],
    &["lead", "manage", "supervise", "team"],
    &["mistake", "fail", "failure", "wrong", "error"],
    &["language", "bilingual", "spanish", "english"],
    &["tool", "software", "program", "system", "crm"],
    &["improve", "better", "reduce", "increase", "result", "achievement", "proud"],
    &["build", "built", "create", "made", "project"],
];

pub fn stem(word: &str) -> String {
    let w = word.to_lowercase();
    let w = w.trim_end_matches("'s");
    for end in ["ing", "ies", "ed", "es", "s"] {
        if let Some(root) = w.strip_suffix(end).filter(|r| r.len() >= 4) {
            return if end == "ies" {
                format!("{root}y")
            } else {
                root.trim_end_matches('e').to_string()
            };
        }
    }
    w.trim_end_matches('e').to_string()
}

pub fn split(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '%')).filter(|w| !w.is_empty())
}

/// The words of a text that say what it is about.
pub fn meaning(text: &str) -> Vec<String> {
    split(text)
        .map(str::to_lowercase)
        .filter(|w| w.len() > 1 && !SMALL.split_whitespace().any(|s| s == w))
        .map(|w| {
            let word = stem(&w);
            ALIKE
                .iter()
                .find(|group| group.iter().any(|g| stem(g) == word))
                .map_or(word, |group| stem(group[0]))
        })
        .collect()
}

/// "three", "3" and "3rd" are the same number, and "60%" is "60".
pub fn number(word: &str) -> Option<String> {
    const NAMES: [&str; 21] = [
        "zero",
        "one",
        "two",
        "three",
        "four",
        "five",
        "six",
        "seven",
        "eight",
        "nine",
        "ten",
        "eleven",
        "twelve",
        "thirteen",
        "fourteen",
        "fifteen",
        "sixteen",
        "seventeen",
        "eighteen",
        "nineteen",
        "twenty",
    ];
    let word = word.to_lowercase();
    if let Some(n) = NAMES.iter().position(|n| *n == word) {
        return Some(n.to_string());
    }
    let more = [
        ("thirty", 30),
        ("forty", 40),
        ("fifty", 50),
        ("sixty", 60),
        ("seventy", 70),
        ("eighty", 80),
        ("ninety", 90),
        ("hundred", 100),
        ("thousand", 1000),
        ("twice", 2),
    ];
    if let Some((_, n)) = more.iter().find(|(name, _)| *name == word) {
        return Some(n.to_string());
    }
    let digits: String = word.chars().filter(char::is_ascii_digit).collect();
    (word.starts_with(|c: char| c.is_ascii_digit())).then_some(digits)
}

/// Whether a line sounds like something that wants an answer. Captions have no
/// question marks, so this looks at the words.
pub fn is_question(line: &str) -> bool {
    let words: Vec<String> = split(line).map(str::to_lowercase).collect();
    let text = format!(" {} ", words.join(" "));
    let asks = [
        " tell me ",
        " tell us ",
        " walk me ",
        " walk us ",
        " describe ",
        " talk about ",
        " give me an ",
        " give us an ",
        " can you ",
        " could you ",
        " would you ",
        " do you ",
        " have you ",
        " did you ",
        " are you ",
        " were you ",
        " will you ",
        " what ",
        " why ",
        " how ",
        " what's ",
        " when did ",
        " where did ",
        " who did ",
        " which ",
        " your experience ",
        " share ",
    ];
    let polite = [
        " how are you ",
        " can you hear ",
        " can you see ",
        " do you hear ",
        " how's it going ",
        " how is it going ",
    ];
    words.len() >= 3
        && (line.trim_end().ends_with('?') || asks.iter().any(|a| text.contains(a)))
        && !(words.len() < 9 && polite.iter().any(|p| text.contains(p)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_are_told_from_talk() {
        for yes in [
            "Tell me about a time you dealt with an angry customer",
            "So why should we hire you",
            "Great and what tools have you used",
            "Do you speak Spanish",
        ] {
            assert!(is_question(yes), "{yes}");
        }
        for no in [
            "Hi thanks for joining us today",
            "Can you hear me",
            "That makes sense",
            "Hi Mara how are you today",
            "We are a small team in Denver",
        ] {
            assert!(!is_question(no), "{no}");
        }
    }

    #[test]
    fn numbers_match_however_they_are_written() {
        assert_eq!(number("Three"), number("3"));
        assert_eq!(number("60%"), number("sixty"));
        assert_eq!(number("2,000"), Some("2000".into()));
        assert_eq!(number("calls"), None);
    }
}
