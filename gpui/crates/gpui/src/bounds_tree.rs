use crate::{Bounds, Half};
use std::{
    cmp,
    fmt::Debug,
    ops::{Add, Sub},
    ptr::NonNull,
};

/// Maximum children per internal node (R-tree style branching factor).
/// Higher values = shorter tree = fewer cache misses, but more work per node.
const MAX_CHILDREN: usize = 12;

/// A spatial tree optimized for finding maximum ordering among intersecting bounds.
///
/// This is an R-tree variant specifically designed for the use case of assigning
/// z-order to overlapping UI elements. Key optimizations:
/// - Tracks the leaf with global max ordering for O(1) fast-path queries
/// - Uses higher branching factor (4) for lower tree height
/// - Aggressive pruning during search based on max_order metadata
#[derive(Debug)]
pub(crate) struct BoundsTree<U>
where
    U: Clone + Debug + Default + PartialEq,
{
    /// All nodes stored contiguously for cache efficiency.
    nodes: Vec<Node<U>>,
    /// Index of the root node, if any.
    root: Option<usize>,
    /// Index of the leaf with the highest ordering (for fast-path lookups).
    max_leaf: Option<usize>,
    /// Reusable stack for tree traversal during insertion.
    insert_path: Vec<usize>,
    /// Reusable stack for search operations.
    search_stack: Vec<NonNull<Node<U>>>,
}

/// A node in the bounds tree.
#[derive(Debug, Clone)]
struct Node<U>
where
    U: Clone + Debug + Default + PartialEq,
{
    /// Bounding box containing this node and all descendants.
    bounds: Bounds<U>,
    /// Maximum ordering value in this subtree.
    max_order: u32,
    /// Node-specific data.
    kind: NodeKind,
}

#[derive(Debug, Clone)]
enum NodeKind {
    /// Leaf node containing actual bounds data.
    Leaf {
        /// The ordering assigned to this bounds.
        order: u32,
    },
    /// Internal node with children.
    Internal {
        /// Indices of child nodes (2 to MAX_CHILDREN).
        children: NodeChildren,
    },
}

/// Fixed-size array for child indices, avoiding heap allocation.
#[derive(Debug, Clone)]
struct NodeChildren {
    // Keeps an invariant where the max order child is always at the end
    indices: [usize; MAX_CHILDREN],
    len: u8,
}

impl NodeChildren {
    fn new() -> Self {
        Self {
            indices: [0; MAX_CHILDREN],
            len: 0,
        }
    }

    fn push(&mut self, index: usize) {
        debug_assert!((self.len as usize) < MAX_CHILDREN);
        self.indices[self.len as usize] = index;
        self.len += 1;
    }

    fn len(&self) -> usize {
        self.len as usize
    }

    fn as_slice(&self) -> &[usize] {
        &self.indices[..self.len as usize]
    }
}

impl<U> BoundsTree<U>
where
    U: Clone
        + Debug
        + PartialEq
        + PartialOrd
        + Add<U, Output = U>
        + Sub<Output = U>
        + Half
        + Default,
{
    /// Clears all nodes from the tree.
    pub fn clear(&mut self) {
        self.nodes.clear();
        self.root = None;
        self.max_leaf = None;
        self.insert_path.clear();
        self.search_stack.clear();
    }

    /// Inserts bounds into the tree and returns its assigned ordering.
    ///
    /// The ordering is one greater than the maximum ordering of any
    /// existing bounds that intersect with the new bounds.
    pub fn insert(&mut self, new_bounds: Bounds<U>) -> u32 {
        // Find maximum ordering among intersecting bounds
        let max_intersecting = self.find_max_ordering(&new_bounds);
        let ordering = max_intersecting + 1;

        // Insert the new leaf
        let new_leaf_idx = self.insert_leaf(new_bounds, ordering);

        // Update max_leaf tracking
        self.max_leaf = match self.max_leaf {
            None => Some(new_leaf_idx),
            Some(old_idx) if self.nodes[old_idx].max_order < ordering => Some(new_leaf_idx),
            some => some,
        };

        ordering
    }

    /// Finds the maximum ordering among all bounds that intersect with the query.
    fn find_max_ordering(&mut self, query: &Bounds<U>) -> u32 {
        let Some(root_idx) = self.root else {
            return 0;
        };

        // Fast path: check if the max-ordering leaf intersects
        if let Some(max_idx) = self.max_leaf {
            let max_node = &self.nodes[max_idx];
            if query.intersects(&max_node.bounds) {
                return max_node.max_order;
            }
        }

        // Slow path: search the tree
        self.search_stack.clear();
        self.search_stack.push(NonNull::from(&self.nodes[root_idx]));

        let mut max_found = 0u32;

        while let Some(node) = self.search_stack.pop() {
            // SAFETY: `node` is guaranteed to be valid as the `nodes` stack is unmodified in this function
            // and the `search_stack` only contains pointers from this function call.
            let node = unsafe { node.as_ref() };

            // Pruning: skip if this subtree can't improve our result
            if node.max_order <= max_found {
                continue;
            }

            // Spatial pruning: skip if bounds don't intersect
            if !query.intersects(&node.bounds) {
                continue;
            }

            match &node.kind {
                NodeKind::Leaf { order } => {
                    max_found = cmp::max(max_found, *order);
                }
                NodeKind::Internal { children } => {
                    // Children are maintained with highest max_order at the end.
                    // Push in forward order to highest (last) is popped first.
                    self.search_stack.extend(
                        children
                            .as_slice()
                            .iter()
                            .map(|&child_idx| &self.nodes[child_idx])
                            .filter(|node| node.max_order > max_found)
                            .map(NonNull::from),
                    );
                }
            }
        }

        max_found
    }

    /// Inserts a leaf node with the given bounds and ordering.
    /// Returns the index of the new leaf.
    fn insert_leaf(&mut self, bounds: Bounds<U>, order: u32) -> usize {
        let new_leaf_idx = self.nodes.len();
        self.nodes.push(Node {
            bounds: bounds.clone(),
            max_order: order,
            kind: NodeKind::Leaf { order },
        });

        let Some(root_idx) = self.root else {
            // Tree is empty, new leaf becomes root
            self.root = Some(new_leaf_idx);
            return new_leaf_idx;
        };

        // If root is a leaf, create internal node with both
        if matches!(self.nodes[root_idx].kind, NodeKind::Leaf { .. }) {
            let root_bounds = self.nodes[root_idx].bounds.clone();
            let root_order = self.nodes[root_idx].max_order;

            let mut children = NodeChildren::new();
            // Max end invariant
            if order > root_order {
                children.push(root_idx);
                children.push(new_leaf_idx);
            } else {
                children.push(new_leaf_idx);
                children.push(root_idx);
            }

            let new_root_idx = self.nodes.len();
            self.nodes.push(Node {
                bounds: root_bounds.union(&bounds),
                max_order: cmp::max(root_order, order),
                kind: NodeKind::Internal { children },
            });
            self.root = Some(new_root_idx);
            return new_leaf_idx;
        }

        // Descend to find the best internal node to insert into
        self.insert_path.clear();
        let mut current_idx = root_idx;

        loop {
            let current = &self.nodes[current_idx];
            let NodeKind::Internal { children } = &current.kind else {
                unreachable!("Should only traverse internal nodes");
            };

            self.insert_path.push(current_idx);

            // Find the best child to descend into
            let mut best_child_idx = children.as_slice()[0];
            let mut best_child_pos = 0;
            let mut best_cost = bounds
                .union(&self.nodes[best_child_idx].bounds)
                .half_perimeter();

            for (pos, &child_idx) in children.as_slice().iter().enumerate().skip(1) {
                let cost = bounds.union(&self.nodes[child_idx].bounds).half_perimeter();
                if cost < best_cost {
                    best_cost = cost;
                    best_child_idx = child_idx;
                    best_child_pos = pos;
                }
            }

            // Check if best child is a leaf or internal
            if matches!(self.nodes[best_child_idx].kind, NodeKind::Leaf { .. }) {
                // Best child is a leaf. Check if current node has room for another child.
                if children.len() < MAX_CHILDREN {
                    // Add new leaf directly to this node
                    let node = &mut self.nodes[current_idx];

                    if let NodeKind::Internal { children } = &mut node.kind {
                        children.push(new_leaf_idx);
                        // Swap new leaf only if it has the highest max_order
                        if order <= node.max_order {
                            let last = children.len() - 1;
                            children.indices.swap(last - 1, last);
                        }
                    }

                    node.bounds = node.bounds.union(&bounds);
                    node.max_order = cmp::max(node.max_order, order);
                    break;
                } else {
                    // Node is full, create new internal with [best_leaf, new_leaf]
                    let sibling_bounds = self.nodes[best_child_idx].bounds.clone();
                    let sibling_order = self.nodes[best_child_idx].max_order;

                    let mut new_children = NodeChildren::new();
                    // Max end invariant
                    if order > sibling_order {
                        new_children.push(best_child_idx);
                        new_children.push(new_leaf_idx);
                    } else {
                        new_children.push(new_leaf_idx);
                        new_children.push(best_child_idx);
                    }

                    let new_internal_idx = self.nodes.len();
                    let new_internal_max = cmp::max(sibling_order, order);
                    self.nodes.push(Node {
                        bounds: sibling_bounds.union(&bounds),
                        max_order: new_internal_max,
                        kind: NodeKind::Internal {
                            children: new_children,
                        },
                    });

                    // Replace the leaf with the new internal in parent
                    let parent = &mut self.nodes[current_idx];
                    if let NodeKind::Internal { children } = &mut parent.kind {
                        let children_len = children.len();

                        children.indices[best_child_pos] = new_internal_idx;

                        // If new internal has highest max_order, swap it to the end
                        // to maintain sorting invariant
                        if new_internal_max > parent.max_order {
                            children.indices.swap(best_child_pos, children_len - 1);
                        }
                    }
                    break;
                }
            } else {
                // Best child is internal, continue descent
                current_idx = best_child_idx;
            }
        }

        // Propagate bounds and max_order updates up the tree
        let mut updated_child_idx = None;
        for &node_idx in self.insert_path.iter().rev() {
            let node = &mut self.nodes[node_idx];
            node.bounds = node.bounds.union(&bounds);

            if node.max_order < order {
                node.max_order = order;

                // Swap updated child to end (skip first iteration since the invariant is already handled by previous cases)
                if let Some(child_idx) = updated_child_idx {
                    if let NodeKind::Internal { children } = &mut node.kind {
                        if let Some(pos) = children.as_slice().iter().position(|&c| c == child_idx)
                        {
                            let last = children.len() - 1;
                            if pos != last {
                                children.indices.swap(pos, last);
                            }
                        }
                    }
                }
            }

            updated_child_idx = Some(node_idx);
        }

        new_leaf_idx
    }
}

impl<U> Default for BoundsTree<U>
where
    U: Clone + Debug + Default + PartialEq,
{
    fn default() -> Self {
        BoundsTree {
            nodes: Vec::new(),
            root: None,
            max_leaf: None,
            insert_path: Vec::new(),
            search_stack: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Bounds, Point, ScaledPixels, Size};
    use rand::{Rng, SeedableRng};

    #[test]
    fn test_insert() {
        let mut tree = BoundsTree::<f32>::default();
        let bounds1 = Bounds {
            origin: Point { x: 0.0, y: 0.0 },
            size: Size {
                width: 10.0,
                height: 10.0,
            },
        };
        let bounds2 = Bounds {
            origin: Point { x: 5.0, y: 5.0 },
            size: Size {
                width: 10.0,
                height: 10.0,
            },
        };
        let bounds3 = Bounds {
            origin: Point { x: 10.0, y: 10.0 },
            size: Size {
                width: 10.0,
                height: 10.0,
            },
        };

        // Insert the bounds into the tree and verify the order is correct
        assert_eq!(tree.insert(bounds1), 1);
        assert_eq!(tree.insert(bounds2), 2);
        assert_eq!(tree.insert(bounds3), 3);

        // Insert non-overlapping bounds and verify they can reuse orders
        let bounds4 = Bounds {
            origin: Point { x: 20.0, y: 20.0 },
            size: Size {
                width: 10.0,
                height: 10.0,
            },
        };
        let bounds5 = Bounds {
            origin: Point { x: 40.0, y: 40.0 },
            size: Size {
                width: 10.0,
                height: 10.0,
            },
        };
        let bounds6 = Bounds {
            origin: Point { x: 25.0, y: 25.0 },
            size: Size {
                width: 10.0,
                height: 10.0,
            },
        };
        assert_eq!(tree.insert(bounds4), 1); // bounds4 does not overlap with bounds1, bounds2, or bounds3
        assert_eq!(tree.insert(bounds5), 1); // bounds5 does not overlap with any other bounds
        assert_eq!(tree.insert(bounds6), 2); // bounds6 overlaps with bounds4, so it should have a different order
    }

    #[test]
    fn test_random_iterations() {
        let max_bounds = 100;
        for seed in 1..=1000 {
            // let seed = 44;
            let mut tree = BoundsTree::default();
            let mut rng = rand::rngs::StdRng::seed_from_u64(seed as u64);
            let mut expected_quads: Vec<(Bounds<f32>, u32)> = Vec::new();

            // Insert a random number of random AABBs into the tree.
            let num_bounds = rng.random_range(1..=max_bounds);
            for _ in 0..num_bounds {
                let min_x: f32 = rng.random_range(-100.0..100.0);
                let min_y: f32 = rng.random_range(-100.0..100.0);
                let width: f32 = rng.random_range(0.0..50.0);
                let height: f32 = rng.random_range(0.0..50.0);
                let bounds = Bounds {
                    origin: Point { x: min_x, y: min_y },
                    size: Size { width, height },
                };

                let expected_ordering = expected_quads
                    .iter()
                    .filter_map(|quad| quad.0.intersects(&bounds).then_some(quad.1))
                    .max()
                    .unwrap_or(0)
                    + 1;
                expected_quads.push((bounds, expected_ordering));

                // Insert the AABB into the tree and collect intersections.
                let actual_ordering = tree.insert(bounds);
                assert_eq!(actual_ordering, expected_ordering);
            }
        }
    }

    // ---------------------------------------------------------------------
    // Pin tests for the GPUI 1.32.0 port (gpui-luma-dev/xgpui#583).
    //
    // Upstream 1.32.0 replaces this tree with a kind-aware paged tree whose
    // `insert` may return the same order for consecutive inserts. xgpui's
    // backdrop and layer-capture barriers rely on today's kind-free contract:
    // `insert` returns 1 + the highest order of any previously inserted bounds
    // that intersect (strictly, per `Bounds::intersects`), or 1 if none do.
    // These tests are kind-free ports of the upstream `test_oracle_*` suite and
    // its edge cases, checked against a brute-force oracle of that contract.
    // ---------------------------------------------------------------------

    const ORACLE_ITEM_COUNT: usize = 2_500;

    fn scaled(x: f32, y: f32, width: f32, height: f32) -> Bounds<ScaledPixels> {
        Bounds {
            origin: Point {
                x: ScaledPixels(x),
                y: ScaledPixels(y),
            },
            size: Size {
                width: ScaledPixels(width),
                height: ScaledPixels(height),
            },
        }
    }

    /// Brute-force model of the current insert contract.
    fn oracle_ordering(
        inserted: &[(Bounds<ScaledPixels>, u32)],
        new: &Bounds<ScaledPixels>,
    ) -> u32 {
        inserted
            .iter()
            .filter(|(bounds, _)| bounds.intersects(new))
            .map(|(_, order)| *order)
            .max()
            .unwrap_or(0)
            + 1
    }

    /// Inserts every item into `tree` and the oracle, asserting they agree.
    fn assert_matches_oracle(
        tree: &mut BoundsTree<ScaledPixels>,
        items: &[Bounds<ScaledPixels>],
        label: &str,
    ) {
        let mut inserted = Vec::with_capacity(items.len());
        for (index, item) in items.iter().enumerate() {
            let expected = oracle_ordering(&inserted, item);
            let actual = tree.insert(*item);
            assert_eq!(actual, expected, "{label}: item {index} {item:?}");
            inserted.push((*item, expected));
        }
    }

    fn log_uniform(rng: &mut impl Rng, min: f32, max: f32) -> f32 {
        rng.random_range(min.ln()..max.ln()).exp()
    }

    fn overlap_scenario(rng: &mut impl Rng) -> Vec<Bounds<ScaledPixels>> {
        (0..ORACLE_ITEM_COUNT)
            .map(|_| {
                scaled(
                    rng.random_range(0.0..200.0),
                    rng.random_range(0.0..200.0),
                    rng.random_range(10.0..100.0),
                    rng.random_range(10.0..100.0),
                )
            })
            .collect()
    }

    fn nested_shrinking_scenario() -> Vec<Bounds<ScaledPixels>> {
        (0..ORACLE_ITEM_COUNT)
            .map(|index| {
                let inset = index as f32 * 0.2;
                scaled(inset, inset, 1_200.0 - inset * 2.0, 1_000.0 - inset * 2.0)
            })
            .collect()
    }

    fn nested_growing_scenario() -> Vec<Bounds<ScaledPixels>> {
        let mut items = nested_shrinking_scenario();
        items.reverse();
        items
    }

    fn clusters_scenario(rng: &mut impl Rng) -> Vec<Bounds<ScaledPixels>> {
        let centers: Vec<(f32, f32)> = (0..24)
            .map(|_| {
                (
                    rng.random_range(0.0..4_000.0),
                    rng.random_range(0.0..3_000.0),
                )
            })
            .collect();
        (0..ORACLE_ITEM_COUNT)
            .map(|_| {
                let (center_x, center_y) = centers[rng.random_range(0..centers.len())];
                scaled(
                    center_x + rng.random_range(-60.0..60.0),
                    center_y + rng.random_range(-60.0..60.0),
                    rng.random_range(1.0..40.0),
                    rng.random_range(1.0..40.0),
                )
            })
            .collect()
    }

    fn grid_scenario(rng: &mut impl Rng) -> Vec<Bounds<ScaledPixels>> {
        let columns = 50;
        (0..ORACLE_ITEM_COUNT)
            .map(|index| {
                let column = (index % columns) as f32;
                let row = (index / columns) as f32;
                if rng.random_ratio(1, 10) {
                    scaled(
                        column * 20.0 - 5.0,
                        row * 20.0 - 5.0,
                        rng.random_range(20.0..90.0),
                        rng.random_range(20.0..90.0),
                    )
                } else {
                    scaled(column * 20.0, row * 20.0, 20.0, 20.0)
                }
            })
            .collect()
    }

    fn stripes_scenario(rng: &mut impl Rng) -> Vec<Bounds<ScaledPixels>> {
        (0..ORACLE_ITEM_COUNT)
            .map(|index| {
                let offset = (index % 200) as f32 * 18.0;
                if index % 2 == 0 {
                    scaled(0.0, offset, 3_600.0, rng.random_range(4.0..24.0))
                } else {
                    scaled(offset, 0.0, rng.random_range(4.0..24.0), 3_600.0)
                }
            })
            .collect()
    }

    fn overlay_scenario(rng: &mut impl Rng) -> Vec<Bounds<ScaledPixels>> {
        (0..ORACLE_ITEM_COUNT)
            .map(|index| {
                if index % 250 == 249 {
                    scaled(
                        rng.random_range(-50.0..50.0),
                        rng.random_range(-50.0..50.0),
                        rng.random_range(800.0..1_200.0),
                        rng.random_range(600.0..900.0),
                    )
                } else {
                    scaled(
                        rng.random_range(0.0..1_000.0),
                        rng.random_range(0.0..800.0),
                        rng.random_range(2.0..60.0),
                        rng.random_range(2.0..20.0),
                    )
                }
            })
            .collect()
    }

    fn random_scenario(rng: &mut impl Rng) -> Vec<Bounds<ScaledPixels>> {
        (0..ORACLE_ITEM_COUNT)
            .map(|_| {
                scaled(
                    rng.random_range(-500.0..3_000.0),
                    rng.random_range(-500.0..2_000.0),
                    log_uniform(rng, 0.5, 2_000.0),
                    log_uniform(rng, 0.5, 2_000.0),
                )
            })
            .collect()
    }

    /// #583 pin: random overlapping bounds match the kind-free oracle.
    #[test]
    fn pin_583_oracle_overlap() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        let items = overlap_scenario(&mut rng);
        assert_matches_oracle(&mut BoundsTree::default(), &items, "overlap");
    }

    /// #583 pin: strictly nested, shrinking bounds each get a new order.
    #[test]
    fn pin_583_oracle_nested_shrinking() {
        let items = nested_shrinking_scenario();
        assert_matches_oracle(&mut BoundsTree::default(), &items, "nested shrinking");
        let mut tree = BoundsTree::default();
        for (index, item) in items.into_iter().enumerate() {
            assert_eq!(tree.insert(item), index as u32 + 1);
        }
    }

    /// #583 pin: strictly nested, growing bounds each get a new order.
    #[test]
    fn pin_583_oracle_nested_growing() {
        let items = nested_growing_scenario();
        assert_matches_oracle(&mut BoundsTree::default(), &items, "nested growing");
        let mut tree = BoundsTree::default();
        for (index, item) in items.into_iter().enumerate() {
            assert_eq!(tree.insert(item), index as u32 + 1);
        }
    }

    /// #583 pin: clustered small bounds match the oracle.
    #[test]
    fn pin_583_oracle_clusters() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(4);
        let items = clusters_scenario(&mut rng);
        assert_matches_oracle(&mut BoundsTree::default(), &items, "clusters");
    }

    /// #583 pin: a touching grid with occasional overlapping cells matches the oracle.
    #[test]
    fn pin_583_oracle_grid() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(5);
        let items = grid_scenario(&mut rng);
        assert_matches_oracle(&mut BoundsTree::default(), &items, "grid");
    }

    /// #583 pin: crossing horizontal and vertical stripes match the oracle.
    #[test]
    fn pin_583_oracle_stripes() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(6);
        let items = stripes_scenario(&mut rng);
        assert_matches_oracle(&mut BoundsTree::default(), &items, "stripes");
    }

    /// #583 pin: small items with periodic full-screen overlays match the oracle.
    #[test]
    fn pin_583_oracle_overlay() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(7);
        let items = overlay_scenario(&mut rng);
        assert_matches_oracle(&mut BoundsTree::default(), &items, "overlay");
    }

    /// #583 pin: log-uniform random bounds match the oracle.
    #[test]
    fn pin_583_oracle_random() {
        for seed in [8, 9, 10] {
            let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
            let items = random_scenario(&mut rng);
            assert_matches_oracle(
                &mut BoundsTree::default(),
                &items,
                &format!("random seed {seed}"),
            );
        }
    }

    /// #583 pin: inserting the same bounds twice in a row returns `o` then
    /// `o + 1`. `Scene::insert_primitive` relies on this to give backdrop and
    /// layer-capture fences two consecutive orders; a tree that returned the
    /// same order twice would silently drop those pass barriers.
    #[test]
    fn pin_583_same_bounds_twice_returns_consecutive_orders() {
        let mut tree = BoundsTree::default();
        let fence = scaled(0.0, 0.0, 100.0, 100.0);
        assert_eq!(tree.insert(fence), 1);
        assert_eq!(tree.insert(fence), 2);

        // Repeats keep advancing, also after unrelated and overlapping inserts.
        assert_eq!(tree.insert(scaled(200.0, 200.0, 10.0, 10.0)), 1);
        assert_eq!(tree.insert(scaled(10.0, 10.0, 10.0, 10.0)), 3);
        assert_eq!(tree.insert(fence), 4);
        assert_eq!(tree.insert(fence), 5);
        assert_eq!(tree.insert(scaled(50.0, 50.0, 1.0, 1.0)), 6);

        // A disjoint pair keeps its own consecutive orders.
        let elsewhere = scaled(200.0, 200.0, 10.0, 10.0);
        assert_eq!(tree.insert(elsewhere), 2);
        assert_eq!(tree.insert(elsewhere), 3);

        // Every repeat of the same bounds advances by exactly one.
        let mut tree = BoundsTree::default();
        for expected in 1..=100 {
            assert_eq!(tree.insert(fence), expected);
        }
    }

    /// #583 pin: disjoint bounds all share order 1.
    #[test]
    fn pin_583_disjoint_bounds_share_order() {
        let mut tree = BoundsTree::default();
        for index in 0..ORACLE_ITEM_COUNT {
            let item = scaled(index as f32 * 10.0, 0.0, 5.0, 5.0);
            assert_eq!(tree.insert(item), 1);
        }
    }

    /// #583 pin: bounds that only share an edge or a corner do not intersect.
    #[test]
    fn pin_583_touching_edges() {
        let mut tree = BoundsTree::default();
        assert_eq!(tree.insert(scaled(0.0, 0.0, 10.0, 10.0)), 1);
        assert_eq!(tree.insert(scaled(10.0, 0.0, 10.0, 10.0)), 1);
        assert_eq!(tree.insert(scaled(0.0, 10.0, 10.0, 10.0)), 1);
        assert_eq!(tree.insert(scaled(10.0, 10.0, 10.0, 10.0)), 1);
        assert_eq!(tree.insert(scaled(-10.0, -10.0, 10.0, 10.0)), 1);
        assert_eq!(tree.insert(scaled(9.0, 9.0, 2.0, 2.0)), 2);

        let mut rng = rand::rngs::StdRng::seed_from_u64(11);
        let items: Vec<_> = (0..ORACLE_ITEM_COUNT)
            .map(|_| {
                scaled(
                    rng.random_range(0..40) as f32 * 5.0,
                    rng.random_range(0..40) as f32 * 5.0,
                    rng.random_range(0..6) as f32 * 5.0,
                    rng.random_range(0..6) as f32 * 5.0,
                )
            })
            .collect();
        assert_matches_oracle(&mut BoundsTree::default(), &items, "touching");
    }

    /// #583 pin: bounds contained in, or containing, earlier bounds are ordered
    /// after them.
    #[test]
    fn pin_583_contained_bounds() {
        let mut tree = BoundsTree::default();
        assert_eq!(tree.insert(scaled(0.0, 0.0, 100.0, 100.0)), 1);
        // Contained.
        assert_eq!(tree.insert(scaled(10.0, 10.0, 10.0, 10.0)), 2);
        // Contained in the outer box only.
        assert_eq!(tree.insert(scaled(50.0, 50.0, 10.0, 10.0)), 2);
        // Containing everything so far.
        assert_eq!(tree.insert(scaled(-10.0, -10.0, 200.0, 200.0)), 3);
        // Contained in all of the above.
        assert_eq!(tree.insert(scaled(12.0, 12.0, 1.0, 1.0)), 4);
    }

    /// #583 pin: zero and negative sizes follow `Bounds::intersects`. A
    /// zero-size point strictly inside other bounds intersects them; two
    /// zero-size points at the same position do not.
    #[test]
    fn pin_583_zero_and_negative_sizes() {
        let mut tree = BoundsTree::default();
        assert_eq!(tree.insert(scaled(0.0, 0.0, 100.0, 100.0)), 1);
        assert_eq!(tree.insert(scaled(10.0, 10.0, 0.0, 0.0)), 2);
        assert_eq!(tree.insert(scaled(10.0, 10.0, 0.0, 10.0)), 2);
        assert_eq!(tree.insert(scaled(50.0, 50.0, -10.0, -10.0)), 2);
        assert_eq!(tree.insert(scaled(50.0, 50.0, 10.0, 10.0)), 2);
        assert_eq!(tree.insert(scaled(200.0, 200.0, 0.0, 0.0)), 1);
        assert_eq!(tree.insert(scaled(200.0, 200.0, 0.0, 0.0)), 1);
        assert_eq!(tree.insert(scaled(300.0, 300.0, -10.0, -10.0)), 1);
        assert_eq!(tree.insert(scaled(300.0, 300.0, -10.0, -10.0)), 1);

        let mut rng = rand::rngs::StdRng::seed_from_u64(12);
        let items: Vec<_> = (0..ORACLE_ITEM_COUNT)
            .map(|_| {
                scaled(
                    rng.random_range(-300.0..300.0),
                    rng.random_range(-300.0..300.0),
                    rng.random_range(-80.0..80.0),
                    rng.random_range(-80.0..80.0),
                )
            })
            .collect();
        assert_matches_oracle(&mut BoundsTree::default(), &items, "negative sizes");
    }

    /// #583 pin: bounds entirely in negative coordinates match the oracle.
    #[test]
    fn pin_583_negative_coordinates() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(13);
        let items: Vec<_> = (0..ORACLE_ITEM_COUNT)
            .map(|_| {
                scaled(
                    rng.random_range(-5_000.0..-1_000.0),
                    rng.random_range(-5_000.0..-1_000.0),
                    log_uniform(&mut rng, 1.0, 1_500.0),
                    log_uniform(&mut rng, 1.0, 1_500.0),
                )
            })
            .collect();
        assert_matches_oracle(&mut BoundsTree::default(), &items, "negative coordinates");
    }

    /// #583 pin: a cleared tree restarts ordering from 1, as `Scene::clear` expects.
    #[test]
    fn pin_583_clear_reuse() {
        let mut tree = BoundsTree::default();
        for seed in 15..18 {
            let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
            let items = random_scenario(&mut rng);
            tree.clear();
            assert_eq!(tree.insert(scaled(0.0, 0.0, 1.0, 1.0)), 1);
            tree.clear();
            assert_matches_oracle(&mut tree, &items, &format!("clear reuse seed {seed}"));
        }
    }

    /// #583 pin: an internal node's union must not lose the exact right edge of
    /// a thin child far from the other child.
    #[test]
    fn pin_583_union_keeps_exact_corners() {
        let mut tree = BoundsTree::default();
        assert_eq!(tree.insert(scaled(0.0, 0.0, 0.1, 10.0)), 1);
        assert_eq!(tree.insert(scaled(-1000.0, 0.0, 1.0, 10.0)), 1);
        assert_eq!(tree.insert(scaled(0.09999, 0.0, 1.0, 10.0)), 2);
    }
}
