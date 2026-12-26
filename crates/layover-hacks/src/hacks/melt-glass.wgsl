// Melt Glass: your pictures melt downward in soft liquid curtains beneath
// drifting brushes, fading slowly into the dark. After Decayscreen by
// David Wald, Vivek Khera, Jamie Zawinski and Vince Levey.
//
// Tier S + Tier I: `feedback` holds the melting canvas (`wrap: false`),
// `uv.y = 0` at the top so downward drips sample `uv - vec2(0.0, dy)`.

const MG_RADIUS: f32 = 0.14;
const MG_AMBIENT: f32 = 0.01;

fn mg_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn mg_brush(i: f32, t: f32) -> vec2<f32> {
    let s = hash11(g.seed * 31.0 + i * 13.7);
    let m = 0.06;
    let span = vec2<f32>(max(aspect() - 2.0 * m, 0.1), max(1.0 - 2.0 * m, 0.1));
    let speed = vec2<f32>(0.19 + 0.031 * i, 0.145 - 0.021 * i);
    let at = vec2<f32>(mg_walk(t * speed.x / span.x + s * 2.1), mg_walk(t * speed.y / span.y + s * 4.9 + i * 1.1));
    return vec2<f32>(m) + span * at;
}

fn mg_seen(k: i32, p: vec2<f32>, t: f32) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let phase = f32(k) * 1.7 + g.seed * 4.0;
    let h = pic_cover(k) * (1.05 + 0.04 * sin(t * 0.032 + phase));
    let drift = 0.03 * vec2<f32>(sin(t * 0.023 + phase), cos(t * 0.028 + phase));
    let uv = pic_uv(k, p, vec2<f32>(aspect() * 0.5, 0.5) + drift, h);
    return pic(k, uv, h);
}

fn mg_picture(p: vec2<f32>, t: f32) -> vec3<f32> {
    let k = pic_newest();
    if (k < 0) {
        return vec3<f32>(0.0);
    }
    let now = mg_seen(k, p, t);
    if (!pic_has(k - 1)) {
        return now * pic_crossfade(t);
    }
    return mix(mg_seen(k - 1, p, t), now, pic_crossfade(t));
}

fn step_state(uv: vec2<f32>, p: vec2<f32>, t: f32) -> vec4<f32> {
    if (g.frame < 0.5) {
        return vec4<f32>(0.0);
    }
    let col_idx = floor(uv.x * 84.0 * aspect());
    let col_h = hash11(col_idx * 3.17 + g.seed * 29.0);
    let drip_speed = (0.08 + 0.22 * col_h) * (0.65 + 0.35 * sin(t * 0.72 + col_idx * 0.43));
    let wobble = 0.0009 * sin(uv.y * 18.0 + t * 0.9 + col_h * TAU);
    let src_uv = vec2<f32>(clamp(uv.x + wobble, 0.0, 1.0), clamp(uv.y - drip_speed * g.dt, 0.0, 1.0));
    var col = state_faded(src_uv).rgb;

    if (pic_newest() >= 0) {
        let n_brushes = clamp(round(aspect() / 1.15), 1.0, 3.0);
        let r = min(MG_RADIUS, aspect() * 0.26);
        var paint = 0.0;
        for (var i = 0; i < 3; i = i + 1) {
            let fi = f32(i);
            if (fi >= n_brushes) {
                break;
            }
            let d = length(p - mg_brush(fi, t));
            paint = max(paint, exp(-(d * d) / (r * r)));
        }
        let fresh = mg_picture(p, t);
        col = mix(col, fresh, clamp(paint * 0.42, 0.0, 0.85));
    }
    return vec4<f32>(clamp(col, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let melted = state_sample(state_uv(p)).rgb;
    let ghost = mg_picture(p, t) * MG_AMBIENT;
    return clamp(melted + ghost, vec3<f32>(0.0), vec3<f32>(1.0));
}
