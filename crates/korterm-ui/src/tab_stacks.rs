//! Window-local tab stacks keyed by stable runtime tab identities.

use std::collections::HashSet;

/// `Outside` differs from keyboard creation, which inherits the selected stack.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum NewTabTarget {
    #[default]
    Inherit,
    Outside,
    Stack(u64),
}

impl NewTabTarget {
    pub fn from_row(stack: Option<u64>) -> Self {
        stack.map_or(Self::Outside, Self::Stack)
    }

    /// The outer option rejects a stale or foreign stack before spawning a shell.
    pub fn resolve(self, store: &StackStore, tabs: &[u64], active: usize) -> Option<Option<u64>> {
        match self {
            Self::Inherit => Some(tabs.get(active).and_then(|tab| store.stack_of(*tab))),
            Self::Outside => Some(None),
            Self::Stack(id) => store.get(id).and_then(|stack| {
                stack
                    .members
                    .iter()
                    .all(|tab| tabs.contains(tab))
                    .then_some(Some(id))
            }),
        }
    }
}

/// Returns old indices in their new order without changing membership or metadata.
pub(crate) fn relocation_plan(
    tabs: &[u64],
    members: &[u64],
    boundary: usize,
) -> Option<Vec<usize>> {
    if boundary > tabs.len() || members.len() < 2 {
        return None;
    }
    let selected: Vec<_> = tabs
        .iter()
        .enumerate()
        .filter_map(|(index, tab)| members.contains(tab).then_some(index))
        .collect();
    if selected.len() != members.len() {
        return None;
    }
    let insertion = boundary - selected.iter().filter(|index| **index < boundary).count();
    let mut order: Vec<_> = (0..tabs.len())
        .filter(|index| !selected.contains(index))
        .collect();
    order.splice(insertion..insertion, selected);
    (!order.iter().copied().eq(0..tabs.len())).then_some(order)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Stack {
    pub id: u64,
    pub name: String,
    pub color: String,
    pub ssh_group: Option<String>,
    pub members: Vec<u64>,
    pub last_active: u64,
}

#[derive(Default, Debug)]
pub(crate) struct StackStore {
    pub stacks: Vec<Stack>,
    next_id: u64,
}

impl StackStore {
    pub fn stack_for(&self, tab: u64) -> Option<&Stack> {
        self.stack_of(tab).and_then(|id| self.get(id))
    }
    pub fn load(&mut self, stacks: Vec<Stack>) {
        self.next_id = stacks
            .iter()
            .map(|stack| stack.id)
            .max()
            .map_or(0, |id| id.saturating_add(1));
        self.stacks = stacks;
        self.clean();
    }
    pub fn get(&self, id: u64) -> Option<&Stack> {
        self.stacks.iter().find(|stack| stack.id == id)
    }

    pub fn get_mut(&mut self, id: u64) -> Option<&mut Stack> {
        self.stacks.iter_mut().find(|stack| stack.id == id)
    }

    pub fn stack_of(&self, tab: u64) -> Option<u64> {
        self.stacks
            .iter()
            .find(|stack| stack.members.contains(&tab))
            .map(|stack| stack.id)
    }

    pub fn create(
        &mut self,
        members: Vec<u64>,
        name: String,
        color: String,
        ssh_group: Option<String>,
    ) -> Option<u64> {
        let mut seen = HashSet::new();
        let members: Vec<_> = members.into_iter().filter(|id| seen.insert(*id)).collect();
        if members.len() < 2 {
            return None;
        }
        for &tab in &members {
            self.detach(tab);
        }
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .expect("stack identity exhausted");
        let last_active = members[0];
        self.stacks.push(Stack {
            id,
            name,
            color,
            ssh_group,
            members,
            last_active,
        });
        Some(id)
    }

    pub fn add(&mut self, id: u64, tab: u64) -> bool {
        if self.get(id).is_none() {
            return false;
        }
        if self.stack_of(tab) != Some(id) {
            self.detach(tab);
            self.get_mut(id).unwrap().members.push(tab);
        }
        self.activate(tab);
        true
    }

    pub fn activate(&mut self, tab: u64) {
        if let Some(id) = self.stack_of(tab) {
            self.get_mut(id).unwrap().last_active = tab;
        }
    }

    pub fn dissolve(&mut self, id: u64) {
        self.stacks.retain(|stack| stack.id != id);
    }

    pub fn detach(&mut self, tab: u64) {
        for stack in &mut self.stacks {
            stack.members.retain(|id| *id != tab);
        }
        self.clean();
    }

    /// Reconciles membership and order against each spatial area's real tab order.
    pub fn prune(&mut self, areas: &[Vec<u64>]) {
        for stack in &mut self.stacks {
            // The area that holds most of the stack keeps it; the first one wins a tie.
            let held =
                |area: &&Vec<u64>| area.iter().filter(|id| stack.members.contains(id)).count();
            let area = areas.iter().filter(|area| held(area) > 0).fold(
                None,
                |best: Option<&Vec<u64>>, area| match best {
                    Some(best) if held(&best) >= held(&area) => Some(best),
                    _ => Some(area),
                },
            );
            stack.members = area
                .map(|area| {
                    area.iter()
                        .copied()
                        .filter(|id| stack.members.contains(id))
                        .collect()
                })
                .unwrap_or_default();
        }
        self.clean();
    }

    fn clean(&mut self) {
        self.stacks.retain(|stack| stack.members.len() > 1);
        for stack in &mut self.stacks {
            if !stack.members.contains(&stack.last_active) {
                stack.last_active = stack.members[0];
            }
        }
    }

    /// Top-row real indices and optional stack identities.
    pub fn top_row(&self, tabs: &[u64]) -> Vec<(usize, Option<u64>)> {
        let mut seen = HashSet::new();
        tabs.iter()
            .enumerate()
            .filter_map(|(index, tab)| {
                let Some(id) = self.stack_of(*tab) else {
                    return Some((index, None));
                };
                if !seen.insert(id) {
                    return None;
                }
                let stack = self.get(id).unwrap();
                let representative = tabs
                    .iter()
                    .position(|tab| *tab == stack.last_active)
                    .unwrap_or(index);
                Some((representative, Some(id)))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(store: &mut StackStore) -> u64 {
        store
            .create(
                vec![1, 2],
                "Servers".into(),
                "#88c0d0".into(),
                Some("prod".into()),
            )
            .unwrap()
    }

    #[test]
    fn singleton_dissolves_and_identity_is_not_reused() {
        let mut store = StackStore::default();
        let id = pair(&mut store);
        store.detach(1);
        assert_eq!(store.stack_of(2), None);
        assert!(pair(&mut store) > id);
    }

    #[test]
    fn membership_move_dissolves_source() {
        let mut store = StackStore::default();
        let first = pair(&mut store);
        let second = store
            .create(vec![3, 4], String::new(), String::new(), None)
            .unwrap();
        assert!(store.add(second, 2));
        assert!(store.get(first).is_none());
        assert_eq!(store.stack_of(1), None);
        assert_eq!(store.stack_of(2), Some(second));
    }

    #[test]
    fn prune_preserves_area_and_real_order() {
        let mut store = StackStore::default();
        let id = pair(&mut store);
        store.add(id, 3);
        store.prune(&[vec![3, 2, 9], vec![1]]);
        assert_eq!(store.get(id).unwrap().members, vec![3, 2]);
        store.prune(&[vec![3], vec![2]]);
        assert!(store.stacks.is_empty());
    }

    #[test]
    fn prune_keeps_the_stack_in_the_area_that_holds_most_of_it() {
        let mut store = StackStore::default();
        let id = pair(&mut store);
        store.add(id, 3);
        store.prune(&[vec![3], vec![1, 2]]);
        assert_eq!(store.get(id).unwrap().members, vec![1, 2]);
    }

    #[test]
    fn representative_remembers_selection_and_top_position() {
        let mut store = StackStore::default();
        let id = pair(&mut store);
        store.activate(2);
        assert_eq!(store.top_row(&[1, 9, 2]), vec![(2, Some(id)), (1, None)]);
        store.prune(&[vec![9, 2, 1]]);
        assert_eq!(store.get(id).unwrap().members, vec![2, 1]);
        assert_eq!(store.top_row(&[9, 2, 1]), vec![(0, None), (1, Some(id))]);
    }

    #[test]
    fn load_preserves_metadata_and_next_identity() {
        let mut store = StackStore::default();
        let id = pair(&mut store);
        let saved = store.stacks.clone();
        let mut loaded = StackStore::default();
        loaded.load(saved.clone());
        assert_eq!(loaded.stack_for(2), saved.first());
        let next = loaded
            .create(vec![8, 9], "Local".into(), "#ffffff".into(), None)
            .unwrap();
        assert!(next > id);
        loaded.dissolve(id);
        assert_eq!(loaded.stack_of(1), None);
    }

    #[test]
    fn invalid_create_and_add_do_not_detach_existing_members() {
        let mut store = StackStore::default();
        let id = pair(&mut store);
        assert_eq!(
            store.create(vec![1, 1], String::new(), String::new(), None),
            None
        );
        assert!(!store.add(999, 1));
        assert_eq!(store.stack_of(1), Some(id));
        store.add(id, 1);
        assert_eq!(store.get(id).unwrap().members, vec![1, 2]);
    }

    #[test]
    fn row_creation_distinguishes_outside_stack_and_keyboard_inheritance() {
        let mut store = StackStore::default();
        let stack = pair(&mut store);
        let tabs = [1, 9, 2];
        assert_eq!(
            NewTabTarget::from_row(None).resolve(&store, &tabs, 0),
            Some(None)
        );
        assert_eq!(
            NewTabTarget::from_row(Some(stack)).resolve(&store, &tabs, 1),
            Some(Some(stack))
        );
        assert_eq!(
            NewTabTarget::Inherit.resolve(&store, &tabs, 2),
            Some(Some(stack))
        );
        assert_eq!(NewTabTarget::Inherit.resolve(&store, &tabs, 1), Some(None));
        assert_eq!(NewTabTarget::Stack(stack).resolve(&store, &[8, 9], 0), None);
        assert_eq!(NewTabTarget::Stack(stack).resolve(&store, &[1, 9], 0), None);
        store.dissolve(stack);
        assert_eq!(NewTabTarget::Stack(stack).resolve(&store, &tabs, 0), None);
    }

    fn relocated(tabs: &[u64], members: &[u64], boundary: usize) -> Vec<u64> {
        relocation_plan(tabs, members, boundary)
            .unwrap()
            .into_iter()
            .map(|index| tabs[index])
            .collect()
    }

    #[test]
    fn stack_relocation_respects_raw_before_and_after_boundaries() {
        let tabs = [8, 1, 2, 9, 10];
        assert_eq!(relocated(&tabs, &[1, 2], 0), [1, 2, 8, 9, 10]);
        assert_eq!(relocated(&tabs, &[1, 2], 4), [8, 9, 1, 2, 10]);
        assert_eq!(relocated(&tabs, &[1, 2], 5), [8, 9, 10, 1, 2]);
        for boundary in 1..=3 {
            assert_eq!(relocation_plan(&tabs, &[1, 2], boundary), None);
        }
    }

    #[test]
    fn scattered_stack_moves_in_raw_order_and_preserves_neighbors_and_metadata() {
        let mut store = StackStore::default();
        let stack = pair(&mut store);
        store.add(stack, 3);
        store.activate(2);
        let neighbor = store
            .create(vec![8, 9], "Other".into(), "#ffffff".into(), None)
            .unwrap();
        let tabs = [8, 3, 9, 1, 2, 10];
        store.prune(&[tabs.to_vec()]);
        let saved = store.stacks.clone();
        let active_id = 2;
        let order = relocation_plan(&tabs, &store.get(stack).unwrap().members, 6).unwrap();
        let active_index = order
            .iter()
            .position(|index| tabs[*index] == active_id)
            .unwrap();
        let moved: Vec<_> = order.into_iter().map(|index| tabs[index]).collect();
        assert_eq!(moved, [8, 9, 10, 3, 1, 2]);
        assert_eq!(moved[active_index], active_id);
        store.prune(&[moved]);
        assert_eq!(store.stacks, saved);
        assert_eq!(store.stacks.len(), 2);
        assert_eq!(store.get(neighbor).unwrap().members, [8, 9]);
        assert_eq!(relocated(&tabs, &[3, 1, 2], 3), [8, 9, 3, 1, 2, 10]);
    }

    #[test]
    fn scattered_stack_can_move_after_an_interleaved_top_row_tab() {
        let mut store = StackStore::default();
        let stack = pair(&mut store);
        let tabs = [1, 8, 2, 9];
        assert_eq!(
            store.top_row(&tabs),
            [(0, Some(stack)), (1, None), (3, None)]
        );
        let moved = relocated(&tabs, &[1, 2], 3);
        assert_eq!(moved, [8, 1, 2, 9]);
        assert_eq!(
            store.top_row(&moved),
            [(0, None), (1, Some(stack)), (3, None)]
        );
        assert_eq!(store.get(stack).unwrap().members, [1, 2]);
        assert_eq!(store.stacks.len(), 1);
    }

    #[test]
    fn invalid_stack_relocation_does_not_produce_a_plan() {
        let tabs = [8, 1, 9, 2];
        assert_eq!(relocation_plan(&tabs, &[1, 99], 0), None);
        assert_eq!(relocation_plan(&tabs, &[1], 0), None);
        assert_eq!(relocation_plan(&tabs, &[1, 2], 5), None);
    }
}
