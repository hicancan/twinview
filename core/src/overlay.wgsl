struct OverlayFrame {
    vp: mat4x4<f32>,
    heights: array<vec4<f32>,5>,
    pixels: vec4<f32>, // physical width, height, output is linear, canonical base
    light: vec4<f32>, // direction XYZ, intensity
    light_color: vec4<f32>,
};
@group(0) @binding(0) var<uniform> frame: OverlayFrame;
@group(0) @binding(1) var<uniform> paint: vec4<f32>; // sRGB + half-width, physical px

// Signed distance in clip space to the near plane, which reversed depth puts at z = w (in front when >= 0).
fn near_side(c: vec4<f32>) -> f32 { return c.w - c.z; }

fn output_rgb(rgb: vec3<f32>) -> vec3<f32> {
    // An sRGB target encodes on store. A linear/unorm swapchain already wants
    // sRGB numeric values (the same convention as post.wgsl).
    if frame.pixels.z < 0.5 { return rgb; }
    return select(rgb / 12.92, pow((rgb + 0.055) / 1.055, vec3<f32>(2.4)),
                  rgb > vec3<f32>(0.04045));
}

struct RouteVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) a: vec2<f32>,
    @location(1) @interpolate(flat) b: vec2<f32>,
    @location(2) @interpolate(flat) start_world: vec3<f32>,
    @location(3) @interpolate(flat) end_world: vec3<f32>,
    @location(4) surface: vec3<f32>,
};

fn screen(p: vec4<f32>) -> vec2<f32> {
    return (p.xy / p.w * vec2<f32>(0.5,-0.5) + 0.5) * frame.pixels.xy;
}
@vertex fn route_vertex(
    @location(0) surface: vec3<f32>, @location(1) start_world: vec3<f32>,
    @location(2) end_world: vec3<f32>,
) -> RouteVarying {
    let a = frame.vp * vec4<f32>(start_world,1.);
    let b = frame.vp * vec4<f32>(end_world,1.);
    var pa = vec2<f32>(-1.e8);
    var pb = pa;
    // Clip the centreline at the same near plane as the raster carrier,
    // without screen-space spikes when a path runs underneath the camera.
    let na = near_side(a);
    let nb = near_side(b);
    if na >= 0. && a.w > 0. {
        pa = screen(a);
        pb = pa;
        if nb >= 0. && b.w > 0. { pb = screen(b); }
        else if abs(na - nb) > 1.e-6 { pb = screen(mix(a,b,na / (na - nb))); }
    } else if nb >= 0. && b.w > 0. {
        pb = screen(b);
        pa = pb;
        if abs(nb - na) > 1.e-6 { pa = screen(mix(b,a,nb / (nb - na))); }
    }
    return RouteVarying(frame.vp * vec4<f32>(surface,1.),pa,pb,start_world,end_world,surface);
}
@fragment fn route_fragment(i: RouteVarying) -> @location(0) vec4<f32> {
    let v = i.b - i.a;
    let t = clamp(dot(i.position.xy - i.a,v) / max(dot(v,v),1.e-5),0.,1.);
    let px = distance(i.position.xy,i.a + v*t);
    let coverage = clamp(paint.w + 0.5 - px,0.,1.);
    if coverage <= 0. || paint.w <= 0. { discard; }

    let plan = i.end_world.xy - i.start_world.xy;
    let u = clamp(dot(i.surface.xy - i.start_world.xy,plan) / max(dot(plan,plan),1.e-5),0.,1.);
    let axis = mix(i.start_world,i.end_world,u);
    let cross = distance(i.surface.xy,axis.xy);
    // Keep overpasses on their own elevation while permitting the route casing
    // to follow a transverse slope. Carrier faces themselves are never flattened.
    if cross > 64. || abs(i.surface.z-axis.z) > 0.55 + cross*0.5 { discard; }
    return vec4<f32>(output_rgb(paint.rgb),coverage);
}

struct FloorVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) color: vec4<f32>,
};
@vertex fn floor_vertex(
    @location(0) xy: vec2<f32>, @location(1) color: vec3<f32>,
    @location(2) part: u32, @location(3) top: u32, @location(4) normal: vec3<f32>,
) -> FloorVarying {
    let alt = frame.heights[part];
    var z = select(alt.x,alt.y,top == 1u);
    var fraction = f32(top);
    if top >= 2u {
        z = alt.x + f32(top - 2u) * 0.0001;
        fraction = clamp((z - alt.x) / max(alt.y - alt.x, 0.01),0.,1.);
    }
    // The existing extrusion style treats bright and dark tokens differently,
    // with a restrained lower-wall gradient and a warm light only at low sun.
    let intensity = frame.light.w;
    let brightness = dot(color,vec3<f32>(0.2126,0.7152,0.0722));
    var diffuse = mix(1. - intensity,max(1. - brightness + intensity,1.),
                      clamp(dot(normal,frame.light.xyz),0.,1.));
    if normal.z == 0. {
        let base = max(0.,alt.x - frame.pixels.w);
        let height = max(0.,alt.y - frame.pixels.w);
        diffuse *= clamp((fraction + base) * sqrt(height / 150.),
                          mix(0.7,0.98,1. - intensity),1.);
    }
    let lit = clamp((color + vec3<f32>(0.03)) * diffuse * frame.light_color.rgb,
                    (1. - frame.light_color.rgb)*0.3,vec3<f32>(1.));
    return FloorVarying(frame.vp * vec4<f32>(xy,z,1.),vec4<f32>(lit,alt.z));
}

@fragment fn floor_fragment(i: FloorVarying) -> @location(0) vec4<f32> {
    return vec4<f32>(output_rgb(i.color.rgb),i.color.a);
}

struct IndoorVarying {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) a: vec2<f32>,
    @location(1) @interpolate(flat) b: vec2<f32>,
};
@vertex fn indoor_vertex(
    @location(0) start_world: vec3<f32>, @location(1) end_world: vec3<f32>,
    @builtin(vertex_index) index: u32,
) -> IndoorVarying {
    var a = frame.vp * vec4<f32>(start_world,1.);
    var b = frame.vp * vec4<f32>(end_world,1.);
    let na = near_side(a);
    let nb = near_side(b);
    if (na < 0. || a.w <= 0.) && (nb < 0. || b.w <= 0.) {
        return IndoorVarying(vec4<f32>(-2.,-2.,-1.,1.),vec2<f32>(0.),vec2<f32>(0.));
    }
    if na < 0. && nb >= 0. { a = mix(a,b,na / (na-nb)); }
    if nb < 0. && na >= 0. { b = mix(b,a,nb / (nb-na)); }
    let pa = screen(a);
    let pb = screen(b);
    let v = pb-pa;
    var tangent = vec2<f32>(1.,0.);
    if dot(v,v) > 1.e-5 { tangent = normalize(v); }
    let normal = vec2<f32>(-tangent.y,tangent.x);
    let end = index == 1u || index == 2u || index == 4u;
    let side = select(-1.,1.,index == 2u || index == 4u || index == 5u);
    let radius = paint.w + 0.75;
    let edge = select(pa,pb,end) + radius*(tangent*select(-1.,1.,end) + normal*side);
    let clip = select(a,b,end);
    let ndc = (edge / frame.pixels.xy * 2. - 1.)*vec2<f32>(1.,-1.);
    return IndoorVarying(vec4<f32>(ndc*clip.w,clip.z,clip.w),pa,pb);
}

@fragment fn indoor_fragment(i: IndoorVarying) -> @location(0) vec4<f32> {
    let v = i.b-i.a;
    let t = clamp(dot(i.position.xy-i.a,v)/max(dot(v,v),1.e-5),0.,1.);
    let px = distance(i.position.xy,i.a+v*t);
    let coverage = clamp(paint.w+0.5-px,0.,1.);
    if coverage <= 0. || paint.w <= 0. { discard; }
    return vec4<f32>(output_rgb(paint.rgb),coverage);
}
