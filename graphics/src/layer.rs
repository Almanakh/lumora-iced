//! Draw and stack layers of graphical primitives.
use crate::core::renderer;
use crate::core::{Affine, Point, Rectangle, Size, Transformation};

use std::ops::Range;

/// A layer of graphical primitives.
///
/// Layers normally dictate a set of primitives that are
/// rendered in a specific order.
pub trait Layer: Default {
    /// Creates a new [`Layer`] with the given bounds.
    fn with_bounds(bounds: Rectangle) -> Self;

    /// Returns the current bounds of the [`Layer`].
    fn bounds(&self) -> Rectangle;

    /// Flushes and settles any pending group of primitives in the [`Layer`].
    ///
    /// This will be called when a [`Layer`] is finished. It allows layers to efficiently
    /// record primitives together and defer grouping until the end.
    fn flush(&mut self);

    /// Resizes the [`Layer`] to the given bounds.
    fn resize(&mut self, bounds: Rectangle);

    /// Clears all the layers contents and resets its bounds.
    fn reset(&mut self);

    /// Returns the start level of the [`Layer`].
    ///
    /// A level is a "sublayer" index inside of a [`Layer`].
    ///
    /// A [`Layer`] may draw multiple primitive types in a certain order.
    /// The level represents the lowest index of the primitive types it
    /// contains.
    ///
    /// Two layers A and B can therefore be merged if they have the same bounds,
    /// and the end level of A is lower or equal than the start level of B.
    fn start(&self) -> usize;

    /// Returns the end level of the [`Layer`].
    fn end(&self) -> usize;

    /// Merges a [`Layer`] with the current one.
    fn merge(&mut self, _layer: &mut Self);

    /// Where something may be drawn, inside [`bounds`](Self::bounds). It is
    /// asked for the layers of a [`Group`], to make its picture no larger than what is in it.
    fn ink(&self) -> Option<Rectangle> {
        (self.end() > 0).then(|| self.bounds())
    }

    /// Called once for a [`Layer`] the next frames may take as it is. What its
    /// texts only point to has to outlive their widgets: a paragraph that is laid out anew for another
    /// width is another one.
    fn hold(&mut self) {}

    /// Whether all that was drawn in a [`Layer`] that is held is still there.
    fn is_whole(&self) -> bool {
        true
    }
}

/// Several layers that are drawn on their own and laid as one picture.
#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// The layers of the picture, those of the groups inside of it included.
    pub layers: Range<usize>,

    /// The layer the picture is laid in: it is cut there.
    pub clip: Rectangle,

    /// What is done to the picture, in the coordinates of the window.
    pub effect: renderer::Group,

    /// The group this one is in.
    pub parent: Option<usize>,
}

impl Group {
    /// The effect on a picture that `transformation` puts on the screen. A box that is not turned
    /// takes whole pixels, as the layers and plates around it do.
    pub fn on_screen(&self, transformation: Transformation) -> renderer::Group {
        let mut effect = self.effect * transformation;

        if self.effect.transform == Affine::IDENTITY {
            let Rectangle {
                x,
                y,
                width,
                height,
            } = effect.bounds;
            let (left, top) = (x.round(), y.round());

            effect.transform = Affine::IDENTITY;
            effect.bounds = Rectangle {
                x: left,
                y: top,
                width: (x + width).round() - left,
                height: (y + height).round() - top,
            };
        }

        effect
    }
}

/// What a group puts and where, in the coordinates of the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    /// What is drawn inside of the group, before anything is done to it. `None` for an empty group.
    pub content: Option<Rectangle>,

    /// The part of the window the group changes.
    pub painted: Rectangle,
}

/// A part of a frame that the next one may take as it is.
#[derive(Debug)]
struct Part {
    id: u64,
    layers: Range<usize>,
    groups: Range<usize>,
    // Those inside of it: they come after it.
    parts: usize,
    // Where it was drawn.
    clip: Rectangle,
    transformation: Transformation,
}

/// The layer of a group that does not cut. The bounds of its widget would cut a shadow, and the layer
/// it is laid in cuts the picture only after it has been turned. An infinite rectangle has no edges
/// to count with.
const UNCUT: Rectangle =
    Rectangle::new(Point::new(-1.0e6, -1.0e6), Size::new(2.0e6, 2.0e6));

/// A stack of layers used for drawing.
#[derive(Debug)]
pub struct Stack<T: Layer> {
    layers: Vec<T>,
    transformations: Vec<Transformation>,
    previous: Vec<usize>,
    current: usize,
    active_count: usize,
    // Lumora: in the order they start, and those not ended yet.
    groups: Vec<Group>,
    open: Vec<usize>,
    // Lumora: the same of the parts, and the frame before this one.
    parts: Vec<Part>,
    recorded: Vec<usize>,
    last: Last<T>,
}

/// What is left of the last frame. A part taken from it leaves empty layers.
#[derive(Debug)]
struct Last<T> {
    layers: Vec<T>,
    active_count: usize,
    groups: Vec<Group>,
    parts: Vec<Part>,
}

impl<T: Layer> Stack<T> {
    /// Creates a new empty [`Stack`].
    pub fn new() -> Self {
        Self {
            layers: vec![T::default()],
            transformations: vec![Transformation::IDENTITY],
            previous: vec![],
            current: 0,
            active_count: 1,
            groups: vec![],
            open: vec![],
            parts: vec![],
            recorded: vec![],
            last: Last {
                layers: vec![],
                active_count: 0,
                groups: vec![],
                parts: vec![],
            },
        }
    }

    /// Returns a mutable reference to the current [`Layer`] of the [`Stack`], together with
    /// the current [`Transformation`].
    #[inline]
    pub fn current_mut(&mut self) -> (&mut T, Transformation) {
        let transformation = self.transformation();

        (&mut self.layers[self.current], transformation)
    }

    /// Returns the current [`Transformation`] of the [`Stack`].
    #[inline]
    pub fn transformation(&self) -> Transformation {
        self.transformations.last().copied().unwrap()
    }

    /// Where the things drawn now land.
    pub fn place(&self) -> renderer::Place {
        renderer::Place {
            clip: self.layers[self.current].bounds(),
            transformation: self.transformation(),
            groups: self.open.len(),
        }
    }

    /// Pushes a new clipping region in the [`Stack`]; creating a new layer in the
    /// process.
    pub fn push_clip(&mut self, bounds: Rectangle) {
        self.push_layer(bounds * self.transformation());
    }

    fn push_layer(&mut self, bounds: Rectangle) {
        self.previous.push(self.current);

        self.current = self.active_count;
        self.active_count += 1;

        if self.current == self.layers.len() {
            self.layers.push(T::with_bounds(bounds));
        } else {
            self.layers[self.current].resize(bounds);
        }
    }

    /// Pops the current clipping region from the [`Stack`] and restores the previous one.
    ///
    /// The current layer will be recorded for drawing.
    pub fn pop_clip(&mut self) {
        self.flush();

        self.current = self.previous.pop().unwrap();
    }

    /// Starts a [`Group`]. What is drawn until [`pop_group`](Self::pop_group)
    /// is its picture.
    pub fn push_group(&mut self, group: renderer::Group) {
        let effect = group * self.transformation();

        self.groups.push(Group {
            layers: self.active_count..self.active_count,
            clip: self.layers[self.current].bounds(),
            effect,
            parent: self.open.last().copied(),
        });
        self.open.push(self.groups.len() - 1);
        self.push_layer(if effect.clip { effect.bounds } else { UNCUT });
    }

    /// Ends the last [`Group`].
    pub fn pop_group(&mut self) {
        self.pop_clip();

        if let Some(group) = self.open.pop() {
            self.groups[group].layers.end = self.active_count;
        }
    }

    /// The groups of the [`Stack`], in the order they start: a group comes before
    /// those inside of it.
    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    /// Starts a part that the next frame may take as it is. It is recorded in
    /// layers of its own.
    pub fn push_kept(&mut self) {
        let clip = self.layers[self.current].bounds();

        self.parts.push(Part {
            id: 0,
            layers: self.active_count..self.active_count,
            groups: self.groups.len()..self.groups.len(),
            parts: 0,
            clip,
            transformation: self.transformation(),
        });
        self.recorded.push(self.parts.len() - 1);
        self.push_layer(clip);
    }

    /// Ends the last part. What is drawn next lies over it.
    pub fn pop_kept(&mut self) -> renderer::Kept {
        let kept = renderer::Kept::unique();

        self.pop_clip();

        if let Some(at) = self.recorded.pop() {
            let inside = self.parts.len() - at - 1;
            let part = &mut self.parts[at];
            part.id = kept.id();
            part.layers.end = self.active_count;
            part.groups.end = self.groups.len();
            part.parts = inside;

            // The parts inside of it are held with it.
            if self.recorded.is_empty() {
                for layer in &mut self.layers[part.layers.clone()] {
                    layer.hold();
                }
            }
        }
        self.go_on();

        kept
    }

    /// Takes a part of the last frame; `false` if it is not there, stood under
    /// another clip or [`Transformation`] or is not [whole](Layer::is_whole).
    pub fn reuse(&mut self, kept: &renderer::Kept) -> bool {
        let clip = self.layers[self.current].bounds();
        let transformation = self.transformation();

        let Some(at) = self.last.parts.iter().position(|part| {
            part.id == kept.id()
                && part.clip == clip
                && part.transformation == transformation
        }) else {
            return false;
        };

        let (layers, groups) = (
            self.last.parts[at].layers.clone(),
            self.last.parts[at].groups.clone(),
        );
        if !self.last.layers[layers.clone()].iter().all(T::is_whole) {
            return false;
        }

        let (first_layer, first_group) = (self.active_count, self.groups.len());
        let parent = self.open.last().copied();

        for layer in &mut self.last.layers[layers.clone()] {
            if self.active_count == self.layers.len() {
                self.layers.push(T::default());
            }
            std::mem::swap(&mut self.layers[self.active_count], layer);
            self.active_count += 1;
        }

        let moved = |range: &Range<usize>, from: usize, to: usize| {
            range.start - from + to..range.end - from + to
        };

        for group in &self.last.groups[groups.clone()] {
            self.groups.push(Group {
                layers: moved(&group.layers, layers.start, first_layer),
                parent: group
                    .parent
                    .filter(|parent| groups.contains(parent))
                    .map(|parent| parent - groups.start + first_group)
                    .or(parent),
                ..group.clone()
            });
        }

        for at in at..=at + self.last.parts[at].parts {
            let part = &mut self.last.parts[at];

            self.parts.push(Part {
                // It is taken once.
                id: std::mem::replace(&mut part.id, u64::MAX),
                layers: moved(&part.layers, layers.start, first_layer),
                groups: moved(&part.groups, groups.start, first_group),
                ..*part
            });
        }
        self.go_on();

        true
    }

    /// The layer under a part is over: what comes next is drawn in a new one over the part.
    fn go_on(&mut self) {
        self.flush();

        let bounds = self.layers[self.current].bounds();
        self.push_layer(bounds);
        let _ = self.previous.pop();
    }

    /// Pushes a new [`Transformation`] in the [`Stack`].
    ///
    /// Future drawing operations will be affected by this new [`Transformation`] until
    /// it is popped using [`pop_transformation`].
    ///
    /// [`pop_transformation`]: Self::pop_transformation
    pub fn push_transformation(&mut self, transformation: Transformation) {
        self.transformations
            .push(self.transformation() * transformation);
    }

    /// Pops the current [`Transformation`] in the [`Stack`].
    pub fn pop_transformation(&mut self) {
        let _ = self.transformations.pop();
    }

    /// Returns an iterator over immutable references to the layers in the [`Stack`].
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.layers[..self.active_count].iter()
    }

    /// Returns the slice of layers in the [`Stack`].
    pub fn as_slice(&self) -> &[T] {
        &self.layers[..self.active_count]
    }

    /// Flushes and settles any primitives in the [`Stack`].
    pub fn flush(&mut self) {
        self.layers[self.current].flush();
    }

    /// Performs layer merging wherever possible.
    ///
    /// Flushes and settles any primitives in the [`Stack`].
    pub fn merge(&mut self) {
        self.flush();

        // These are the layers left to process
        let mut left = self.active_count;

        // There must be at least 2 or more layers to merge
        while left > 1 {
            // We set our target as the topmost layer left to process
            let mut current = left - 1;
            let mut target = &self.layers[current];
            let mut target_start = target.start();
            let mut target_index = current;

            // We scan downwards for a contiguous block of mergeable layer candidates
            while current > 0 {
                // Lumora: layers on the two sides of an edge of a group are drawn to
                // different pictures.
                if self.groups.iter().any(|group| {
                    group.layers.start == current || group.layers.end == current
                }) {
                    break;
                }
                // Lumora: a part is taken by the next frame without its neighbours.
                if self.parts.iter().any(|part| {
                    part.layers.start == current || part.layers.end == current
                }) {
                    break;
                }

                let candidate = &self.layers[current - 1];
                let start = candidate.start();
                let end = candidate.end();

                // We skip empty layers
                if end == 0 {
                    current -= 1;
                    continue;
                }

                // Candidate can be merged if primitive sublayers do not overlap with
                // previous targets and the clipping bounds match
                if end > target_start || candidate.bounds() != target.bounds() {
                    break;
                }

                // Candidate is not empty and can be merged into
                current -= 1;
                target = candidate;
                target_start = start;
                target_index = current;
            }

            // We merge all the layers scanned into the target
            //
            // Since we use `target_index` instead of `current`, we
            // deliberately avoid merging into empty layers.
            //
            // If no candidates were mergeable, this is a no-op.
            let (head, tail) = self.layers.split_at_mut(target_index + 1);
            let layer = &mut head[target_index];

            for middle in &mut tail[0..left - target_index - 1] {
                layer.merge(middle);
            }

            // Empty layers found after the target can be skipped
            left = current;
        }
    }

    /// Clears the layers of the [`Stack`], allowing reuse.
    ///
    /// It resizes the base layer bounds to the `new_bounds`.
    ///
    /// This will normally keep layer allocations for future drawing operations.
    pub fn reset(&mut self, new_bounds: Rectangle) {
        // Lumora: a frame with parts in it waits for the next one.
        if !self.parts.is_empty() || !self.last.parts.is_empty() {
            std::mem::swap(&mut self.layers, &mut self.last.layers);
            std::mem::swap(&mut self.groups, &mut self.last.groups);
            std::mem::swap(&mut self.parts, &mut self.last.parts);
            std::mem::swap(&mut self.active_count, &mut self.last.active_count);
            self.parts.clear();

            if self.layers.is_empty() {
                self.layers.push(T::default());
            }
        } else if self.last.active_count > 0 {
            // No frame asks for it any more.
            self.last.layers.clear();
            self.last.groups.clear();
            self.last.active_count = 0;
        }
        self.recorded.clear();

        for layer in self.layers[..self.active_count].iter_mut() {
            layer.reset();
        }

        self.layers[0].resize(new_bounds);
        self.current = 0;
        self.active_count = 1;
        self.previous.clear();
        self.groups.clear();
        self.open.clear();
    }
}

/// What the group with the number `group` draws and where, from the ink of its
/// layers. Frames keep their layers and groups without a [`Stack`], so both are given.
pub fn area<T: Layer>(layers: &[T], groups: &[Group], group: usize) -> Area {
    let this = &groups[group];
    let join = |a: Option<Rectangle>, b: Option<Rectangle>| match (a, b) {
        (Some(a), Some(b)) => Some(a.union(&b)),
        (a, b) => a.or(b),
    };

    let mut content = None;
    let mut at = this.layers.start;

    for (inside, other) in groups.iter().enumerate().skip(group + 1) {
        if other.layers.start >= this.layers.end {
            break;
        }
        if other.parent != Some(group) {
            continue;
        }

        for layer in &layers[at..other.layers.start] {
            content = join(content, layer.ink());
        }
        // Lumora: a mask only takes away.
        if other.effect.blend != renderer::Blend::Mask {
            content = join(content, some(area(layers, groups, inside).painted));
        }
        at = other.layers.end;
    }
    for layer in &layers[at..this.layers.end] {
        content = join(content, layer.ink());
    }

    let effect = &this.effect;
    if effect.clip {
        content = content.and_then(|ink| ink.intersection(&effect.bounds));
    }

    let mut painted = content.map(|ink| ink.expand(effect.filter.reach()));
    if effect.clip {
        painted = painted.and_then(|ink| ink.intersection(&effect.bounds));
    }
    if !effect.backdrop.is_none() {
        painted = join(painted, Some(effect.bounds));
    }

    // Lumora: what is not under a mask goes, wherever it is.
    if effect.blend == renderer::Blend::Mask {
        return Area {
            content,
            painted: this.clip,
        };
    }

    Area {
        content,
        painted: painted
            .and_then(|picture| {
                effect
                    .transform
                    .around_bounds(picture)
                    .intersection(&this.clip)
            })
            .unwrap_or(Rectangle::with_size(Size::ZERO)),
    }
}

fn some(area: Rectangle) -> Option<Rectangle> {
    (area.width > 0.0 && area.height > 0.0).then_some(area)
}

impl<T: Layer> Default for Stack<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What was drawn, as numbers, each at the level 1.
    #[derive(Debug, Default, Clone, PartialEq)]
    struct Marks {
        bounds: Rectangle,
        marks: Vec<u32>,
        held: usize,
    }

    /// What is gone from a layer that is held.
    const GONE: u32 = 99;

    impl Layer for Marks {
        fn with_bounds(bounds: Rectangle) -> Self {
            Self {
                bounds,
                ..Self::default()
            }
        }

        fn bounds(&self) -> Rectangle {
            self.bounds
        }

        fn flush(&mut self) {}

        fn resize(&mut self, bounds: Rectangle) {
            self.bounds = bounds;
        }

        fn reset(&mut self) {
            self.bounds = Rectangle::INFINITE;
            self.marks.clear();
            self.held = 0;
        }

        fn start(&self) -> usize {
            usize::from(!self.marks.is_empty())
        }

        fn end(&self) -> usize {
            usize::from(!self.marks.is_empty())
        }

        fn merge(&mut self, layer: &mut Self) {
            self.marks.append(&mut layer.marks);
        }

        fn hold(&mut self) {
            self.held += 1;
        }

        fn is_whole(&self) -> bool {
            !self.marks.contains(&GONE)
        }
    }

    const WINDOW: Rectangle =
        Rectangle::new(Point::ORIGIN, Size::new(400.0, 300.0));
    const INSIDE: Rectangle =
        Rectangle::new(Point::new(20.0, 20.0), Size::new(100.0, 80.0));

    fn mark(stack: &mut Stack<Marks>, mark: u32) {
        stack.current_mut().0.marks.push(mark);
    }

    fn group(bounds: Rectangle) -> renderer::Group {
        renderer::Group {
            opacity: 0.5,
            ..renderer::Group::new(bounds)
        }
    }

    /// A part with a clip, a group and a part of its own in it.
    fn part(stack: &mut Stack<Marks>) -> [renderer::Kept; 2] {
        stack.push_kept();
        mark(stack, 10);
        stack.push_clip(INSIDE);
        mark(stack, 11);
        stack.pop_clip();
        stack.push_group(group(INSIDE));
        mark(stack, 12);
        stack.push_kept();
        stack.push_group(group(INSIDE));
        mark(stack, 13);
        stack.pop_group();
        let inner = stack.pop_kept();
        mark(stack, 14);
        stack.pop_group();
        mark(stack, 15);

        [stack.pop_kept(), inner]
    }

    /// A frame with a few things before the part, in a group, and after it.
    fn frame<R>(
        stack: &mut Stack<Marks>,
        before: u32,
        part: impl FnOnce(&mut Stack<Marks>) -> R,
    ) -> R {
        stack.reset(WINDOW);
        for at in 0..before {
            stack.push_group(group(INSIDE));
            mark(stack, at);
            stack.pop_group();
        }
        stack.push_group(group(WINDOW));
        mark(stack, 8);
        let result = part(stack);
        mark(stack, 20);
        stack.pop_group();
        mark(stack, 21);

        result
    }

    /// Every mark with the cut it is drawn in and the groups round it.
    fn shown(
        stack: &Stack<Marks>,
    ) -> Vec<(u32, Rectangle, Vec<(Rectangle, Rectangle)>)> {
        let mut shown = Vec::new();

        for (at, layer) in stack.iter().enumerate() {
            let around = |group: &&Group| group.layers.contains(&at);
            let groups: Vec<_> = (stack.groups().iter().filter(around))
                .map(|group| (group.clip, group.effect.bounds))
                .collect();

            shown.extend(
                (layer.marks.iter())
                    .map(|mark| (*mark, layer.bounds, groups.clone())),
            );
        }

        shown
    }

    /// The groups as they are numbered, each with the one it is in.
    fn parents(stack: &Stack<Marks>) -> Vec<Option<usize>> {
        stack.groups().iter().map(|group| group.parent).collect()
    }

    #[test]
    fn a_part_is_drawn_again_as_it_was() {
        for merges in [false, true] {
            let mut stack = Stack::new();
            let [kept, _] = frame(&mut stack, 1, part);

            // Later frames have more or less before it: all its numbers are others.
            for before in [1, 3, 0, 2] {
                let mut anew = Stack::new();
                let _ = frame(&mut anew, before, part);

                if merges {
                    stack.merge();
                    anew.merge();
                }
                assert!(frame(&mut stack, before, |stack| stack.reuse(&kept)));
                if merges {
                    stack.merge();
                }

                assert_eq!(shown(&stack), shown(&anew));
                assert_eq!(parents(&stack), parents(&anew));
            }
        }
    }

    #[test]
    fn a_part_inside_is_taken_by_itself() {
        let mut stack = Stack::new();
        let [_, inner] = frame(&mut stack, 2, part);
        let around = |stack: &mut Stack<Marks>| {
            stack.push_kept();
            stack.push_group(group(INSIDE));
            assert!(stack.reuse(&inner));
            stack.pop_group();
            stack.pop_kept()
        };

        let outer = frame(&mut stack, 0, around);
        let marks: Vec<_> = shown(&stack).iter().map(|(at, ..)| *at).collect();
        // What is drawn in a layer after a group lies under it.
        assert_eq!(marks, [21, 8, 13, 20]);

        assert!(frame(&mut stack, 1, |stack| stack.reuse(&outer)));
        assert!(frame(&mut stack, 1, |stack| {
            stack.push_group(group(INSIDE));
            let is_taken = stack.reuse(&inner);
            stack.pop_group();
            is_taken
        }));
        let marks: Vec<_> = shown(&stack).iter().map(|(at, ..)| *at).collect();
        assert_eq!(marks, [21, 0, 8, 20, 13]);
    }

    #[test]
    fn a_part_is_not_drawn_where_it_did_not_stand() {
        let fresh = || {
            let mut stack = Stack::new();
            let [kept, _] = frame(&mut stack, 0, part);
            (stack, kept)
        };
        let count = |stack: &Stack<Marks>| shown(stack).len();

        let (mut stack, kept) = fresh();
        assert!(!frame(&mut stack, 0, |stack| {
            stack.push_clip(INSIDE);
            let is_taken = stack.reuse(&kept);
            stack.pop_clip();
            is_taken
        }));
        assert_eq!(count(&stack), 3, "another clip");

        let (mut stack, kept) = fresh();
        assert!(!frame(&mut stack, 0, |stack| {
            stack.push_transformation(Transformation::translate(1.0, 0.0));
            let is_taken = stack.reuse(&kept);
            stack.pop_transformation();
            is_taken
        }));
        assert_eq!(count(&stack), 3, "another place");

        let (mut stack, kept) = fresh();
        frame(&mut stack, 0, |_| ());
        assert!(!frame(&mut stack, 0, |stack| stack.reuse(&kept)));
        assert_eq!(count(&stack), 3, "it was not in the last frame");

        let (mut stack, kept) = fresh();
        let twice = frame(&mut stack, 0, |stack| {
            [stack.reuse(&kept), stack.reuse(&kept)]
        });
        assert_eq!(twice, [true, false], "it is one part");
        assert_eq!(count(&stack), 9);
    }

    #[test]
    fn a_part_is_held_and_taken_while_it_is_whole() {
        let held = |stack: &Stack<Marks>| -> Vec<_> {
            (stack.iter().filter(|layer| !layer.marks.is_empty()))
                .map(|layer| (layer.marks[0], layer.held))
                .collect()
        };
        let mut stack = Stack::new();
        let [kept, _] = frame(&mut stack, 0, part);
        let once = [(21, 0), (8, 0), (10, 1), (11, 1), (12, 1), (13, 1)];
        assert_eq!(held(&stack)[..6], once, "with the part inside of it");

        assert!(frame(&mut stack, 0, |stack| stack.reuse(&kept)));
        assert_eq!(held(&stack)[..6], once);

        let layer = (stack.layers.iter_mut())
            .find(|layer| layer.marks == [13])
            .expect("the layer of the part inside");
        layer.marks.push(GONE);
        assert!(!frame(&mut stack, 0, |stack| stack.reuse(&kept)));
        assert_eq!(shown(&stack).len(), 3, "nothing of it is drawn");
    }

    #[test]
    fn a_part_does_not_take_its_neighbours() {
        let whole = |stack: &mut Stack<Marks>| {
            stack.push_kept();
            mark(stack, 10);
            stack.pop_kept()
        };
        let mut stack = Stack::new();
        stack.reset(WINDOW);
        mark(&mut stack, 1);
        let kept = whole(&mut stack);
        mark(&mut stack, 2);
        stack.merge();

        stack.reset(WINDOW);
        assert!(stack.reuse(&kept));
        stack.merge();
        let marks: Vec<_> = shown(&stack).iter().map(|(at, ..)| *at).collect();
        assert_eq!(marks, [10]);
    }

    #[test]
    fn what_is_drawn_over_a_part_finds_its_place() {
        let moved = Transformation::translate(7.0, 5.0);
        let mut stack = Stack::<Marks>::new();
        stack.reset(WINDOW);
        let plain = stack.place();
        assert_eq!(
            (plain.clip, plain.transformation, plain.groups),
            (WINDOW, Transformation::IDENTITY, 0)
        );

        // A clip and a shift inside a group, as of a list that is scrolled and half gone.
        stack.push_group(group(WINDOW));
        stack.push_transformation(moved);
        stack.push_clip(INSIDE);
        mark(&mut stack, 1);
        let place = stack.place();
        assert_eq!(
            (place.clip, place.transformation, place.groups),
            (INSIDE * moved, moved, 1)
        );
        stack.pop_clip();
        stack.pop_transformation();
        stack.pop_group();
        assert_eq!(stack.place(), plain);

        // With the place alone the same is drawn later: the clip of the frame, then the shift.
        stack.push_clip(place.clip);
        stack.push_transformation(place.transformation);
        let again = stack.place();
        assert_eq!(
            (again.clip, again.transformation),
            (place.clip, place.transformation)
        );
    }

    #[test]
    fn a_frame_without_parts_is_not_held() {
        let mut stack = Stack::new();
        let _ = frame(&mut stack, 0, part);
        for _ in 0..3 {
            frame(&mut stack, 0, |_| ());
        }
        assert!(stack.last.layers.is_empty());
        assert_eq!(shown(&stack).len(), 3);
    }
}
