// Lumora: a part of the window laid as one picture. The numbers are counted in
// `group.rs`; the same is done by the processor in `tiny_skia/src/group.rs`.

struct Step {
    // The rectangle that is painted, in pixels of the target.
    area: vec4<f32>,
    // The size of the target, and of the picture that is read.
    sizes: vec4<f32>,
    // From a pixel of the target to a pixel of the picture: a share and a move.
    source: vec4<f32>,
    // Past this rectangle of the picture its last pixels go on.
    edge: vec4<f32>,
    // The same for what is under the glass; the size of that picture is in `under_size`.
    under: vec4<f32>,
    under_edge: vec4<f32>,
    under_size: vec4<f32>,
    // The direction of a blur, its deviation and radius.
    blur: vec4<f32>,
    // The way from the screen back to the group before it was turned, by rows.
    back_x: vec4<f32>,
    back_y: vec4<f32>,
    // The box of the group and its corners.
    box: vec4<f32>,
    radius: vec4<f32>,
    color: array<vec4<f32>, 3>,
    under_color: array<vec4<f32>, 3>,
    // Opacity, whether the box cuts, whether there is a picture, whether there is glass.
    flags: vec4<f32>,
    // Pixels of the screen in a pixel of the group.
    fine: vec4<f32>,
}

@group(0) @binding(0) var<uniform> step: Step;
@group(0) @binding(1) var smooth_sampler: sampler;
@group(1) @binding(0) var picture: texture_2d<f32>;
@group(1) @binding(1) var under: texture_2d<f32>;

@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    var corners = array<vec2<f32>, 6>(
        vec2(0.0, 0.0), vec2(1.0, 0.0), vec2(1.0, 1.0),
        vec2(0.0, 0.0), vec2(1.0, 1.0), vec2(0.0, 1.0),
    );
    let at = (step.area.xy + corners[index] * step.area.zw) / step.sizes.xy;

    return vec4<f32>(at.x * 2.0 - 1.0, 1.0 - at.y * 2.0, 0.0, 1.0);
}

fn read(at: vec2<f32>) -> vec4<f32> {
    let held = clamp(at, step.edge.xy, step.edge.zw);
    return textureSampleLevel(picture, smooth_sampler, held / step.sizes.zw, 0.0);
}

// A copy, also a halving: then a pixel lies between four of the picture.
@fragment
fn fs_copy(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return read(at.xy * step.source.x + step.source.yz);
}

@fragment
fn fs_blur(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let here = at.xy * step.source.x + step.source.yz;
    let radius = i32(step.blur.w);
    var sum = read(here);
    var whole = 1.0;

    for (var i = 1; i <= radius; i++) {
        let distance = f32(i) / step.blur.z;
        let share = exp(-0.5 * distance * distance);
        let aside = step.blur.xy * f32(i);
        sum += (read(here + aside) + read(here - aside)) * share;
        whole += 2.0 * share;
    }

    return sum / whole;
}

fn recolored(pixel: vec4<f32>, color: array<vec4<f32>, 3>) -> vec4<f32> {
    let mixed = vec3<f32>(
        dot(color[0], pixel),
        dot(color[1], pixel),
        dot(color[2], pixel),
    );
    return vec4<f32>(clamp(mixed, vec3(0.0), vec3(pixel.a)), pixel.a);
}

// How far a point is from the box with its round corners; less than nothing inside of it.
fn outside(point: vec2<f32>) -> f32 {
    let half_size = step.box.zw / 2.0;
    let at = point - step.box.xy - half_size;
    let row = select(step.radius.wz, step.radius.xy, at.y < 0.0);
    let radius = min(select(row.y, row.x, at.x < 0.0), min(half_size.x, half_size.y));
    let past = abs(at) - half_size + radius;

    return length(max(past, vec2(0.0))) + min(max(past.x, past.y), 0.0) - radius;
}

@fragment
fn fs_lay(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    let here = vec2<f32>(
        dot(step.back_x.xy, at.xy) + step.back_x.z,
        dot(step.back_y.xy, at.xy) + step.back_y.z,
    );
    let inside = clamp(0.5 - outside(here) * step.fine.x, 0.0, 1.0);

    var over = vec4<f32>(0.0);
    if step.flags.z > 0.0 {
        let spot = here * step.source.x + step.source.yz;
        // Past the edge of the picture there is nothing, and its last pixel fades into that.
        let far = min(spot, step.sizes.zw - spot) + 0.5;
        let seen = clamp(far.x, 0.0, 1.0) * clamp(far.y, 0.0, 1.0);
        over = recolored(read(spot) * seen, step.color);
    }
    if step.flags.y > 0.0 {
        over *= inside;
    }
    if step.flags.w > 0.0 {
        let spot = clamp(
            at.xy * step.under.x + step.under.yz,
            step.under_edge.xy,
            step.under_edge.zw,
        );
        let glass = textureSampleLevel(under, smooth_sampler, spot / step.under_size.xy, 0.0);
        over += recolored(glass, step.under_color) * (1.0 - over.a) * inside;
    }

    return over * step.flags.x;
}
