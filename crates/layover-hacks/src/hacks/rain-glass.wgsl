// Rain Glass: your pictures behind a dark windowpane in the rain. Drops
// land, their rings spread and bend the picture as they pass, and only the
// rings catch the light. After Ripples by Tom Hammersley.
//
// Tier I, two slots, crossfading. Drops fall on a grid of cells, one drop
// per cell per beat at a random spot, so rain covers the whole pane evenly.

// Cells across the canvas height; one drop each per beat.
const CELLS: f32 = 5.0;
// Seconds between drops in one cell.
const BEAT: f32 = 4.0;
// How fast a ring spreads, in canvas heights a second.
const SPEED: f32 = 0.09;
// The picture's level between rings.
const AMBIENT: f32 = 0.05;

// The surface's slope at `p` from the drops of the cells around it, and
// how lit the rings make it.
fn rings(p: vec2<f32>, t: f32) -> vec3<f32> {
    let cell = floor(p * CELLS);
    var slope = vec2<f32>(0.0);
    var crest = 0.0;
    for (var j = -1; j <= 1; j = j + 1) {
        for (var i = -1; i <= 1; i = i + 1) {
            let c = cell + vec2<f32>(f32(i), f32(j));
            // Each cell beats out of step with its neighbours.
            let off = hash21(c + g.seed * 13.0) * BEAT;
            let n = floor((t + off) / BEAT);
            let age = (t + off) - n * BEAT;
            let at = (c + 0.15 + 0.7 * hash22(c * 1.7 + n * 3.1 + g.seed)) / CELLS;
            let v = p - at;
            let d = length(v);
            let r = age * SPEED;
            let x = (d - r) * 70.0;
            // A ring that fades as it spreads and as it ages.
            let env = exp(-x * x * 0.25) * exp(-age * 0.9) * smoothstep(0.0, 0.3, age);
            let wave = sin(x) * env;
            slope = slope + wave * v / max(d, 1e-3);
            crest = crest + env * (0.6 + 0.4 * cos(x));
        }
    }
    return vec3<f32>(slope, crest);
}

fn seen(k: i32, p: vec2<f32>, t: f32, bend: vec2<f32>) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let phase = f32(k) * 2.3 + g.seed * 4.0;
    let h = pic_cover(k) * (1.05 + 0.03 * sin(t * 0.038 + phase));
    let drift = 0.035 * vec2<f32>(sin(t * 0.027 + phase), cos(t * 0.031 + phase));
    let uv = pic_uv(k, p + bend, vec2<f32>(aspect() * 0.5, 0.5) + drift, h);
    return pic(k, uv, h);
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let k = pic_newest();
    if (k < 0) {
        return vec3<f32>(0.0);
    }
    let w = rings(p, t);
    let bend = w.xy * 0.012;
    let light = AMBIENT + 0.95 * min(w.z, 1.0);
    var col = seen(k, p, t, bend);
    if (pic_has(k - 1)) {
        col = mix(seen(k - 1, p, t, bend), col, pic_crossfade(t));
    } else {
        col = col * pic_crossfade(t);
    }
    // A cool glint on each crest.
    return col * light + vec3<f32>(0.05, 0.07, 0.09) * min(w.z, 1.0) * 0.5;
}
