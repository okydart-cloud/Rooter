// Adds a pass of a rendered picture to those before it.

@group(0) @binding(0) var pass_image: texture_2d<f32>;
@group(0) @binding(1) var<storage, read_write> sums: array<vec4<f32>>;

@compute @workgroup_size(8, 8)
fn begin(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(pass_image);
    if (id.x < size.x && id.y < size.y) { sums[id.y * size.x + id.x] = textureLoad(pass_image, id.xy, 0); }
}

@compute @workgroup_size(8, 8)
fn add(@builtin(global_invocation_id) id: vec3<u32>) {
    let size = textureDimensions(pass_image);
    if (id.x < size.x && id.y < size.y) { sums[id.y * size.x + id.x] += textureLoad(pass_image, id.xy, 0); }
}
