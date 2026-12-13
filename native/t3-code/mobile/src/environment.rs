use std::collections::HashSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    Direct,
    Connect,
}

/// Display state from a saved connection, never credentials or a transport endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Environment {
    pub id: String,
    pub source: Source,
    pub enabled: bool,
    pub cache_read: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Sections<'a> {
    pub direct: Vec<&'a Environment>,
    pub connect: Vec<&'a Environment>,
    pub available_connect: Vec<&'a str>,
}

/// Preserve catalog order. A direct record with the same ID is not a saved relay.
pub fn sections<'a>(saved: &'a [Environment], offered: Option<&'a [String]>) -> Sections<'a> {
    let (direct, connect): (Vec<_>, Vec<_>) =
        saved.iter().partition(|env| env.source == Source::Direct);
    let linked: HashSet<_> = connect.iter().map(|env| env.id.as_str()).collect();
    let available_connect = offered
        .unwrap_or_default()
        .iter()
        .map(String::as_str)
        .filter(|id| !linked.contains(id))
        .collect();
    Sections {
        direct,
        connect,
        available_connect,
    }
}
