//! Draw a part of the window as one picture, then make it paler, blur it, recolor
//! it, cut its corners or turn it.
//!
//! # Example
//! ```no_run
//! # mod iced { pub mod widget { pub use iced_widget::*; } pub use iced_widget::core::Degrees; pub use iced_widget::core::renderer::Filter; }
//! # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
//! use iced::widget::{button, column, group};
//! use iced::{Degrees, Filter};
//!
//! fn view<'a>() -> Element<'a, ()> {
//!     column![
//!         // The words and the plate fade together.
//!         group(button("Not now")).opacity(0.4),
//!         // Turned, and still a button: a click finds it where it is seen.
//!         group(button("Askew").on_press(())).rotate(Degrees(-6.0)),
//!         // Frosted glass over whatever is under it.
//!         group("Glass").backdrop(Filter::NONE.blur(12.0)).radius(8.0),
//!     ]
//!     .into()
//! }
//! ```
use crate::core;
use crate::core::border;
use crate::core::layout;
use crate::core::mouse;
use crate::core::overlay;
use crate::core::renderer::{self, Blend, Filter};
use crate::core::widget::Tree;
use crate::core::widget::tree;
use crate::core::{
    Affine, Clipboard, Element, Event, Layout, Length, Point, Radians,
    Rectangle, Shadow, Shell, Size, Vector, Widget,
};

/// A widget that draws its content as one picture; the effects of CSS are done to the picture.
///
/// The content keeps its place in the layout whatever is done to it, and it is clicked where it is
/// seen. While nothing is changed, it is drawn as if the [`Group`] was not there.
pub struct Group<'a, Message, Theme = crate::Theme, Renderer = crate::Renderer>
{
    content: Element<'a, Message, Theme, Renderer>,
    opacity: f32,
    filter: Filter,
    shadows: Vec<Shadow>,
    backdrop: Filter,
    radius: border::Radius,
    clip: bool,
    blend: Blend,
    isolate: bool,
    translate: Vector,
    rotate: Radians,
    scale: Vector,
    transform: Affine,
    origin: Point,
}

impl<'a, Message, Theme, Renderer> Group<'a, Message, Theme, Renderer> {
    /// Creates a new [`Group`] with the given content.
    pub fn new(
        content: impl Into<Element<'a, Message, Theme, Renderer>>,
    ) -> Self {
        Self {
            content: content.into(),
            opacity: 1.0,
            filter: Filter::NONE,
            shadows: Vec::new(),
            backdrop: Filter::NONE,
            radius: border::Radius::default(),
            clip: false,
            blend: Blend::Normal,
            isolate: false,
            translate: Vector::ZERO,
            rotate: Radians(0.0),
            scale: Vector::new(1.0, 1.0),
            transform: Affine::IDENTITY,
            origin: Point::new(0.5, 0.5),
        }
    }

    /// `opacity`: how much of the picture is seen, from `0.0` to `1.0`.
    #[must_use]
    pub fn opacity(mut self, opacity: f32) -> Self {
        self.opacity = opacity;
        self
    }

    /// `filter`: what is done to the picture.
    #[must_use]
    pub fn filter(mut self, filter: Filter) -> Self {
        self.filter = filter;
        self
    }

    /// `filter: blur()`: the standard deviation of the blur, in logical pixels.
    #[must_use]
    pub fn blur(mut self, deviation: f32) -> Self {
        self.filter = self.filter.blur(deviation);
        self
    }

    /// `filter: drop-shadow()`: a shadow of everything that is seen in the picture, by
    /// its shape and not by its box, after the rest of the [`filter`](Self::filter). It may be called
    /// more than once; the first shadow lies on top.
    ///
    /// The content is drawn once more for each, so a shadow is for one thing and not for a thousand.
    #[must_use]
    pub fn drop_shadow(mut self, shadow: impl Into<Shadow>) -> Self {
        self.shadows.push(shadow.into());
        self
    }

    /// `mix-blend-mode`: how the picture is laid on what is under it.
    #[must_use]
    pub fn blend(mut self, blend: Blend) -> Self {
        self.blend = blend;
        self
    }

    /// `isolation: isolate`: what is blended in the content is not blended with what
    /// is under it.
    #[must_use]
    pub fn isolate(mut self, isolate: bool) -> Self {
        self.isolate = isolate;
        self
    }

    /// `backdrop-filter`: what is done to the part of the window under the box of the content.
    #[must_use]
    pub fn backdrop(mut self, backdrop: Filter) -> Self {
        self.backdrop = backdrop;
        self
    }

    /// `border-radius`: the corners [`clip`](Self::clip) and [`backdrop`](Self::backdrop) are cut by.
    #[must_use]
    pub fn radius(mut self, radius: impl Into<border::Radius>) -> Self {
        self.radius = radius.into();
        self
    }

    /// `clip-path: inset(0 round …)`: whether the picture is cut by its box, with the round corners
    /// of it. A blur is cut too; for a soft edge put the group that cuts inside of the one that
    /// blurs, as `overflow: hidden` with a `filter` looks in a browser.
    #[must_use]
    pub fn clip(mut self, clip: bool) -> Self {
        self.clip = clip;
        self
    }

    /// `translate`: a move of the picture.
    #[must_use]
    pub fn translate(mut self, translate: impl Into<Vector>) -> Self {
        self.translate = translate.into();
        self
    }

    /// `rotate`: a clockwise turn around the [`origin`](Self::origin).
    #[must_use]
    pub fn rotate(mut self, angle: impl Into<Radians>) -> Self {
        self.rotate = angle.into();
        self
    }

    /// `scale`: a stretch of the picture. A picture that grows loses its sharpness; the
    /// [`Float`](crate::Float) widget draws its content larger instead.
    #[must_use]
    pub fn scale(mut self, scale: impl Into<Vector>) -> Self {
        self.scale = scale.into();
        self
    }

    /// `transform`: anything else, done before the scale, the turn and the move.
    #[must_use]
    pub fn transform(mut self, transform: Affine) -> Self {
        self.transform = transform;
        self
    }

    /// `transform-origin`: the point that stays, in shares of the box; its middle by default.
    #[must_use]
    pub fn origin(mut self, origin: impl Into<Point>) -> Self {
        self.origin = origin.into();
        self
    }

    /// What is asked of the renderer for a content in the given box.
    fn placed(&self, bounds: Rectangle) -> renderer::Group {
        let origin = Point::new(
            bounds.x + bounds.width * self.origin.x,
            bounds.y + bounds.height * self.origin.y,
        );
        let transform = if self.transform == Affine::IDENTITY
            && self.rotate.0 == 0.0
            && self.scale == Vector::new(1.0, 1.0)
        {
            Affine::IDENTITY
        } else {
            self.transform
                .then(Affine::scale(self.scale.x, self.scale.y))
                .then(Affine::rotate(self.rotate))
                .around(origin)
        };

        renderer::Group {
            radius: self.radius,
            clip: self.clip,
            opacity: self.opacity,
            filter: self.filter,
            backdrop: self.backdrop,
            blend: self.blend,
            isolate: self.isolate,
            transform: transform
                .then(Affine::translate(self.translate.x, self.translate.y)),
            ..renderer::Group::new(bounds)
        }
    }
}

/// Where the mouse is for a content that has been turned.
fn seen_from(group: &renderer::Group, cursor: mouse::Cursor) -> mouse::Cursor {
    if group.transform == Affine::IDENTITY {
        return cursor;
    }

    let Some(back) = group.transform.inverse() else {
        return mouse::Cursor::Unavailable;
    };

    match cursor {
        mouse::Cursor::Available(point) => {
            mouse::Cursor::Available(back.apply(point))
        }
        mouse::Cursor::Levitating(point) => {
            mouse::Cursor::Levitating(back.apply(point))
        }
        mouse::Cursor::Unavailable => mouse::Cursor::Unavailable,
    }
}

/// The part of the content that may be seen in `viewport`: also what a blur carries into it.
fn seen_in(group: &renderer::Group, viewport: &Rectangle) -> Rectangle {
    let reach = group.filter.reach();

    match group.transform.inverse() {
        Some(back) => back.around_bounds(*viewport).expand(reach),
        None => *viewport,
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Group<'_, Message, Theme, Renderer>
where
    Renderer: core::Renderer,
{
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn core::widget::Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let group = self.placed(layout.bounds());

        self.content.as_widget_mut().update(
            tree,
            event,
            layout,
            seen_from(&group, cursor),
            renderer,
            clipboard,
            shell,
            &seen_in(&group, viewport),
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let group = self.placed(layout.bounds());

        self.content.as_widget().mouse_interaction(
            tree,
            layout,
            seen_from(&group, cursor),
            &seen_in(&group, viewport),
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        let group = self.placed(bounds);
        let cursor = seen_from(&group, cursor);
        let viewport = seen_in(&group, viewport);

        renderer::draw_with_shadows(
            renderer,
            group,
            &self.shadows,
            &viewport,
            |renderer, viewport| {
                self.content.as_widget().draw(
                    tree, renderer, theme, style, layout, cursor, viewport,
                );
            },
        );
    }

    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, Message, Theme, Renderer>> {
        let group = self.placed(layout.bounds());
        // What opens from the content is not turned; it goes where the middle of the content went.
        let middle = layout.bounds().center();
        let moved = group.transform.apply(middle) - middle;

        self.content.as_widget_mut().overlay(
            tree,
            layout,
            renderer,
            viewport,
            translation + moved,
        )
    }
}

impl<'a, Message, Theme, Renderer> From<Group<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: core::Renderer + 'a,
{
    fn from(group: Group<'a, Message, Theme, Renderer>) -> Self {
        Element::new(group)
    }
}
