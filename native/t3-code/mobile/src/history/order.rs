use super::{Error, Row, Scoped};
use std::collections::{HashMap, HashSet};

/// Index into the host's latest visible rows or into the page as received.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Current(usize),
    Page(usize),
}

/// Contiguous history can overlap live rows. Put each new group immediately before
/// the next shared row, preferring the current version on every shared identifier.
pub(super) fn interleave(
    current: &[Scoped<'_, &str>],
    page: &[Scoped<'_, Row<'_>>],
) -> Result<Vec<Slot>, Error> {
    let mut held = HashMap::new();
    for (i, row) in current.iter().enumerate() {
        if row.value.is_empty() || held.insert(row.value, i).is_some() {
            return Err(Error::Invalid);
        }
    }
    let mut shared = HashSet::new();
    let mut incoming = Vec::new();
    for (i, row) in page.iter().enumerate() {
        let id = row.value.id;
        if id.is_empty() {
            return Err(Error::Invalid);
        }
        if (row.value.eligible || held.contains_key(id)) && shared.insert(id) {
            incoming.push(held.get(id).copied().map_or(Slot::Page(i), Slot::Current));
        }
    }
    let mut output = Vec::new();
    let mut pending = Vec::new();
    let mut position = 0;
    for item in incoming {
        if let Slot::Current(i) = item {
            while position <= i {
                if !shared.contains(current[position].value) {
                    output.push(Slot::Current(position));
                }
                position += 1;
            }
            output.append(&mut pending);
            output.push(item);
        } else {
            pending.push(item);
        }
    }
    output.append(&mut pending);
    output.extend(
        (position..current.len())
            .filter(|&i| !shared.contains(current[i].value))
            .map(Slot::Current),
    );
    Ok(output)
}
