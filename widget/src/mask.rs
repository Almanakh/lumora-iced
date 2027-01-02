//! Show of a part of the window only what is under a mask.
//!
//! # Example
//! ```no_run
//! # mod iced { pub mod widget { pub use iced_widget::*; } pub use iced_widget::core::{Color, Length, Degrees}; pub use iced_widget::core::gradient; }
//! # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
//! use iced::widget::{container, mask, space, text};
//! use iced::{gradient, Color, Degrees, Length};
//!
//! fn view<'a>() -> Element<'a, ()> {
//!     // The words fade to nothing at their end.
//!     let fade = gradient::Linear::new(Degrees(90.0))
//!         .add_stop(0.6, Color::BLACK)
//!         .add_stop(1.0, Color::TRANSPARENT);
//!
//!     mask(
//!         text("A line that is longer than its room"),
//!         container(space())
//!             .width(Length::Fill)
//!             .height(Length::Fill)
//!             .style(move |_| container::background(fade)),
//!     )
//!     .into()
//! }
//! ```
use crate::core;
use crate::core::layout;
use crate::core::mouse;
use crate::core::overlay;
use crate::core::renderer::{self, Blend};
use crate::core::widget::Tree;
use crate::core::{
    Clipboard, Element, Event, Layout, Length, Point, Rectangle, Shell, Size,
    Vector, Widget,
};

/// A widget that shows its content only where its mask is: `mask` of CSS.
///
/// The mask is another widget, laid out in the box of the content. It is not seen itself: where it is
/// opaque the content is whole, where it is half clear the content is pale, and where there is nothing
/// the content is not there. Its colors mean nothing. It hears no mouse: the content is clicked where
/// it was before, as in a browser. With [`clip_path`] it is clicked only where it is seen.
pub struct Mask<'a, Message, Theme = crate::Theme, Renderer = crate::Renderer> {
    content: Element<'a, Message, Theme, Renderer>,
    mask: Element<'a, Message, Theme, Renderer>,
    hit: Option<Box<dyn Fn(Point, Size) -> bool + 'a>>,
}

impl<'a, Message, Theme, Renderer> Mask<'a, Message, Theme, Renderer> {
    /// Creates a new [`Mask`] of the given content.
    pub fn new(
        content: impl Into<Element<'a, Message, Theme, Renderer>>,
        mask: impl Into<Element<'a, Message, Theme, Renderer>>,
    ) -> Self {
        Self {
            content: content.into(),
            mask: mask.into(),
            hit: None,
        }
    }

    /// Sets where the content hears the mouse: a place from the corner of its box, and the size of the
    /// box.
    #[must_use]
    pub fn hit(mut self, hit: impl Fn(Point, Size) -> bool + 'a) -> Self {
        self.hit = Some(Box::new(hit));
        self
    }

    /// The mouse for the content. Where the content is cut away, the mouse is over something else.
    fn cursor(
        &self,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
    ) -> mouse::Cursor {
        let bounds = layout.bounds();
        let heard = self.hit.as_ref().is_none_or(|hit| {
            cursor
                .position_in(bounds)
                .is_none_or(|place| hit(place, bounds.size()))
        });

        if heard { cursor } else { cursor.levitate() }
    }
}

fn first(layout: Layout<'_>) -> Layout<'_> {
    layout.children().next().expect("The content of a mask")
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Mask<'_, Message, Theme, Renderer>
where
    Renderer: core::Renderer,
{
    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content), Tree::new(&self.mask)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(&[&self.content, &self.mask]);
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
        let content = self.content.as_widget_mut().layout(
            &mut tree.children[0],
            renderer,
            limits,
        );
        let size = content.size();
        let mask = self.mask.as_widget_mut().layout(
            &mut tree.children[1],
            renderer,
            &layout::Limits::new(Size::ZERO, size),
        );

        layout::Node::with_children(size, vec![content, mask])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn core::widget::Operation,
    ) {
        self.content.as_widget_mut().operate(
            &mut tree.children[0],
            first(layout),
            renderer,
            operation,
        );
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
        let cursor = self.cursor(layout, cursor);

        self.content.as_widget_mut().update(
            &mut tree.children[0],
            event,
            first(layout),
            cursor,
            renderer,
            clipboard,
            shell,
            viewport,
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
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            first(layout),
            self.cursor(layout, cursor),
            viewport,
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
        let whole = renderer::Group {
            isolate: true,
            ..renderer::Group::new(bounds)
        };
        let mask = renderer::Group {
            blend: Blend::Mask,
            ..renderer::Group::new(bounds)
        };

        renderer.with_group(whole, |renderer| {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                style,
                first(layout),
                self.cursor(layout, cursor),
                viewport,
            );

            renderer.with_group(mask, |renderer| {
                self.mask.as_widget().draw(
                    &tree.children[1],
                    renderer,
                    theme,
                    style,
                    layout.children().nth(1).expect("The mask"),
                    mouse::Cursor::Unavailable,
                    viewport,
                );
            });
        });
    }

    fn overlay<'a>(
        &'a mut self,
        tree: &'a mut Tree,
        layout: Layout<'a>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'a, Message, Theme, Renderer>> {
        // What opens from the content is over the window, and no mask is there.
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            first(layout),
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message, Theme, Renderer> From<Mask<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: core::Renderer + 'a,
{
    fn from(mask: Mask<'a, Message, Theme, Renderer>) -> Self {
        Element::new(mask)
    }
}

#[cfg(feature = "canvas")]
mod path {
    use super::Mask;
    use crate::Canvas;
    use crate::canvas::{self, Path};
    use crate::core::{Color, Element, Length, Point, Rectangle, Size, mouse};
    use crate::graphics::geometry;

    use std::rc::Rc;

    /// The shape of a cut, filled.
    struct Cut<'a>(Rc<dyn Fn(Size) -> Path + 'a>);

    impl<Message, Theme, Renderer> canvas::Program<Message, Theme, Renderer>
        for Cut<'_>
    where
        Renderer: geometry::Renderer,
    {
        type State = ();

        fn draw(
            &self,
            _state: &(),
            renderer: &Renderer,
            _theme: &Theme,
            bounds: Rectangle,
            _cursor: mouse::Cursor,
        ) -> Vec<canvas::Geometry<Renderer>> {
            let mut frame = canvas::Frame::new(renderer, bounds.size());
            frame.fill(&(self.0)(bounds.size()), Color::BLACK);

            vec![frame.into_geometry()]
        }
    }

    /// Creates a [`Mask`] that cuts the content by a shape: `clip-path` of CSS.
    ///
    /// The shape is made for the size of the content, from its corner. The content is clicked only
    /// inside of it.
    pub fn clip_path<'a, Message, Theme, Renderer>(
        content: impl Into<Element<'a, Message, Theme, Renderer>>,
        shape: impl Fn(Size) -> Path + 'a,
    ) -> Mask<'a, Message, Theme, Renderer>
    where
        Message: 'a,
        Theme: 'a,
        Renderer: geometry::Renderer + 'a,
    {
        let shape: Rc<dyn Fn(Size) -> Path + 'a> = Rc::new(shape);
        let cut = Canvas::new(Cut(shape.clone()))
            .width(Length::Fill)
            .height(Length::Fill);

        Mask::new(content, cut)
            .hit(move |place, size| contains(&shape(size), place))
    }

    /// Whether a point is inside of a filled path: how many times its edge goes around the point.
    fn contains(path: &Path, point: Point) -> bool {
        use geometry::path::lyon_path::iterator::PathIterator;

        const PRECISION: f32 = 0.1;

        let mut turns = 0;
        for event in path.raw().iter().flattened(PRECISION) {
            use geometry::path::lyon_path::Event;

            let (from, to) = match event {
                Event::Line { from, to } => (from, to),
                // A filled path is closed, whether it says so or not
                Event::End { last, first, .. } => (last, first),
                _ => continue,
            };
            let side = (to.x - from.x) * (point.y - from.y)
                - (point.x - from.x) * (to.y - from.y);

            if from.y <= point.y && to.y > point.y && side > 0.0 {
                turns += 1;
            } else if from.y > point.y && to.y <= point.y && side < 0.0 {
                turns -= 1;
            }
        }

        turns != 0
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_shape_is_hit_inside_of_it() {
            let circle = Path::circle(Point::new(50.0, 50.0), 50.0);
            assert!(contains(&circle, Point::new(50.0, 50.0)));
            assert!(contains(&circle, Point::new(86.0, 50.0)));
            assert!(contains(&circle, Point::new(50.0, 1.0)));
            assert!(!contains(&circle, Point::new(5.0, 5.0)));
            assert!(!contains(&circle, Point::new(101.0, 50.0)));

            // Not closed, and bent inwards
            let arrow = Path::new(|path| {
                path.move_to(Point::new(0.0, 0.0));
                path.line_to(Point::new(100.0, 50.0));
                path.line_to(Point::new(0.0, 100.0));
                path.line_to(Point::new(40.0, 50.0));
            });
            assert!(contains(&arrow, Point::new(60.0, 50.0)));
            assert!(contains(&arrow, Point::new(20.0, 20.0)));
            assert!(!contains(&arrow, Point::new(20.0, 50.0)));
            assert!(!contains(&arrow, Point::new(90.0, 20.0)));
        }
    }
}

#[cfg(feature = "canvas")]
pub use path::clip_path;
