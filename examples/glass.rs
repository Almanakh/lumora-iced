//! A frosted card over a busy ground, a badge that is turned, and a slider for the blur.
//!
//! `cargo run --example glass`
use iced::widget::{
    button, center, column, container, group, row, slider, space, stack, text,
};
use iced::{Color, Degrees, Element, Fill, Filter, Theme, border, color};

fn main() -> iced::Result {
    iced::application(Glass::default, Glass::update, Glass::view)
        .title("lumora-iced: glass")
        .theme(Theme::Dark)
        .window_size((640.0, 400.0))
        .run()
}

struct Glass {
    blur: f32,
    pressed: u32,
}

impl Default for Glass {
    fn default() -> Self {
        Self {
            blur: 12.0,
            pressed: 0,
        }
    }
}

#[derive(Debug, Clone)]
enum Message {
    Blur(f32),
    Press,
}

impl Glass {
    fn update(&mut self, message: Message) {
        match message {
            Message::Blur(blur) => self.blur = blur,
            Message::Press => self.pressed += 1,
        }
    }

    fn view(&self) -> Element<'_, Message> {
        let card = column![
            text("Frosted glass").size(26),
            text("What is under the card is blurred, the card is not."),
            slider(0.0..=30.0, self.blur, Message::Blur),
            // Turned as one picture, and still pressed where it is seen.
            group(
                button(text!("Pressed {} times", self.pressed))
                    .on_press(Message::Press)
            )
            .rotate(Degrees(-4.0)),
            // The words and the plate of the button fade together.
            group(button("Not now").on_press(Message::Press)).opacity(0.5),
        ]
        .spacing(14);

        let plate = container(card).width(320).padding(24).style(|_| {
            container::background(Color::from_rgba(0.05, 0.05, 0.1, 0.45))
                .border(border::rounded(18))
        });

        stack![
            ground(),
            center(
                group(plate)
                    .backdrop(Filter::NONE.blur(self.blur).saturate(1.4))
                    .radius(18)
            ),
        ]
        .into()
    }
}

/// Stripes of colour, so that there is something to blur.
fn ground<'a>() -> Element<'a, Message> {
    let colors = [
        color!(0xe05a3a),
        color!(0xffb020),
        color!(0x2fb37a),
        color!(0x3b6ef0),
        color!(0x8a4fff),
    ];

    row((0..15).map(|stripe| {
        container(space())
            .width(Fill)
            .height(Fill)
            .style(move |_| container::background(colors[stripe % 5]))
            .into()
    }))
    .into()
}
