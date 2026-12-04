@group(0) @binding(0) var raster: texture_2d<f32>;
@group(0) @binding(1) var upscale_sampler: sampler;

struct Out {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex fn vs(@builtin(vertex_index) index: u32) -> Out {
    let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
    return Out(vec4<f32>(corner * 2. - 1., 0., 1.), vec2<f32>(corner.x, 1. - corner.y));
}

@fragment fn fs(i: Out) -> @location(0) vec4<f32> {
    return textureSampleLevel(raster, upscale_sampler, i.uv, 0.);
}
