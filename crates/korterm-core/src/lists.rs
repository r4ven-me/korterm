//! A small helper for ordered, named lists: groups of SSH hosts (`korterm-ssh`), groups of
//! quick commands (`korterm-quick`), and anything else that keeps a `Vec<T>` in display order,
//! each item found by its name.

/// Moves the item named `name` next to the item named `target`: just before it, or just after
/// when `after` is true. Does nothing when either name is missing, or they are the same.
pub fn reorder_by_name<T>(
    items: &mut Vec<T>,
    name: &str,
    target: &str,
    after: bool,
    name_of: impl Fn(&T) -> &str,
) {
    if name == target {
        return;
    }
    let Some(from) = items.iter().position(|item| name_of(item) == name) else {
        return;
    };
    let item = items.remove(from);
    let Some(mut to) = items.iter().position(|item| name_of(item) == target) else {
        // `target` turned out to be missing: put `name` back where it was.
        items.insert(from, item);
        return;
    };
    if after {
        to += 1;
    }
    items.insert(to, item);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(items: &[&str]) -> Vec<String> {
        let mut items: Vec<String> = items.iter().map(|s| s.to_string()).collect();
        items.shrink_to_fit();
        items
    }

    #[test]
    fn moves_an_item_next_to_another() {
        let mut items = names(&["a", "b", "c"]);
        reorder_by_name(&mut items, "c", "a", false, String::as_str);
        assert_eq!(items, names(&["c", "a", "b"]));
        reorder_by_name(&mut items, "c", "a", true, String::as_str);
        assert_eq!(items, names(&["a", "c", "b"]));
    }

    #[test]
    fn next_to_itself_or_a_missing_name_does_nothing() {
        let mut items = names(&["a", "b"]);
        reorder_by_name(&mut items, "a", "a", false, String::as_str);
        assert_eq!(items, names(&["a", "b"]));
        reorder_by_name(&mut items, "a", "nope", false, String::as_str);
        assert_eq!(items, names(&["a", "b"]));
        reorder_by_name(&mut items, "nope", "b", false, String::as_str);
        assert_eq!(items, names(&["a", "b"]));
    }
}
