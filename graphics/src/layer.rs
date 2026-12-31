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
                target = candidate;
                target_start = start;
                target_index = current;
                current -= 1;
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
        content =
            join(content, some(area(layers, groups, inside).painted));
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
