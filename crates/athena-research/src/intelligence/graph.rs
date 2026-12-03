//! Citation direction is always citing work -> cited work. Unresolved reference
//! identifiers remain terminal nodes until their metadata joins the library.
use super::{provider::local_id, Library, Origin, Provider};
use crate::discovery::doi;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

#[derive(Debug, Serialize)]
pub struct CitationEdge {
    pub citing: String,
    pub cited: String,
    pub origins: BTreeSet<Origin>,
}

#[derive(Debug, Clone, Copy)]
pub enum Direction {
    Cited,
    Citing,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct RelatedPaper {
    pub paper: String,
    pub co_citations: usize,
    pub shared_references: usize,
}

#[derive(Debug)]
pub struct CitationGraph {
    edges: BTreeMap<(String, String), CitationEdge>,
    outgoing: BTreeMap<String, BTreeSet<String>>,
    incoming: BTreeMap<String, BTreeSet<String>>,
    nodes: BTreeSet<String>,
}

impl CitationGraph {
    pub fn from_library(library: &Library) -> Self {
        let mut graph = Self {
            edges: BTreeMap::new(),
            outgoing: BTreeMap::new(),
            incoming: BTreeMap::new(),
            nodes: library.papers.keys().cloned().collect(),
        };
        for (origin, record) in &library.records {
            let current = &library.aliases[record.identifiers.first().expect("validated identity")];
            let mut add = |alias: String, reversed: bool| {
                let other = library.aliases.get(&alias).unwrap_or(&alias);
                let (from, to) = if reversed {
                    (other, current)
                } else {
                    (current, other)
                };
                if from == to {
                    return;
                }
                graph.nodes.insert(other.clone());
                graph
                    .outgoing
                    .entry(from.clone())
                    .or_default()
                    .insert(to.clone());
                graph
                    .incoming
                    .entry(to.clone())
                    .or_default()
                    .insert(from.clone());
                graph
                    .edges
                    .entry((from.clone(), to.clone()))
                    .or_insert_with(|| CitationEdge {
                        citing: from.clone(),
                        cited: to.clone(),
                        origins: BTreeSet::new(),
                    })
                    .origins
                    .insert(origin.clone());
            };
            let raw = &record.metadata.raw;
            match origin.provider {
                Provider::Crossref => {
                    for entry in raw["reference"].as_array().into_iter().flatten() {
                        if let Some(id) = entry["DOI"].as_str().and_then(doi) {
                            add(format!("doi:{id}"), false);
                        }
                    }
                }
                Provider::OpenAlex => {
                    for id in raw["referenced_works"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|v| v.as_str())
                    {
                        add(local_id(Provider::OpenAlex, id), false);
                    }
                }
                Provider::SemanticScholar => {
                    for (field, reversed) in [("references", false), ("citations", true)] {
                        for entry in raw[field].as_array().into_iter().flatten() {
                            if let Some(id) = entry
                                .pointer("/externalIds/DOI")
                                .and_then(|v| v.as_str())
                                .and_then(doi)
                            {
                                add(format!("doi:{id}"), reversed);
                            } else if let Some(id) = entry["paperId"].as_str() {
                                add(local_id(Provider::SemanticScholar, id), reversed);
                            }
                        }
                    }
                }
                _ => (),
            }
        }
        graph
    }

    pub fn edges(&self) -> impl Iterator<Item = &CitationEdge> {
        self.edges.values()
    }

    fn neighbors(&self, node: &str, direction: Direction) -> impl Iterator<Item = &String> {
        match direction {
            Direction::Cited => &self.outgoing,
            Direction::Citing => &self.incoming,
        }
        .get(node)
        .into_iter()
        .flatten()
    }

    /// Breadth-first discovery order, lexical ties. The seed counts toward the node budget.
    pub fn traverse(
        &self,
        seed: &str,
        direction: Direction,
        max_depth: usize,
        max_nodes: usize,
    ) -> Vec<(String, usize)> {
        if max_nodes == 0 || !self.nodes.contains(seed) {
            return Vec::new();
        }
        let mut found = vec![(seed.to_owned(), 0)];
        let mut seen = BTreeSet::from([seed]);
        let mut queue = VecDeque::from([(seed, 0)]);
        while let Some((node, depth)) = queue.pop_front() {
            if depth == max_depth || found.len() == max_nodes {
                break;
            }
            for neighbor in self.neighbors(node, direction) {
                if seen.insert(neighbor.as_str()) {
                    found.push((neighbor.clone(), depth + 1));
                    queue.push_back((neighbor, depth + 1));
                    if found.len() == max_nodes {
                        break;
                    }
                }
            }
        }
        found
    }

    /// Count distinct shared citing works and distinct shared cited works. Rank
    /// by their sum, then by canonical identifier to resolve ties.
    pub fn related(&self, seed: &str, limit: usize) -> Vec<RelatedPaper> {
        let mut counts = BTreeMap::new();
        for (first, second) in [
            (Direction::Citing, Direction::Cited),
            (Direction::Cited, Direction::Citing),
        ] {
            for shared in self.neighbors(seed, first) {
                for other in self
                    .neighbors(shared, second)
                    .filter(|id| id.as_str() != seed)
                {
                    let row = counts.entry(other).or_insert_with(|| RelatedPaper {
                        paper: other.clone(),
                        co_citations: 0,
                        shared_references: 0,
                    });
                    match first {
                        Direction::Citing => row.co_citations += 1,
                        Direction::Cited => row.shared_references += 1,
                    }
                }
            }
        }
        let mut ranked: Vec<_> = counts.into_values().collect();
        ranked.sort_by_key(|r| {
            (
                std::cmp::Reverse(r.co_citations + r.shared_references),
                r.paper.clone(),
            )
        });
        ranked.truncate(limit);
        ranked
    }
}
