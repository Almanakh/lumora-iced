//! One smoothing pass for many layers.
//!
//! iced smooths the shapes of every layer in a picture of the whole window: clear, draw, resolve, lay
//! it over the frame, and open the frame again. A window has dozens of layers with an icon or two, so
//! most of what the processor sent was these passes. Shapes that do not touch each other take one
//! picture together: each layer still lays its own part at its own turn, so what is over what does not
//! change, and neither does a pixel.
use crate::core::Rectangle;

/// With more shapes than this in a layer, their common box stands for them all.
const APART: usize = 32;

/// The parts of the picture the shapes of a layer take, none over another: a part laid twice would
/// blend twice.
pub fn apart(mut parts: Vec<Rectangle<u32>>) -> Vec<Rectangle<u32>> {
    if parts.len() > APART {
        return parts.into_iter().reduce(union).into_iter().collect();
    }

    let mut i = 0;
    while i < parts.len() {
        match (i + 1..parts.len()).find(|j| touch(&parts[i], &parts[*j])) {
            Some(j) => {
                let other = parts.swap_remove(j);
                parts[i] = union(parts[i], other);
                // The box has grown: what stood clear of it may not any more.
                i = 0;
            }
            None => i += 1,
        }
    }

    parts
}

/// Which layers share a picture, in order: the index of the first layer of each picture. A layer
/// whose parts touch what is in the picture already starts the next one.
pub fn pictures(layers: &[Vec<Rectangle<u32>>]) -> Vec<usize> {
    let mut starts = Vec::new();
    let mut taken: Vec<Rectangle<u32>> = Vec::new();

    for (at, parts) in layers.iter().enumerate() {
        let meets = parts
            .iter()
            .any(|part| taken.iter().any(|other| touch(part, other)));

        if starts.is_empty() || meets {
            starts.push(at);
            taken.clear();
        }

        taken.extend(parts);
    }

    starts
}

fn touch(a: &Rectangle<u32>, b: &Rectangle<u32>) -> bool {
    a.x < b.x + b.width
        && b.x < a.x + a.width
        && a.y < b.y + b.height
        && b.y < a.y + a.height
}

fn union(a: Rectangle<u32>, b: Rectangle<u32>) -> Rectangle<u32> {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));

    Rectangle {
        x,
        y,
        width: (a.x + a.width).max(b.x + b.width) - x,
        height: (a.y + a.height).max(b.y + b.height) - y,
    }
}
