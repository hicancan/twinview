// Shared continuous time envelope. The selected display grade is not an input.
fn night_amount(solar_height:f32)->f32 {
    return 1.-smoothstep(-.135,.078,solar_height);
}
// The morning surface-only fill balances low-sun shadows. Eastward solar
// direction and both altitude edges use smooth weights; no clock-time switch.
fn morning_fill(sun:vec3<f32>)->f32 {
    return smoothstep(.015,.065,sun.z)*(1.-smoothstep(.147,.208,sun.z))
        *smoothstep(.035,.25,sun.x);
}
fn moon_direction(sun:vec3<f32>)->vec3<f32> {
    // A procedural opposition moon, not a lunar ephemeris.
    return normalize(vec3<f32>(-sun.xy,max(-sun.z,.13)));
}
fn night_sky(sun:vec3<f32>, direction:vec3<f32>, disk:f32)->vec3<f32> {
    let amount=night_amount(sun.z);
    if amount<=0. {return vec3<f32>(0.);}
    let moon=moon_direction(sun);
    let along=max(0.,dot(direction,moon));
    let disk_glow=smoothstep(.999986,.999994,along)*disk;
    let halo=pow(along,58.)*.024;
    let ambient=vec3<f32>(.020,.027,.045)*(.68+.32*exp(-direction.z*4.));
    return amount*(ambient+vec3<f32>(.67,.77,1.)*(halo+1.08*disk_glow));
}
fn moon_fill(base:vec3<f32>, normal:vec3<f32>, sun:vec3<f32>, ao:f32)->vec3<f32> {
    let amount=night_amount(sun.z);
    if amount<=0. {return vec3<f32>(0.);}
    let direction=moon_direction(sun);
    let hemi=.48+.52*max(0.,normal.z);
    let diffuse=max(0.,dot(normal,direction));
    return base*amount*(vec3<f32>(.084,.115,.170)*hemi*max(.60,ao)
            +vec3<f32>(.080,.108,.182)*diffuse);
}
