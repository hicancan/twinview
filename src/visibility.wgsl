@group(0) @binding(0) var scene_depth:texture_depth_2d;
@group(0) @binding(1) var nearest_depth:sampler_comparison;

struct V {
    @builtin(position) position:vec4<f32>,
    @location(0) @interpolate(flat) probe:vec4<f32>,
}

@vertex fn vs(@builtin(vertex_index) v:u32, @builtin(instance_index) i:u32,
              @location(0) probe:vec4<f32>)->V {
    // One texel per point, top-to-bottom rows, aligned for buffer copies.
    var quad = array<vec2<f32>,6>(
        vec2<f32>(0.,0.), vec2<f32>(0.,1.), vec2<f32>(1.,0.),
        vec2<f32>(1.,0.), vec2<f32>(0.,1.), vec2<f32>(1.,1.));
    let pixel=vec2<f32>(f32(i%64u),f32(i/64u))+quad[v];
    return V(vec4<f32>(pixel*vec2<f32>(2./64.,-2./64.)+vec2<f32>(-1.,1.),0.,1.),probe);
}

@fragment fn fs(i:V)->@location(0)vec4<f32> {
    if i.probe.w==0. { return vec4<f32>(0.); }
    // A nearest comparison samples actual hardware depth on WebGL 2 as
    // well as WebGPU/native, where loading a raw depth texel is also available.
    let visible=textureSampleCompareLevel(scene_depth,nearest_depth,i.probe.xy,i.probe.z);
    return vec4<f32>(visible,0.,0.,1.);
}
