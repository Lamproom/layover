// Watchmaker's Loupe: two lenses wander over your pictures in the dark,
// each magnifying what lies under it, with a faint rim of glass. After
// Zoom by James Macnicol.
//
// Tier I, two slots, crossfading. The picture itself is barely there;
// only the lenses show it, so the frame stays dark and nothing sits.

// A lens's radius, in canvas heights.
const LENS: f32 = 0.2;
// How much a lens magnifies at its middle.
const POWER: f32 = 2.4;
const AMBIENT: f32 = 0.02;

fn walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn lens_radius() -> f32 {
    return min(LENS, aspect() * 0.28);
}

// Where lens `i` is at `t`: bouncing walks that never line up.
fn lens(i: f32, t: f32) -> vec2<f32> {
    let s = hash11(g.seed * 29.0 + i * 7.7);
    let m = lens_radius() * 0.2;
    let span = vec2<f32>(max(aspect() - 2.0 * m, 0.1), 1.0 - 2.0 * m);
    let speed = vec2<f32>(0.097 + 0.023 * i, 0.071 - 0.013 * i);
    let at = vec2<f32>(walk(t * speed.x / span.x + s * 2.0), walk(t * speed.y / span.y + s * 5.0 + i));
    return vec2<f32>(m) + span * at;
}

fn seen(k: i32, q: vec2<f32>, t: f32, zoom: f32) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let phase = f32(k) * 1.3 + g.seed * 3.0;
    let h = pic_cover(k) * 1.04;
    let drift = 0.02 * vec2<f32>(sin(t * 0.021 + phase), cos(t * 0.026 + phase));
    let uv = pic_uv(k, q, vec2<f32>(aspect() * 0.5, 0.5) + drift, h);
    return pic(k, uv, h * zoom);
}

fn picture(q: vec2<f32>, t: f32, zoom: f32) -> vec3<f32> {
    let k = pic_newest();
    let now = seen(k, q, t, zoom);
    if (!pic_has(k - 1)) {
        return now * pic_crossfade(t);
    }
    return mix(seen(k - 1, q, t, zoom), now, pic_crossfade(t));
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    if (pic_newest() < 0) {
        return vec3<f32>(0.0);
    }
    var q = p;
    var light = AMBIENT;
    var zoom = 1.0;
    var rim = 0.0;
    let lenses = clamp(round(aspect() / 1.15), 1.0, 3.0);
    let r = lens_radius();
    for (var i = 0; i < 3; i = i + 1) {
        let fi = f32(i);
        if (fi >= lenses) {
            break;
        }
        let c = lens(fi, t);
        let v = p - c;
        let d = length(v) / r;
        if (d < 1.0) {
            // A smooth bulge: strongest in the middle, none at the rim.
            let m = mix(POWER, 1.0, d * d);
            q = c + v / m;
            zoom = m;
            light = mix(0.9, 0.35, d * d);
        }
        rim = rim + exp(-pow((d - 1.0) * 28.0, 2.0)) * 0.12;
    }
    return picture(q, t, zoom) * light + vec3<f32>(rim * 0.8, rim * 0.85, rim);
}
