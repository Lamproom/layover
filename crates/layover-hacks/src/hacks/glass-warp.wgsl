// Glass Warp: drifting glass lenses and soft swirling ripples bend your
// pictures across a dark canvas, lighting only the warped glass and its
// caustic rim. After Distort by Jonas Munsin.
//
// Tier I, two slots, crossfading.

const GW_RADIUS: f32 = 0.24;
const GW_AMBIENT: f32 = 0.02;

fn gw_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn gw_radius() -> f32 {
    return min(GW_RADIUS, aspect() * 0.32);
}

fn gw_pool(i: f32, t: f32) -> vec2<f32> {
    let s = hash11(g.seed * 43.0 + i * 19.1);
    let m = gw_radius() * 0.25;
    let span = vec2<f32>(max(aspect() - 2.0 * m, 0.1), max(1.0 - 2.0 * m, 0.1));
    let speed = vec2<f32>(0.118 + 0.021 * i, 0.089 - 0.015 * i);
    let at = vec2<f32>(gw_walk(t * speed.x / span.x + s * 2.3), gw_walk(t * speed.y / span.y + s * 5.7 + i * 0.7));
    return vec2<f32>(m) + span * at;
}

fn gw_seen(k: i32, q: vec2<f32>, t: f32) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let phase = f32(k) * 2.1 + g.seed * 5.0;
    let h = pic_cover(k) * (1.06 + 0.04 * sin(t * 0.036 + phase));
    let drift = 0.03 * vec2<f32>(sin(t * 0.024 + phase), cos(t * 0.029 + phase));
    let uv = pic_uv(k, q, vec2<f32>(aspect() * 0.5, 0.5) + drift, h);
    return pic(k, uv, h);
}

fn gw_sample(q: vec2<f32>, t: f32) -> vec3<f32> {
    let k = pic_newest();
    let now = gw_seen(k, q, t);
    if (!pic_has(k - 1)) {
        return now * pic_crossfade(t);
    }
    return mix(gw_seen(k - 1, q, t), now, pic_crossfade(t));
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    if (pic_newest() < 0) {
        return vec3<f32>(0.0);
    }
    let n_pools = clamp(round(aspect() / 0.95), 1.0, 4.0);
    let r = gw_radius();
    var disp = vec2<f32>(0.0);
    var light = GW_AMBIENT;
    var rim = 0.0;
    for (var i = 0; i < 4; i = i + 1) {
        let fi = f32(i);
        if (fi >= n_pools) {
            break;
        }
        let c = gw_pool(fi, t);
        let v = p - c;
        let d = length(v) / r;
        let w = exp(-d * d * 1.45);
        // Smooth radial lens warp combined with a gentle alternating swirl.
        let swirl_dir = select(-1.0, 1.0, (i & 1) == 0);
        let ang = swirl_dir * (0.48 + 0.24 * sin(t * 0.35 + fi * 2.1)) * w;
        let rv = rot2(ang) * v;
        let radial = v * (0.28 * sin(d * 5.2 - t * 0.9 + fi) * w);
        disp = disp + (rv - v) + radial;
        light = light + 0.92 * exp(-d * d * 1.2);
        let rq = (d - 0.92) * 16.0;
        rim = rim + exp(-rq * rq) * 0.10;
    }
    let col = gw_sample(p + disp, t);
    return col * min(light, 1.0) + vec3<f32>(0.72, 0.86, 1.0) * rim;
}
