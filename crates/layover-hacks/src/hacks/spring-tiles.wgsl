// Spring Tiles: your picture cut into beveled squares that ripple and
// bounce outward as drifting plucks strike the grid. After Twang by
// Dan Bornstein.
//
// Tier I, two slots, crossfading.

const ST_TILE: f32 = 0.125;
const ST_AMBIENT: f32 = 0.02;

fn st_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn st_pluck(i: f32, t: f32) -> vec2<f32> {
    let s = hash11(g.seed * 37.0 + i * 17.3);
    let m = 0.04;
    let span = vec2<f32>(max(aspect() - 2.0 * m, 0.1), max(1.0 - 2.0 * m, 0.1));
    let speed = vec2<f32>(0.151 + 0.024 * i, 0.117 - 0.019 * i);
    let at = vec2<f32>(st_walk(t * speed.x / span.x + s * 2.4), st_walk(t * speed.y / span.y + s * 4.3 + i * 0.9));
    return vec2<f32>(m) + span * at;
}

fn st_seen(k: i32, q: vec2<f32>, t: f32) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let phase = f32(k) * 1.9 + g.seed * 6.0;
    let h = pic_cover(k) * (1.06 + 0.03 * sin(t * 0.034 + phase));
    let drift = 0.03 * vec2<f32>(sin(t * 0.025 + phase), cos(t * 0.030 + phase));
    let uv = pic_uv(k, q, vec2<f32>(aspect() * 0.5, 0.5) + drift, h);
    return pic(k, uv, h);
}

fn st_picture(q: vec2<f32>, t: f32) -> vec3<f32> {
    let k = pic_newest();
    let now = st_seen(k, q, t);
    if (!pic_has(k - 1)) {
        return now * pic_crossfade(t);
    }
    return mix(st_seen(k - 1, q, t), now, pic_crossfade(t));
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    if (pic_newest() < 0) {
        return vec3<f32>(0.0);
    }
    let tile = min(ST_TILE, aspect() * 0.20);
    let cell = floor(p / tile);
    let cell_c = (cell + vec2<f32>(0.5)) * tile;
    let n_plucks = clamp(round(aspect() / 1.15), 1.0, 3.0);
    let env_r = min(0.24, aspect() * 0.34);

    var wave = 0.0;
    var energy = 0.0;
    var push = vec2<f32>(0.0);
    for (var i = 0; i < 3; i = i + 1) {
        let fi = f32(i);
        if (fi >= n_plucks) {
            break;
        }
        let c = st_pluck(fi, t);
        let v = cell_c - c;
        let d = length(v);
        let env = exp(-(d * d) / (env_r * env_r));
        let osc = cos(d * 21.0 - t * 3.1 + fi * 1.4) * env;
        wave = wave + osc;
        energy = energy + env;
        push = push + (v / max(d, 0.03)) * osc * 0.016;
    }

    let local = p - cell_c - push * 0.45;
    let half_s = tile * 0.44 * clamp(1.0 + 0.12 * wave, 0.72, 1.16);
    let edge_d = max(abs(local.x) - half_s, abs(local.y) - half_s);
    let aa = 1.5 / max(g.target_size.y, 1.0);
    let cover = 1.0 - smoothstep(-aa, aa, edge_d);
    let bevel = smoothstep(-0.014, 0.0, edge_d) * cover * min(energy, 1.0);

    let sample_p = cell_c + local * (1.0 - 0.14 * wave) + push;
    let col = st_picture(sample_p, t);
    let light = ST_AMBIENT + 0.94 * min(energy, 1.0);
    return col * cover * light + vec3<f32>(0.14, 0.18, 0.22) * bevel;
}
