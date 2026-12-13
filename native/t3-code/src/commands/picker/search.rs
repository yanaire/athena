//! Desktop palette only. Rank already eligible rows; don't expand aliases,
//! fetch providers, or change the stored selection as a side effect of search.
use super::{HashSet, Item, Value, rows, s};

fn normalized(value: &str) -> String {
    // No NFC table on this path. Canonically decomposed inputs can still differ.
    value.trim().to_lowercase()
}

// v0.1.15 packages/shared/src/searchRanking.ts, ignorePosition=true.
fn token_score(field: &str, token: &str) -> Option<i64> {
    if field == token {
        return Some(0);
    }
    if field.starts_with(token) {
        return Some(2);
    }
    if field.contains(token) {
        if field
            .match_indices([' ', '-', '_', '/'])
            .any(|(i, _)| field[i + 1..].starts_with(token))
        {
            return Some(4);
        }
        return Some(6);
    }
    // One greedy scan, not edit distance or permutation search. JavaScript
    // counts UTF-16 units. The gap and span penalties use the same skipped units.
    if token.encode_utf16().take(3).count() < 3 {
        return None;
    }
    let mut chars = field.chars();
    let mut gaps = 0;
    for (i, wanted) in token.chars().enumerate() {
        loop {
            let c = chars.next()?;
            if c == wanted {
                break;
            }
            if i != 0 {
                gaps += c.len_utf16() as i64;
            }
        }
    }
    Some(100 + 4 * gaps)
}

// v0.1.15 packages/client-runtime/src/modelSearch.ts. Tokens may span
// different fields of a *single* row, but all of them have to match.
fn score(item: &Item<'_>, tokens: &[&str], favorite: bool) -> Option<i64> {
    let mut fields = vec![normalized(&item.name)];
    for field in [item.short, item.sub, item.driver, item.label] {
        if !field.is_empty() {
            fields.push(normalized(field));
        }
    }
    if fields[0].split_whitespace().eq(tokens.iter().copied())
        || (!item.short.is_empty() && fields[1].split_whitespace().eq(tokens.iter().copied()))
    {
        return Some(-1000);
    }
    fields.push(fields.join(" "));
    fields.push(normalized(&item.key.slug));
    // Keep the existing literal lookup for the visible [id] disambiguator.
    // Do not search unshown account IDs, profile paths or authentication data.
    let disambiguator = (item.provider != item.label).then(|| normalized(&item.provider));
    let mut total: i64 = if favorite { -24 } else { 0 };
    for &token in tokens {
        let best = fields
            .iter()
            .enumerate()
            .filter_map(|(i, field)| token_score(field, token).map(|n| n + i as i64 * 10))
            .min()
            .or_else(|| {
                disambiguator
                    .as_ref()
                    .filter(|v| v.contains(token))
                    .map(|_| 80)
            })?;
        total = total.saturating_add(best);
    }
    Some(total)
}

pub(super) fn ranked<'a>(items: Vec<Item<'a>>, config: &Value, query: &str) -> Vec<Item<'a>> {
    let query = normalized(query);
    if query.is_empty() {
        return items;
    }
    // Bound work on a pasted paragraph. Don't silently drop trailing terms.
    const MAX_TERMS: usize = 64;
    let tokens: Vec<_> = query.split_whitespace().take(MAX_TERMS + 1).collect();
    if tokens.len() > MAX_TERMS {
        return vec![];
    }
    let favorites: HashSet<_> = rows(&config["settings"], "favorites")
        .iter()
        .map(|row| (s(row, "provider"), s(row, "model")))
        .collect();
    let mut found: Vec<_> = items
        .into_iter()
        .filter_map(|item| {
            let favorite =
                favorites.contains(&(item.key.instance.as_str(), item.key.slug.as_str()));
            score(&item, &tokens, favorite).map(|rank| (rank, !favorite, item))
        })
        .collect();
    found.sort_by_key(|(rank, unstarred, _)| (*rank, *unstarred));
    found.into_iter().map(|(_, _, item)| item).collect()
}
