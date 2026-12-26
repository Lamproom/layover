// Shear Drift: your pictures swept into silky curl-driven jets and shear
// bands that wrap seamlessly and fade back into the dark. After Slip by
// Scott Draves and Jamie Zawinski.
//
// Tier S + Tier I: `feedback` uses `wrap: true` for toroidal advection.

const SD_RADIUS: f32 = 0.135;

fn sd_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn sd_seed_pos(i: f32, t: f32) -> vec2<f32> {
    let s = hash11(g.seed * 53.0 + i * 21.7);
    let m = 0.06;
    let span = vec2<f32>(max(aspect() - 2.0 * m, 0.1), max(1.0 - 2.0 * m, 0.1));
    let speed = vec2<f32>(0.21 + 0.033 * i, 0.155 - 0.021 * i);
    let at = vec2<f32>(sd_walk(t * speed.x / span.x + s * 3.1), sd_walk(t * speed.y / span.y + s * 4.5 + i * 1.3));
    return vec2<f32>(m) + span * at;
}

fn sd_flow(p: vec2<f32>, t: f32) -> vec2<f32> {
    let asp = max(aspect(), 0.2);
    let nx = p.x / asp * TAU;
    let ny = p.y * TAU;
    let mode = t * 0.11 + g.seed * TAU;
    let w_swirl = 0.5 + 0.5 * sin(mode);
    // Divergence-free curl field blending swirl cells and counter-flowing jets.
    let swirl = vec2<f32>(
        cos(ny * 1.0 + t * 0.22) * sin(nx * 1.0 - t * 0.17),
        -sin(ny * 1.0 + t * 0.22) * cos(nx * 1.0 - t * 0.17) / asp,
    );
    let jet = vec2<f32>(
        sin(ny * 2.0 + t * 0.25) * 0.9,
        0.35 * sin(nx * 2.0 - t * 0.21),
    );
    return mix(jet, swirl, w_swirl) * 0.24;
}

fn sd_seen(k: i32, p: vec2<f32>, t: f32) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let phase = f32(k) * 2.3 + g.seed * 7.0;
    let h = pic_cover(k) * (1.05 + 0.04 * sin(t * 0.031 + phase));
    let drift = 0.03 * vec2<f32>(sin(t * 0.022 + phase), cos(t * 0.026 + phase));
    let uv = pic_uv(k, p, vec2<f32>(aspect() * 0.5, 0.5) + drift, h);
    return pic(k, uv, h);
}

fn sd_picture(p: vec2<f32>, t: f32) -> vec3<f32> {
    let k = pic_newest();
    if (k < 0) {
        return vec3<f32>(0.0);
    }
    let now = sd_seen(k, p, t);
    if (!pic_has(k - 1)) {
        return now * pic_crossfade(t);
    }
    return mix(sd_seen(k - 1, p, t), now, pic_crossfade(t));
}

fn step_state(uv: vec2<f32>, p: vec2<f32>, t: f32) -> vec4<f32> {
    if (g.frame < 0.5) {
        return vec4<f32>(0.0);
    }
    let v = sd_flow(p, t);
    let dv = vec2<f32>(v.x / max(aspect(), 0.2), -v.y) * g.dt;
    var col = state_faded(uv - dv).rgb;

    if (pic_newest() >= 0) {
        let n_seeds = clamp(round(aspect() / 1.15), 1.0, 3.0);
        let r = min(SD_RADIUS, aspect() * 0.26);
        var paint = 0.0;
        for (var i = 0; i < 3; i = i + 1) {
            let fi = f32(i);
            if (fi >= n_seeds) {
                break;
            }
            let d = length(p - sd_seed_pos(fi, t));
            paint = max(paint, exp(-(d * d) / (r * r)));
        }
        let fresh = sd_picture(p, t);
        col = mix(col, fresh, clamp(paint * 0.42, 0.0, 0.85));
    }
    return vec4<f32>(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

fn hack(p: vec2<f32>, _t: f32) -> vec3<f32> {
    return clamp(state_sample(state_uv(p)).rgb, vec3<f32>(0.0), vec3<f32>(1.0));
}
