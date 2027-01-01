struct Globals {
    transform: mat4x4<f32>,
    scale: f32,
}

@group(0) @binding(0) var<uniform> globals: Globals;

fn rounded_box_sdf(p: vec2<f32>, size: vec2<f32>, corners: vec4<f32>) -> f32 {
    var box_half = select(corners.yz, corners.xw, p.x > 0.0);
    var corner = select(box_half.y, box_half.x, p.y > 0.0);
    var q = abs(p) - size + corner;
    return min(max(q.x, q.y), 0.0) + length(max(q, vec2(0.0))) - corner;
}

/// The corner of a quad, moved to the edge of the pixels the quad may paint: what
/// is hidden under other quads costs nothing.
fn clipped(corner: vec4<f32>, clip: vec4<u32>) -> vec4<f32> {
    return vec4<f32>(
        clamp(corner.xy, vec2<f32>(clip.xy), vec2<f32>(clip.zw)),
        corner.zw
    );
}
