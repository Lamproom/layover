// Roto Plane: a continuously rotating, panning and zooming field of your
// pictures framed softly into dark-lit pools. After Rotzoomer by
// Claudio Matsuoka and Jamie Zawinski.
//
// Tier I, two slots, crossfading.

const RP_POOL: f32 = 0.25;
const RP_AMBIENT: f32 = 0.025;

fn rp_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn rp_lamp(i: f32, t: f32) -> vec2<f32> {
    let s = hash11(g.seed * 61.0 + i * 15.3);
    let m = 0.08;
    let span = vec2<f32>(max(aspect() - 2.0 * m, 0.1), max(1.0 - 2.0 * m, 0.1));
    let speed = vec2<f32>(0.132 + 0.021 * i, 0.097 - 0.015 * i);
    let at = vec2<f32>(rp_walk(t * speed.x / span.x + s * 2.5), rp_walk(t * speed.y / span.y + s * 5.2 + i));
    return vec2<f32>(m) + span * at;
}

fn rp_seen(k: i32, p: vec2<f32>, t: f32) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let ang = t * 0.11 + g.seed * TAU + 0.35 * sin(t * 0.067);
    let tile_h = 0.48 * (1.0 + 0.28 * sin(t * 0.091 + g.seed * 5.0));
    let pan = vec2<f32>(t * 0.15, t * 0.095) + 0.3 * vec2<f32>(sin(t * 0.055), cos(t * 0.048));
    let q = rot2(-ang) * (p - vec2<f32>(aspect() * 0.5, 0.5)) / tile_h + pan;
    let a = max(pic_aspect(k), 0.2);
    let uv = fract(vec2<f32>(q.x / a, q.y));
    let frame = pic_inside(k, uv, 0.032);
    return pic(k, uv, tile_h) * frame;
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let k = pic_newest();
    if (k < 0) {
        return vec3<f32>(0.0);
    }
    var col = rp_seen(k, p, t);
    if (pic_has(k - 1)) {
        col = mix(rp_seen(k - 1, p, t), col, pic_crossfade(t));
    } else {
        col = col * pic_crossfade(t);
    }

    let n_lamps = clamp(round(aspect() / 1.15), 1.0, 3.0);
    let pool = min(RP_POOL, aspect() * 0.36);
    var light = RP_AMBIENT;
    for (var i = 0; i < 3; i = i + 1) {
        let fi = f32(i);
        if (fi >= n_lamps) {
            break;
        }
        let d = length(p - rp_lamp(fi, t));
        light = light + 0.94 * exp(-(d * d) / (pool * pool));
    }
    return col * min(light, 1.0);
}
