//! Pane layout of one tab: a binary tree whose leaves are pane ids.
//!
//! Pure geometry, no GTK. Rectangles are in device pixels with the origin at the top left.
//! The sessions live elsewhere, keyed by these ids, so the tree can be edited in place.

/// Default width of the divider between two panes, in device pixels.
pub const DIVIDER: f32 = 4.0;
/// Smallest share of a split that a drag may leave to one side.
pub const MIN_RATIO: f32 = 0.1;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }
}

/// A divider between two panes. `index` is the split's position in tree order and
/// identifies the split when its ratio changes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Divider {
    pub index: usize,
    /// Side by side splits have a vertical divider.
    pub vertical: bool,
    pub rect: Rect,
    /// The area the split divides, so a drag position can be turned into a ratio.
    pub parent: Rect,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Leaf(usize),
    Split {
        vertical: bool,
        ratio: f32,
        first: Box<Node>,
        second: Box<Node>,
    },
}

impl Node {
    pub fn leaf(id: usize) -> Self {
        Node::Leaf(id)
    }

    /// Pane ids in tree order, which is the order they are drawn and cycled through.
    pub fn leaves(&self) -> Vec<usize> {
        let mut out = Vec::new();
        self.collect_leaves(&mut out);
        out
    }

    fn collect_leaves(&self, out: &mut Vec<usize>) {
        match self {
            Node::Leaf(id) => out.push(*id),
            Node::Split { first, second, .. } => {
                first.collect_leaves(out);
                second.collect_leaves(out);
            }
        }
    }

    /// Splits pane `target`: it keeps its place as the first child and `new` follows it.
    /// Returns false if there is no such pane.
    pub fn split(&mut self, target: usize, vertical: bool, new: usize) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                *self = Node::Split {
                    vertical,
                    ratio: 0.5,
                    first: Box::new(Node::Leaf(target)),
                    second: Box::new(Node::Leaf(new)),
                };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { first, second, .. } => {
                first.split(target, vertical, new) || second.split(target, vertical, new)
            }
        }
    }

    /// Puts `subtree` beside pane `target` on `side`: the target's place becomes a split whose
    /// halves are the target and the subtree. Returns false if there is no such pane.
    pub fn graft(&mut self, target: usize, side: Side, subtree: Node) -> bool {
        match self {
            Node::Leaf(id) if *id == target => {
                let kept = Box::new(Node::Leaf(target));
                let (first, second) = if side.after() {
                    (kept, Box::new(subtree))
                } else {
                    (Box::new(subtree), kept)
                };
                *self = Node::Split {
                    vertical: side.vertical(),
                    ratio: 0.5,
                    first,
                    second,
                };
                true
            }
            Node::Leaf(_) => false,
            Node::Split { first, second, .. } => {
                first.graft(target, side, subtree.clone()) || second.graft(target, side, subtree)
            }
        }
    }

    /// Removes pane `target`; its sibling takes the place of the split. Returns false if the
    /// pane is not in the tree or is the only pane, since a tab always keeps one pane.
    pub fn remove(&mut self, target: usize) -> bool {
        let Node::Split { first, second, .. } = self else {
            return false;
        };
        let first_is_target = matches!(**first, Node::Leaf(id) if id == target);
        let second_is_target = matches!(**second, Node::Leaf(id) if id == target);
        if first_is_target || second_is_target {
            let sibling = if first_is_target {
                second.clone()
            } else {
                first.clone()
            };
            *self = *sibling;
            return true;
        }
        first.remove(target) || second.remove(target)
    }

    /// Exchanges the places of panes `a` and `b`. Each keeps its id, so the sessions follow.
    pub fn swap(&mut self, a: usize, b: usize) {
        match self {
            Node::Leaf(id) if *id == a => *id = b,
            Node::Leaf(id) if *id == b => *id = a,
            Node::Leaf(_) => {}
            Node::Split { first, second, .. } => {
                first.swap(a, b);
                second.swap(a, b);
            }
        }
    }

    /// Pane rectangles in tree order, and the dividers between them, for an area of `rect`.
    /// `thickness` is the width of each divider in device pixels.
    pub fn layout(&self, rect: Rect, thickness: f32) -> (Vec<(usize, Rect)>, Vec<Divider>) {
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        let mut split_index = 0;
        self.place(rect, thickness, &mut split_index, &mut panes, &mut dividers);
        (panes, dividers)
    }

    fn place(
        &self,
        rect: Rect,
        thickness: f32,
        split_index: &mut usize,
        panes: &mut Vec<(usize, Rect)>,
        dividers: &mut Vec<Divider>,
    ) {
        match self {
            Node::Leaf(id) => panes.push((*id, rect)),
            Node::Split {
                vertical,
                ratio,
                first,
                second,
            } => {
                let index = *split_index;
                *split_index += 1;
                let (a, divider, b) = split_rect(rect, *vertical, *ratio, thickness);
                dividers.push(Divider {
                    index,
                    vertical: *vertical,
                    rect: divider,
                    parent: rect,
                });
                first.place(a, thickness, split_index, panes, dividers);
                second.place(b, thickness, split_index, panes, dividers);
            }
        }
    }

    /// Sets the ratio of split `index`, keeping it within the allowed range.
    pub fn set_ratio(&mut self, index: usize, ratio: f32) {
        let mut counter = 0;
        self.set_ratio_at(index, ratio.clamp(MIN_RATIO, 1.0 - MIN_RATIO), &mut counter);
    }

    /// Makes every leaf occupy the same area, including trees with nested splits.
    pub fn equalize(&mut self) {
        self.equalize_with_leaf_count();
    }

    fn equalize_with_leaf_count(&mut self) -> usize {
        match self {
            Node::Leaf(_) => 1,
            Node::Split {
                ratio,
                first,
                second,
                ..
            } => {
                let first_count = first.equalize_with_leaf_count();
                let second_count = second.equalize_with_leaf_count();
                *ratio = first_count as f32 / (first_count + second_count) as f32;
                first_count + second_count
            }
        }
    }

    fn set_ratio_at(&mut self, index: usize, ratio: f32, counter: &mut usize) -> bool {
        match self {
            Node::Leaf(_) => false,
            Node::Split {
                ratio: current,
                first,
                second,
                ..
            } => {
                if *counter == index {
                    *current = ratio;
                    return true;
                }
                *counter += 1;
                first.set_ratio_at(index, ratio, counter)
                    || second.set_ratio_at(index, ratio, counter)
            }
        }
    }

    /// Smallest extent needed along the axis of a split (`vertical == true` measures width,
    /// `vertical == false` measures height) given minimum extents for each leaf.
    pub fn min_extent(
        &self,
        vertical: bool,
        thickness: f32,
        leaf_min: &impl Fn(usize, bool) -> f32,
    ) -> f32 {
        match self {
            Node::Leaf(id) => {
                let v = leaf_min(*id, vertical);
                if v.is_finite() {
                    v.max(0.0)
                } else {
                    0.0
                }
            }
            Node::Split {
                vertical: split_vertical,
                first,
                second,
                ..
            } => {
                let a = first.min_extent(vertical, thickness, leaf_min);
                let b = second.min_extent(vertical, thickness, leaf_min);
                if *split_vertical == vertical {
                    a + thickness + b
                } else {
                    a.max(b)
                }
            }
        }
    }

    /// Clamps every split ratio top-down so subtrees keep their preferred (or hard) minimum
    /// extents within `rect`.
    pub fn clamp_ratios(
        &mut self,
        rect: Rect,
        thickness: f32,
        pref_min: &impl Fn(usize, bool) -> f32,
        hard_min: &impl Fn(usize, bool) -> f32,
    ) {
        let Node::Split {
            vertical,
            ratio,
            first,
            second,
        } = self
        else {
            return;
        };
        let size = if *vertical { rect.w } else { rect.h };
        let usable = (size - thickness).max(1.0);
        let min_first_pref = first.min_extent(*vertical, thickness, pref_min);
        let min_second_pref = second.min_extent(*vertical, thickness, pref_min);
        let min_first_hard = first.min_extent(*vertical, thickness, hard_min);
        let min_second_hard = second.min_extent(*vertical, thickness, hard_min);
        *ratio = bounded_ratio(
            *ratio,
            usable,
            min_first_pref,
            min_second_pref,
            min_first_hard,
            min_second_hard,
        );
        let (a, _, b) = split_rect(rect, *vertical, *ratio, thickness);
        first.clamp_ratios(a, thickness, pref_min, hard_min);
        second.clamp_ratios(b, thickness, pref_min, hard_min);
    }

    /// Sets split `index` to `raw_ratio` clamped against preferred/hard subtree minimums, and
    /// clamps descendant ratios inside the updated child rectangles.
    #[allow(clippy::too_many_arguments)]
    pub fn clamp_ratio_at(
        &mut self,
        index: usize,
        rect: Rect,
        thickness: f32,
        raw_ratio: f32,
        pref_min: &impl Fn(usize, bool) -> f32,
        hard_min: &impl Fn(usize, bool) -> f32,
    ) -> bool {
        let mut counter = 0;
        self.clamp_ratio_at_inner(
            index,
            rect,
            thickness,
            raw_ratio,
            &mut counter,
            pref_min,
            hard_min,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn clamp_ratio_at_inner(
        &mut self,
        index: usize,
        rect: Rect,
        thickness: f32,
        raw_ratio: f32,
        counter: &mut usize,
        pref_min: &impl Fn(usize, bool) -> f32,
        hard_min: &impl Fn(usize, bool) -> f32,
    ) -> bool {
        match self {
            Node::Leaf(_) => false,
            Node::Split {
                vertical,
                ratio,
                first,
                second,
            } => {
                if *counter == index {
                    let size = if *vertical { rect.w } else { rect.h };
                    let usable = (size - thickness).max(1.0);
                    let min_first_pref = first.min_extent(*vertical, thickness, pref_min);
                    let min_second_pref = second.min_extent(*vertical, thickness, pref_min);
                    let min_first_hard = first.min_extent(*vertical, thickness, hard_min);
                    let min_second_hard = second.min_extent(*vertical, thickness, hard_min);
                    *ratio = bounded_ratio(
                        raw_ratio,
                        usable,
                        min_first_pref,
                        min_second_pref,
                        min_first_hard,
                        min_second_hard,
                    );
                    let (a, _, b) = split_rect(rect, *vertical, *ratio, thickness);
                    first.clamp_ratios(a, thickness, pref_min, hard_min);
                    second.clamp_ratios(b, thickness, pref_min, hard_min);
                    return true;
                }
                *counter += 1;
                let (a, _, b) = split_rect(rect, *vertical, *ratio, thickness);
                first.clamp_ratio_at_inner(
                    index, a, thickness, raw_ratio, counter, pref_min, hard_min,
                ) || second.clamp_ratio_at_inner(
                    index, b, thickness, raw_ratio, counter, pref_min, hard_min,
                )
            }
        }
    }

    #[cfg(test)]
    fn contains(&self, target: usize) -> bool {
        self.leaves().contains(&target)
    }
}

/// An edge of a pane, where a dropped tab is split in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    /// Left and right edges split side by side, so they use a vertical divider.
    pub fn vertical(self) -> bool {
        matches!(self, Side::Left | Side::Right)
    }

    /// The dropped subtree goes second (right or below) rather than first.
    pub fn after(self) -> bool {
        matches!(self, Side::Right | Side::Bottom)
    }

    /// The half of `rect` that the dropped pane will take.
    pub fn half_of(self, rect: Rect) -> Rect {
        match self {
            Side::Left => Rect {
                w: rect.w / 2.0,
                ..rect
            },
            Side::Right => Rect {
                x: rect.x + rect.w / 2.0,
                w: rect.w / 2.0,
                ..rect
            },
            Side::Top => Rect {
                h: rect.h / 2.0,
                ..rect
            },
            Side::Bottom => Rect {
                y: rect.y + rect.h / 2.0,
                h: rect.h / 2.0,
                ..rect
            },
        }
    }
}

/// Share of a pane's width or height, measured from an edge, that counts as that edge. The
/// middle of the pane belongs to no edge, so dropping there does nothing.
pub const EDGE_BAND: f32 = 0.25;

/// The edge of `rect` nearest to the point, or `None` in the middle of the pane. The point is
/// in the same coordinates as `rect`.
pub fn side_at(rect: Rect, x: f32, y: f32) -> Option<Side> {
    if !rect.contains(x, y) || rect.w <= 0.0 || rect.h <= 0.0 {
        return None;
    }
    let left = (x - rect.x) / rect.w;
    let right = (rect.x + rect.w - x) / rect.w;
    let top = (y - rect.y) / rect.h;
    let bottom = (rect.y + rect.h - y) / rect.h;
    let nearest = [
        (left, Side::Left),
        (right, Side::Right),
        (top, Side::Top),
        (bottom, Side::Bottom),
    ]
    .into_iter()
    .min_by(|a, b| a.0.total_cmp(&b.0))?;
    (nearest.0 <= EDGE_BAND).then_some(nearest.1)
}

/// The pane next to pane `id` on `side`, among `panes` as laid out. Of the panes that lie on
/// that side and share some of its edge, the closest wins, then the one sharing most of it.
pub fn neighbor(panes: &[(usize, Rect)], id: usize, side: Side) -> Option<usize> {
    let from = panes.iter().find(|(pane, _)| *pane == id)?.1;
    // Panes are separated by a divider, so touching is judged with a little slack.
    let slack = 0.5;
    let overlap = |a0: f32, a1: f32, b0: f32, b1: f32| (a1.min(b1) - a0.max(b0)).max(0.0);
    panes
        .iter()
        .filter(|(pane, _)| *pane != id)
        .filter_map(|(pane, r)| {
            let (gap, shared) = match side {
                Side::Left => (
                    from.x - (r.x + r.w),
                    overlap(from.y, from.y + from.h, r.y, r.y + r.h),
                ),
                Side::Right => (
                    r.x - (from.x + from.w),
                    overlap(from.y, from.y + from.h, r.y, r.y + r.h),
                ),
                Side::Top => (
                    from.y - (r.y + r.h),
                    overlap(from.x, from.x + from.w, r.x, r.x + r.w),
                ),
                Side::Bottom => (
                    r.y - (from.y + from.h),
                    overlap(from.x, from.x + from.w, r.x, r.x + r.w),
                ),
            };
            (gap >= -slack && shared > 0.0).then_some((*pane, gap, shared))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1).then(b.2.total_cmp(&a.2)))
        .map(|(pane, _, _)| pane)
}

/// Splits `rect` in two around a divider. Returns the first area, the divider and the second.
fn split_rect(rect: Rect, vertical: bool, ratio: f32, thickness: f32) -> (Rect, Rect, Rect) {
    if vertical {
        let usable = (rect.w - thickness).max(0.0);
        let first_w = usable * ratio;
        (
            Rect {
                x: rect.x,
                y: rect.y,
                w: first_w,
                h: rect.h,
            },
            Rect {
                x: rect.x + first_w,
                y: rect.y,
                w: thickness,
                h: rect.h,
            },
            Rect {
                x: rect.x + first_w + thickness,
                y: rect.y,
                w: usable - first_w,
                h: rect.h,
            },
        )
    } else {
        let usable = (rect.h - thickness).max(0.0);
        let first_h = usable * ratio;
        (
            Rect {
                x: rect.x,
                y: rect.y,
                w: rect.w,
                h: first_h,
            },
            Rect {
                x: rect.x,
                y: rect.y + first_h,
                w: rect.w,
                h: thickness,
            },
            Rect {
                x: rect.x,
                y: rect.y + first_h + thickness,
                w: rect.w,
                h: usable - first_h,
            },
        )
    }
}

fn bounded_ratio(
    raw: f32,
    usable: f32,
    min_first_pref: f32,
    min_second_pref: f32,
    min_first_hard: f32,
    min_second_hard: f32,
) -> f32 {
    let raw = if raw.is_finite() { raw } else { 0.5 };
    let usable = if usable.is_finite() {
        usable.max(1.0)
    } else {
        1.0
    };
    let lo_pref = (min_first_pref / usable).clamp(MIN_RATIO, 1.0 - MIN_RATIO);
    let hi_pref = (1.0 - min_second_pref / usable).clamp(MIN_RATIO, 1.0 - MIN_RATIO);
    if lo_pref <= hi_pref {
        return raw.clamp(lo_pref, hi_pref);
    }
    let lo_hard = (min_first_hard / usable).clamp(MIN_RATIO, 1.0 - MIN_RATIO);
    let hi_hard = (1.0 - min_second_hard / usable).clamp(MIN_RATIO, 1.0 - MIN_RATIO);
    if lo_hard <= hi_hard {
        return raw.clamp(lo_hard, hi_hard);
    }
    let total = min_first_hard + min_second_hard;
    if total.is_finite() && total > 0.0 {
        (min_first_hard / total).clamp(MIN_RATIO, 1.0 - MIN_RATIO)
    } else {
        0.5
    }
}

/// The ratio a divider drag at `pointer` (in the same coordinates as `parent`) produces.
pub fn ratio_for_drag(divider: &Divider, pointer_x: f32, pointer_y: f32) -> f32 {
    let parent = divider.parent;
    let (offset, size) = if divider.vertical {
        (pointer_x - parent.x, parent.w)
    } else {
        (pointer_y - parent.y, parent.h)
    };
    let thickness = if divider.vertical {
        divider.rect.w
    } else {
        divider.rect.h
    };
    let usable = (size - thickness).max(1.0);
    let raw = offset / usable;
    let ratio = if raw.is_finite() { raw } else { 0.5 };
    ratio.clamp(MIN_RATIO, 1.0 - MIN_RATIO)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn divider_thickness_comes_from_the_argument() {
        let tree = Node::Split {
            vertical: true,
            ratio: 0.5,
            first: Box::new(Node::Leaf(1)),
            second: Box::new(Node::Leaf(2)),
        };
        let area = Rect {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 50.0,
        };
        let (panes, dividers) = tree.layout(area, 10.0);
        assert_eq!(dividers[0].rect.w, 10.0);
        assert_eq!(panes[0].1.w + panes[1].1.w + 10.0, 100.0);
    }

    const AREA: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 404.0,
        h: 204.0,
    };

    #[test]
    fn a_single_pane_fills_the_area() {
        let (panes, dividers) = Node::leaf(7).layout(AREA, DIVIDER);
        assert_eq!(panes, vec![(7, AREA)]);
        assert!(dividers.is_empty());
    }

    #[test]
    fn splitting_side_by_side_leaves_a_divider_between_the_halves() {
        let mut node = Node::leaf(0);
        assert!(node.split(0, true, 1));
        let (panes, dividers) = node.layout(AREA, DIVIDER);
        assert_eq!(node.leaves(), vec![0, 1]);
        assert_eq!(panes[0].1.w, 200.0);
        assert_eq!(dividers[0].rect.x, 200.0);
        assert_eq!(panes[1].1.x, 204.0);
        assert_eq!(panes[1].1.w, 200.0);
        assert!(dividers[0].vertical);
    }

    #[test]
    fn splitting_top_and_bottom_uses_height() {
        let mut node = Node::leaf(0);
        node.split(0, false, 1);
        let (panes, _) = node.layout(AREA, DIVIDER);
        assert_eq!(panes[0].1.h, 100.0);
        assert_eq!(panes[1].1.y, 104.0);
    }

    #[test]
    fn nested_splits_keep_tree_order_for_dividers() {
        let mut node = Node::leaf(0);
        node.split(0, true, 1);
        node.split(1, false, 2);
        let (_, dividers) = node.layout(AREA, DIVIDER);
        assert_eq!(node.leaves(), vec![0, 1, 2]);
        assert_eq!(
            dividers.iter().map(|d| d.index).collect::<Vec<_>>(),
            vec![0, 1]
        );
        assert!(!dividers[1].vertical);
    }

    #[test]
    fn removing_a_pane_gives_its_space_to_the_sibling() {
        let mut node = Node::leaf(0);
        node.split(0, true, 1);
        assert!(node.remove(0));
        assert_eq!(node, Node::Leaf(1));
    }

    #[test]
    fn the_last_pane_cannot_be_removed() {
        let mut node = Node::leaf(0);
        assert!(!node.remove(0));
        assert!(node.contains(0));
    }

    #[test]
    fn dragging_a_divider_changes_its_ratio_within_limits() {
        let mut node = Node::leaf(0);
        node.split(0, true, 1);
        node.set_ratio(0, 0.25);
        let (panes, _) = node.layout(AREA, DIVIDER);
        assert!((panes[0].1.w - 100.0).abs() < 1e-3);
        node.set_ratio(0, 0.99);
        let (panes, _) = node.layout(AREA, DIVIDER);
        assert!(panes[1].1.w >= AREA.w * MIN_RATIO - DIVIDER);
    }

    #[test]
    fn equalize_gives_nested_panes_equal_area() {
        let mut node = Node::Split {
            vertical: true,
            ratio: 0.5,
            first: Box::new(Node::Leaf(0)),
            second: Box::new(Node::Split {
                vertical: false,
                ratio: 0.5,
                first: Box::new(Node::Leaf(1)),
                second: Box::new(Node::Leaf(2)),
            }),
        };
        node.equalize();
        let (panes, _) = node.layout(AREA, DIVIDER);
        let expected = panes[0].1.w * panes[0].1.h;
        for (_, rect) in panes {
            assert!((rect.w * rect.h - expected).abs() < 1000.0);
        }
    }

    #[test]
    fn side_follows_the_nearest_edge_and_the_middle_is_no_edge() {
        assert_eq!(side_at(AREA, 5.0, 100.0), Some(Side::Left));
        assert_eq!(side_at(AREA, 400.0, 100.0), Some(Side::Right));
        assert_eq!(side_at(AREA, 200.0, 2.0), Some(Side::Top));
        assert_eq!(side_at(AREA, 200.0, 200.0), Some(Side::Bottom));
        assert_eq!(side_at(AREA, 200.0, 100.0), None);
        assert_eq!(side_at(AREA, 500.0, 100.0), None);
    }

    #[test]
    fn the_hint_covers_the_half_the_pane_will_take() {
        let left = Side::Left.half_of(AREA);
        assert_eq!((left.x, left.w), (0.0, 202.0));
        let bottom = Side::Bottom.half_of(AREA);
        assert_eq!((bottom.y, bottom.h), (102.0, 102.0));
    }

    #[test]
    fn drag_position_maps_to_a_ratio() {
        let mut node = Node::leaf(0);
        node.split(0, true, 1);
        let (_, dividers) = node.layout(AREA, DIVIDER);
        let ratio = ratio_for_drag(&dividers[0], 100.0, 0.0);
        assert!((ratio - 100.0 / 400.0).abs() < 1e-3);
        assert_eq!(ratio_for_drag(&dividers[0], -50.0, 0.0), MIN_RATIO);
    }

    fn grid() -> Node {
        // 1 | (2 over 3)
        Node::Split {
            vertical: true,
            ratio: 0.5,
            first: Box::new(Node::Leaf(1)),
            second: Box::new(Node::Split {
                vertical: false,
                ratio: 0.5,
                first: Box::new(Node::Leaf(2)),
                second: Box::new(Node::Leaf(3)),
            }),
        }
    }

    #[test]
    fn neighbor_finds_the_adjacent_pane_on_each_side() {
        let area = Rect {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 100.0,
        };
        let (panes, _) = grid().layout(area, DIVIDER);
        assert_eq!(neighbor(&panes, 1, Side::Right), Some(2));
        assert_eq!(neighbor(&panes, 3, Side::Left), Some(1));
        assert_eq!(neighbor(&panes, 2, Side::Bottom), Some(3));
        assert_eq!(neighbor(&panes, 3, Side::Top), Some(2));
        assert_eq!(neighbor(&panes, 1, Side::Left), None);
        assert_eq!(neighbor(&panes, 1, Side::Top), None);
        assert_eq!(neighbor(&panes, 2, Side::Right), None);
    }

    #[test]
    fn swap_exchanges_places() {
        let mut tree = grid();
        tree.swap(1, 3);
        assert_eq!(tree.leaves(), vec![3, 2, 1]);
    }

    #[test]
    fn clamp_ratio_at_respects_preferred_bounds_for_single_splits() {
        let area = Rect {
            x: 0.0,
            y: 0.0,
            w: 404.0,
            h: 304.0,
        };
        let mut vertical = Node::leaf(0);
        vertical.split(0, true, 1);
        let pref = |_: usize, is_vert: bool| if is_vert { 120.0 } else { 90.0 };
        let hard = |_: usize, is_vert: bool| if is_vert { 80.0 } else { 40.0 };
        assert!(vertical.clamp_ratio_at(0, area, DIVIDER, 0.01, &pref, &hard));
        let (panes, _) = vertical.layout(area, DIVIDER);
        assert!((panes[0].1.w - 120.0).abs() < 1e-2);
        assert!(vertical.clamp_ratio_at(0, area, DIVIDER, 0.99, &pref, &hard));
        let (panes, _) = vertical.layout(area, DIVIDER);
        assert!((panes[1].1.w - 120.0).abs() < 1e-2);

        let mut horizontal = Node::leaf(0);
        horizontal.split(0, false, 1);
        assert!(horizontal.clamp_ratio_at(0, area, DIVIDER, 0.01, &pref, &hard));
        let (panes, _) = horizontal.layout(area, DIVIDER);
        assert!((panes[0].1.h - 90.0).abs() < 1e-2);
        assert!(horizontal.clamp_ratio_at(0, area, DIVIDER, 0.99, &pref, &hard));
        let (panes, _) = horizontal.layout(area, DIVIDER);
        assert!((panes[1].1.h - 90.0).abs() < 1e-2);
    }

    #[test]
    fn clamp_ratio_at_clamps_dragged_split_and_descendants() {
        let area = Rect {
            x: 0.0,
            y: 0.0,
            w: 600.0,
            h: 400.0,
        };
        // 0 above (1 above 2); initially inner split gives 1 only 10% of the bottom half.
        let mut tree = Node::Split {
            vertical: false,
            ratio: 0.4,
            first: Box::new(Node::Leaf(0)),
            second: Box::new(Node::Split {
                vertical: false,
                ratio: MIN_RATIO,
                first: Box::new(Node::Leaf(1)),
                second: Box::new(Node::Leaf(2)),
            }),
        };
        let pref = |id: usize, _: bool| if id == 1 { 120.0 } else { 80.0 };
        let hard = |id: usize, _: bool| if id == 1 { 80.0 } else { 40.0 };
        assert!(tree.clamp_ratio_at(0, area, DIVIDER, 0.95, &pref, &hard));
        let (panes, _) = tree.layout(area, DIVIDER);
        let h = |id: usize| panes.iter().find(|(p, _)| *p == id).unwrap().1.h;
        assert!(h(1) >= 120.0 - 1e-2, "h(1)={}", h(1));
        assert!(h(2) >= 80.0 - 1e-2, "h(2)={}", h(2));
        assert!(h(0) >= 80.0 - 1e-2, "h(0)={}", h(0));
    }

    #[test]
    fn clamp_ratio_at_falls_back_to_hard_and_proportional_bounds_in_tight_viewports() {
        let mut tree = Node::leaf(0);
        tree.split(0, false, 1);
        let pref = |_: usize, _: bool| 140.0;
        let hard = |id: usize, _: bool| if id == 0 { 80.0 } else { 40.0 };

        // Tight for pref (280 > 196), fits hard (120 <= 196).
        let medium = Rect {
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 200.0,
        };
        assert!(tree.clamp_ratio_at(0, medium, DIVIDER, 0.01, &pref, &hard));
        let (panes, _) = tree.layout(medium, DIVIDER);
        assert!((panes[0].1.h - 80.0).abs() < 1e-2);
        assert!(tree.clamp_ratio_at(0, medium, DIVIDER, 0.99, &pref, &hard));
        let (panes, _) = tree.layout(medium, DIVIDER);
        assert!((panes[1].1.h - 40.0).abs() < 1e-2);

        // Even hard exceeds usable (120 > 80): proportional split 80/(80+40) = 2/3.
        let tiny = Rect {
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 84.0,
        };
        assert!(tree.clamp_ratio_at(0, tiny, DIVIDER, 0.01, &pref, &hard));
        let Node::Split { ratio, .. } = tree else {
            panic!("expected split");
        };
        assert!((ratio - 80.0 / 120.0).abs() < 1e-3);
        assert!((MIN_RATIO..=1.0 - MIN_RATIO).contains(&ratio));
    }

    #[test]
    fn non_finite_inputs_always_yield_finite_bounded_ratios() {
        let mut tree = Node::Split {
            vertical: true,
            ratio: f32::NAN,
            first: Box::new(Node::Leaf(0)),
            second: Box::new(Node::Leaf(1)),
        };
        let area = Rect {
            x: 0.0,
            y: 0.0,
            w: 400.0,
            h: 300.0,
        };
        let (_, dividers) = tree.layout(area, DIVIDER);
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            let r = ratio_for_drag(&dividers[0], bad, 0.0);
            assert!(r.is_finite() && (MIN_RATIO..=1.0 - MIN_RATIO).contains(&r));
        }

        let inf_min = |_: usize, _: bool| f32::INFINITY;
        let nan_min = |_: usize, _: bool| f32::NAN;
        assert!(tree.clamp_ratio_at(0, area, DIVIDER, f32::NAN, &inf_min, &nan_min));
        let Node::Split { ratio, .. } = tree else {
            panic!("expected split");
        };
        assert!(ratio.is_finite() && (MIN_RATIO..=1.0 - MIN_RATIO).contains(&ratio));

        tree = Node::Split {
            vertical: true,
            ratio: f32::INFINITY,
            first: Box::new(Node::Leaf(0)),
            second: Box::new(Node::Leaf(1)),
        };
        tree.clamp_ratios(area, DIVIDER, &nan_min, &inf_min);
        let Node::Split { ratio, .. } = tree else {
            panic!("expected split");
        };
        assert!(ratio.is_finite() && (MIN_RATIO..=1.0 - MIN_RATIO).contains(&ratio));
        assert!((bounded_ratio(f32::NAN, f32::NAN, 10.0, 10.0, 5.0, 5.0) - 0.5).abs() < 1e-6);
    }
}
