//! The facts as a graph, in the format of graphify.
//!
//! Finding facts here takes less than a millisecond, so they are on screen
//! before Claude has read the question.

use crate::{
    profile::{Fact, Profile},
    words::{meaning, stem},
    Result,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

pub struct Graph {
    facts: Vec<Fact>,
    /// The words of each fact, with how much each says about it.
    words: Vec<HashMap<String, f32>>,
}

impl Graph {
    pub fn new(facts: &[Fact]) -> Graph {
        let mut words: Vec<HashMap<String, f32>> = facts
            .iter()
            .map(|f| {
                let mut words = HashMap::new();
                for (text, weight) in [(f.about.as_str(), 0.5), (f.text.as_str(), 1.0), (&f.tags.join(" "), 2.0)] {
                    for word in meaning(text) {
                        let w = words.entry(word).or_insert(0.0f32);
                        *w = w.max(weight);
                    }
                }
                words
            })
            .collect();
        // A word that many facts share says less about each.
        let mut seen: HashMap<String, f32> = HashMap::new();
        words.iter().flat_map(|w| w.keys()).for_each(|w| *seen.entry(w.clone()).or_default() += 1.0);
        for fact in &mut words {
            fact.iter_mut()
                .for_each(|(word, weight)| *weight *= (1.0 + facts.len() as f32 / seen[word]).ln());
        }
        Graph { facts: facts.to_vec(), words }
    }

    /// The facts closest to a question, best first. A fact also counts a
    /// little when one that shares its topic fits.
    pub fn near(&self, question: &str, most: usize) -> Vec<&Fact> {
        let asked: HashSet<String> = meaning(question).into_iter().collect();
        let direct: Vec<f32> = self.words.iter().map(|w| asked.iter().filter_map(|a| w.get(a)).sum()).collect();
        let shares = |a: &Fact, b: &Fact| a.number != b.number && a.tags.iter().any(|t| b.tags.contains(t));
        let mut found: Vec<(f32, &Fact)> = self
            .facts
            .iter()
            .zip(&direct)
            .map(|(f, own)| {
                let linked = self
                    .facts
                    .iter()
                    .zip(&direct)
                    .filter(|(g, _)| shares(f, g))
                    .map(|(_, s)| *s)
                    .fold(0.0, f32::max);
                (own + linked * 0.3, f)
            })
            .filter(|(score, _)| *score > 0.0)
            .collect();
        found.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.number.cmp(&b.1.number)));
        let best = found.first().map_or(0.0, |f| f.0);
        found.into_iter().take_while(|f| f.0 >= best * 0.35).take(most).map(|f| f.1).collect()
    }
}

/// The profile as a `graph.json` that graphify can read.
pub fn export(profile: &Profile) -> Value {
    let mut nodes: BTreeMap<String, Value> = BTreeMap::new();
    let mut links = vec![];
    let id = |kind: &str, text: &str| format!("{kind}_{}", text.to_lowercase().replace(|c: char| !c.is_alphanumeric(), "_"));
    let person = id("person", &profile.name);
    for f in &profile.facts {
        let at = format!("L{}", f.line);
        let mut node = |id: &str, label: &str| {
            nodes.entry(id.to_string()).or_insert_with(|| {
                json!({"id": id, "label": label, "norm_label": label.to_lowercase(), "file_type": "document",
                       "source_file": f.file, "source_location": at, "community": 0})
            });
        };
        let (fact, about) = (format!("fact_{}", f.number), id("about", &f.about));
        node(&person, if profile.name.is_empty() { "Me" } else { &profile.name });
        node(&about, &f.about);
        node(&fact, &f.text);
        let mut link = |source: &str, target: &str, relation: &str| {
            links.push(json!({"source": source, "target": target, "relation": relation, "confidence": "EXTRACTED",
                              "confidence_score": 1.0, "source_file": f.file, "source_location": at, "weight": 1.0}));
        };
        link(&about, &fact, "contains");
        for tag in &f.tags {
            let topic = id("topic", tag);
            node(&topic, tag);
            link(&fact, &topic, "about");
        }
    }
    let sections: BTreeMap<_, _> = profile.facts.iter().map(|f| (id("about", &f.about), f)).collect();
    for (about, f) in sections {
        links.push(json!({"source": person, "target": about, "relation": "did", "confidence": "EXTRACTED",
                          "confidence_score": 1.0, "source_file": f.file, "source_location": "L1", "weight": 1.0}));
    }
    json!({"directed": true, "multigraph": false, "graph": {}, "nodes": nodes.into_values().collect::<Vec<_>>(), "links": links, "hyperedges": []})
}

/// A graph graphify made of a project. It can be large, so only what a
/// question touches is used.
pub struct Project {
    labels: HashMap<String, (String, String)>,
    index: HashMap<String, Vec<String>>,
    links: HashMap<String, Vec<(String, String)>>,
}

impl Project {
    pub fn read(path: &std::path::Path) -> Result<Project> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("cannot read the graph {}: {e}", path.display()))?;
        let graph: Value = serde_json::from_str(&text).map_err(|_| format!("{} is not a graph made by graphify", path.display()))?;
        let text = |v: &Value, key: &str| v[key].as_str().unwrap_or_default().to_string();
        let mut project = Project {
            labels: HashMap::new(),
            index: HashMap::new(),
            links: HashMap::new(),
        };
        for node in graph["nodes"].as_array().ok_or("the graph has no nodes")? {
            let (id, label) = (text(node, "id"), text(node, "label"));
            for word in meaning(&label) {
                project.index.entry(word).or_default().push(id.clone());
            }
            project.labels.insert(id, (label, text(node, "source_file")));
        }
        for link in graph["links"].as_array().or(graph["edges"].as_array()).into_iter().flatten() {
            project
                .links
                .entry(text(link, "source"))
                .or_default()
                .push((text(link, "relation"), text(link, "target")));
        }
        Ok(project)
    }

    /// Short lines such as "Handler (server.py): calls answer, allowed".
    pub fn near(&self, question: &str, most: usize) -> Vec<String> {
        let mut score: HashMap<&String, f32> = HashMap::new();
        for word in meaning(question).into_iter().collect::<HashSet<_>>() {
            let Some(ids) = self.index.get(&word) else { continue };
            ids.iter()
                .for_each(|id| *score.entry(id).or_default() += (1.0 + self.labels.len() as f32 / ids.len() as f32).ln());
        }
        let mut found: Vec<_> = score.into_iter().collect();
        let ties = |id: &String| self.links.get(id).map_or(0, Vec::len);
        found.sort_by(|a, b| b.1.total_cmp(&a.1).then(ties(b.0).cmp(&ties(a.0))).then(a.0.cmp(b.0)));
        found
            .into_iter()
            .take(most)
            .map(|(id, _)| {
                let (label, file) = &self.labels[id];
                let around: Vec<String> = self
                    .links
                    .get(id)
                    .into_iter()
                    .flatten()
                    .take(4)
                    .filter_map(|(how, to)| Some(format!("{how} {}", self.labels.get(to)?.0)))
                    .collect();
                format!("{label} ({file}){}{}", if around.is_empty() { "" } else { ": " }, around.join(", "))
            })
            .collect()
    }
}

/// Two words mean the same here when their stems match.
pub fn same(a: &str, b: &str) -> bool {
    stem(a) == stem(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mara() -> Profile {
        Profile::read(std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/examples/mara/work.me"))).unwrap()
    }

    #[test]
    fn the_right_fact_is_found() {
        let graph = Graph::new(&mara().facts);
        for (question, fact) in [
            ("tell me about a time you dealt with an upset client", 2),
            ("what software do you know", 7),
            ("tell me about a time you failed", 4),
            ("are you bilingual", 6),
            ("have you trained anyone", 5),
        ] {
            assert!(graph.near(question, 3).iter().any(|f| f.number == fact), "{question}");
        }
        assert!(graph.near("what is your favorite food", 3).is_empty());
    }

    #[test]
    fn a_saved_graph_can_be_read_back() {
        let file = std::env::temp_dir().join(format!("backstory-test-{}.json", std::process::id()));
        std::fs::write(&file, export(&mara()).to_string()).unwrap();
        let project = Project::read(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(project.near("which spreadsheet did you build", 3)[0].contains("spreadsheet"));
        assert!(project.near("zebra", 3).is_empty());
    }
}
