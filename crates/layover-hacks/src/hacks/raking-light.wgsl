// Raking Light: your pictures as a relief in a dark room. A low lamp
// circles them, so each ridge and edge catches the light as it passes and
// falls back into shadow after. After Bumps by Shane Smith.
//
// Tier I, two slots: the relief is the picture's own brightness, read a
// few pixels either side for its slope; the next picture crossfades in
// under the same lamp.

// The lamp's height over the picture, in canvas heights.
const LAMP_HEIGHT: f32 = 0.18;
// Radius of the lamp's pool of light, in canvas heights.
const POOL: f32 = 0.24;
// How steep the relief is.
const RELIEF: f32 = 7.0;
// The picture's level where no lamp reaches.
const AMBIENT: f32 = 0.025;

fn lum(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.299, 0.587, 0.114));
}

// 0 to 1 and back on a period of 2, at an even pace, with the turns rounded off.
fn walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

// Where lamp `i` is at `t`: a constant-speed bouncing walk across the whole canvas.
fn lamp(i: f32, t: f32) -> vec2<f32> {
    let s = hash11(g.seed * 31.0 + i * 13.7);
    let m = 0.05;
    let span = vec2<f32>(max(aspect() - 2.0 * m, 0.1), 1.0 - 2.0 * m);
    let speed = vec2<f32>(0.157 + 0.029 * i, 0.113 - 0.017 * i);
    let at = vec2<f32>(walk(t * speed.x / span.x + s * 2.0), walk(t * speed.y / span.y + s * 5.1 + i));
    return vec2<f32>(m) + span * at;
}

// Picture `k` lit by moving lamps.
fn lit(k: i32, p: vec2<f32>, t: f32) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let phase = f32(k) * 1.9 + g.seed * 5.0;
    let h = pic_cover(k) * (1.06 + 0.04 * sin(t * 0.041 + phase));
    let drift = 0.04 * vec2<f32>(sin(t * 0.029 + phase), cos(t * 0.034 + phase));
    let uv = pic_uv(k, p, vec2<f32>(aspect() * 0.5, 0.5) + drift, h);
    // Three output pixels, in picture heights and widths.
    let e = 3.0 / max(h * g.target_size.y, 1.0);
    let ex = e / pic_aspect(k);
    let c = pic(k, uv, h);
    let dx = lum(pic(k, uv + vec2<f32>(ex, 0.0), h)) - lum(pic(k, uv - vec2<f32>(ex, 0.0), h));
    let dy = lum(pic(k, uv + vec2<f32>(0.0, e), h)) - lum(pic(k, uv - vec2<f32>(0.0, e), h));
    let n = normalize(vec3<f32>(-dx * RELIEF, -dy * RELIEF, 1.0));
    let pool = min(POOL, aspect() * 0.34);
    let lamps = clamp(round(aspect() / 1.8), 1.0, 2.0);
    var diffuse = 0.0;
    var shine = 0.0;
    for (var i = 0; i < 2; i = i + 1) {
        let fi = f32(i);
        if (fi >= lamps) {
            break;
        }
        let l = lamp(fi, t);
        let v = l - p;
        let d2 = length(v);
        let to = vec3<f32>(v, LAMP_HEIGHT);
        let d = length(to);
        let dir = to / d;
        let fall = exp(-(d2 * d2) / (pool * pool));
        diffuse = diffuse + max(dot(n, dir), 0.0) * fall;
        shine = shine + pow(max(dot(reflect(-dir, n), vec3<f32>(0.0, 0.0, 1.0)), 0.0), 24.0) * fall * 0.35;
    }
    return c * (AMBIENT + 0.95 * min(diffuse, 1.0)) + vec3<f32>(min(shine, 0.5)) * lum(c);
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let k = pic_newest();
    if (k < 0) {
        return vec3<f32>(0.0);
    }
    let now = lit(k, p, t);
    if (!pic_has(k - 1)) {
        return now * pic_crossfade(t);
    }
    return mix(lit(k - 1, p, t), now, pic_crossfade(t));
}
