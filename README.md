# lumora-iced

**A fork of [iced](https://github.com/iced-rs/iced) 0.14 that can blur, frost, fade and turn whole parts of
a window, the way CSS does.**

This is not iced itself. iced is made by Héctor Ramón and the iced contributors, and nearly everything here
is their work. The fork is made for [Lumora](https://lumoradaw.com), a music program whose window is drawn
with it. Please bring what is wrong with the fork to the fork, not to them.

![A window with a frosted card over stripes of colour; a button on it is turned, another is pale](https://raw.githubusercontent.com/Almanakh/lumora-iced/main/images/glass.png)

## Install

```toml
[dependencies]
iced = { package = "lumora-iced", version = "0.14" }
```

In code it is still `iced`. A program written for iced 0.14 builds with no other change.

Libraries of widgets made for iced ask for iced itself. If you use any, take this repository in its place,
and they stand on it too:

```toml
[dependencies]
iced = "0.14"

[patch.crates-io]
iced = { git = "https://github.com/Almanakh/lumora-iced" }
iced_core = { git = "https://github.com/Almanakh/lumora-iced" }
iced_debug = { git = "https://github.com/Almanakh/lumora-iced" }
iced_futures = { git = "https://github.com/Almanakh/lumora-iced" }
iced_graphics = { git = "https://github.com/Almanakh/lumora-iced" }
iced_program = { git = "https://github.com/Almanakh/lumora-iced" }
iced_renderer = { git = "https://github.com/Almanakh/lumora-iced" }
iced_runtime = { git = "https://github.com/Almanakh/lumora-iced" }
iced_tiny_skia = { git = "https://github.com/Almanakh/lumora-iced" }
iced_wgpu = { git = "https://github.com/Almanakh/lumora-iced" }
iced_widget = { git = "https://github.com/Almanakh/lumora-iced" }
iced_winit = { git = "https://github.com/Almanakh/lumora-iced" }
cryoglyph = { git = "https://github.com/Almanakh/lumora-iced" }
```

If your program also takes `iced_test`, `iced_highlighter`, `iced_selector` or another package of iced by itself,
add its line. A package of iced left without one brings a second iced, and their types do not fit together.

## What is new

`iced::widget::group` draws a part of the window as one picture and then changes the picture:

```rust
use iced::widget::{button, column, group};
use iced::{Degrees, Element, Filter};

fn view<'a>() -> Element<'a, ()> {
    column![
        // The words and the plate fade together.
        group(button("Not now")).opacity(0.4),
        // Turned, and still a button: a click finds it where it is seen.
        group(button("Askew").on_press(())).rotate(Degrees(-6.0)),
        // Frosted glass over whatever is under it.
        group("Glass").backdrop(Filter::NONE.blur(12.0)).radius(8.0),
    ]
    .into()
}
```

| In CSS | Here |
|---|---|
| `opacity` | `.opacity(0.4)` |
| `filter: blur() brightness() contrast() saturate() grayscale() sepia() invert() hue-rotate()` | `.filter(Filter::NONE.blur(4.0).sepia(1.0))` |
| `backdrop-filter` | `.backdrop(…)` |
| `filter: drop-shadow()` | `.drop_shadow(Shadow { … })`: by the shape of what is seen; `blur_radius` is twice the number of CSS |
| `mix-blend-mode`, `isolation: isolate` | `.blend(Blend::Multiply)`, `.isolate()` |
| `clip-path: inset(0 round 12px)` | `.clip(true).radius(12)` |
| `clip-path: circle()`, `polygon()`, `path()` | `clip_path(content, \|size\| Path::circle(…))`, with the feature `canvas` |
| `mask` | `mask(content, mask)`: any widget, seen or not seen by how opaque it is |
| `transform: translate() rotate() scale() skew()` | `.translate(…)`, `.rotate(…)`, `.scale(…)`, `.transform(Affine::skew(…))` |
| `transform-origin` | `.origin([0.0, 1.0])` |

Both renderers, the one on the graphics card and the one without it, draw the same picture; it is compared
with Chromium on every change. `cargo run --example glass` shows it in a window.

Besides:

- **A graphics card that is lost** (its driver was updated or has crashed) does not end the program: the windows
  go on with the same card, with another one or without any.
- **Without a graphics card** only what has changed is painted again, and nothing of what is hidden under other
  plates. A window at rest costs nothing.
- **Letters** have the weight they have in a browser: light words on a dark ground are not thin any more.
- **Shapes of `canvas`** are smoothed together, not layer by layer: many small icons cost much less.
- **A press** is given to what was under the mouse when it was made, also in a busy window and in one that has
  just come back from the taskbar.
- **Fixes** of iced made after 0.14 are carried over. They are listed in the
  [change log](https://github.com/Almanakh/lumora-iced/blob/main/CHANGELOG.md).

## What to know

- A blur takes time without a graphics card: some 5 ms for a frosted plate of 400 × 300, 30 ms for one of
  1000 × 700, each time something changes under it. With a card it is cheap. A `group` that changes nothing costs nothing.
- A group is a picture: `scale` above 1 makes it softer, it is not drawn anew. For that iced has `float`.
- What is blended or cut is a picture too. On a graphics card the edge of a path is smooth when the application is set
  to `antialiasing`, as on any canvas.
- The version follows iced: 0.14.x is iced 0.14. It is built on commit `df71aa93` of their branch 0.14.

Rust 1.88 or newer. The rest is as in iced: its [documentation](https://docs.rs/iced/0.14),
[book](https://book.iced.rs) and [examples](https://github.com/iced-rs/iced/tree/0.14/examples).

## Licence

MIT, as iced: `LICENSE` names its authors, and they stay named. The letters of the graphics card are drawn by
a fork of [cryoglyph](https://github.com/iced-rs/cryoglyph): MIT, Apache-2.0 or Zlib.
