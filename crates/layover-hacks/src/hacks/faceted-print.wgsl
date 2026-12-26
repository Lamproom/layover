// Faceted Print: your picture broken into a jittered stained-glass triangle
// mosaic lit by drifting overhead lamps. After Tessellimage by Jamie Zawinski.
//
// Tier I, two slots, crossfading.

const FP_CELL: f32 = 0.09;
const FP_POOL: f32 = 0.25;
const FP_AMBIENT: f32 = 0.022;

fn fp_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn fp_lamp(i: f32, t: f32) -> vec2<f32> {
    let s = hash11(g.seed * 67.0 + i * 19.7);
    let m = 0.07;
    let span = vec2<f32>(max(aspect() - 2.0 * m, 0.1), max(1.0 - 2.0 * m, 0.1));
    let speed = vec2<f32>(0.142 + 0.023 * i, 0.104 - 0.016 * i);
    let at = vec2<f32>(fp_walk(t * speed.x / span.x + s * 2.2), fp_walk(t * speed.y / span.y + s * 4.9 + i));
    return vec2<f32>(m) + span * at;
}

fn fp_vert(iv: vec2<f32>, cell: f32, t: f32) -> vec2<f32> {
    let h = hash22(iv * 1.73 + g.seed * 17.0);
    let drift = 0.09 * vec2<f32>(sin(t * 0.28 + h.x * TAU), cos(t * 0.24 + h.y * TAU));
    let j = clamp((h - vec2<f32>(0.5)) * 0.56 + drift, vec2<f32>(-0.32), vec2<f32>(0.32));
    return (iv + j) * cell;
}

fn fp_cross(a: vec2<f32>, b: vec2<f32>) -> f32 {
    return a.x * b.y - a.y * b.x;
}

fn fp_tri_hit(p: vec2<f32>, a: vec2<f32>, b: vec2<f32>, c: vec2<f32>) -> f32 {
    let c0 = fp_cross(b - a, p - a);
    let c1 = fp_cross(c - b, p - b);
    let c2 = fp_cross(a - c, p - c);
    if (c0 >= 0.0 && c1 >= 0.0 && c2 >= 0.0) {
        let d0 = abs(c0) / max(length(b - a), 1e-4);
        let d1 = abs(c1) / max(length(c - b), 1e-4);
        let d2 = abs(c2) / max(length(a - c), 1e-4);
        return min(min(d0, d1), d2);
    }
    return -1.0;
}

fn fp_seen(k: i32, q: vec2<f32>, cell: f32, t: f32) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let phase = f32(k) * 2.1 + g.seed * 5.0;
    let h = pic_cover(k) * (1.12 + 0.03 * sin(t * 0.033 + phase));
    let drift = 0.03 * vec2<f32>(sin(t * 0.025 + phase), cos(t * 0.028 + phase));
    let uv = pic_uv(k, q, vec2<f32>(aspect() * 0.5, 0.5) + drift, h);
    // Pick a mip sized to the facet footprint so drifting centroids never shimmer.
    let mip_h = h / max(cell * 0.4 * g.target_size.y, 1.0);
    return pic(k, uv, mip_h);
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let k = pic_newest();
    if (k < 0) {
        return vec3<f32>(0.0);
    }
    let cell = min(FP_CELL, aspect() * 0.16);
    let base = floor(p / cell);
    var centroid = p;
    var edge_d = 0.01;
    var facet_h = 0.5;
    var found = false;

    for (var oy = -1; oy <= 1; oy = oy + 1) {
        for (var ox = -1; ox <= 1; ox = ox + 1) {
            let ic = base + vec2<f32>(f32(ox), f32(oy));
            let v00 = fp_vert(ic, cell, t);
            let v10 = fp_vert(ic + vec2<f32>(1.0, 0.0), cell, t);
            let v11 = fp_vert(ic + vec2<f32>(1.0, 1.0), cell, t);
            let v01 = fp_vert(ic + vec2<f32>(0.0, 1.0), cell, t);
            let flip = hash21(ic * 3.1 + g.seed * 11.0) > 0.5;
            if (!flip) {
                let d0 = fp_tri_hit(p, v00, v10, v11);
                if (d0 >= 0.0) {
                    centroid = (v00 + v10 + v11) / 3.0;
                    edge_d = d0;
                    facet_h = hash21(ic + vec2<f32>(0.1, 0.3));
                    found = true;
                    break;
                }
                let d1 = fp_tri_hit(p, v00, v11, v01);
                if (d1 >= 0.0) {
                    centroid = (v00 + v11 + v01) / 3.0;
                    edge_d = d1;
                    facet_h = hash21(ic + vec2<f32>(0.7, 0.2));
                    found = true;
                    break;
                }
            } else {
                let d0 = fp_tri_hit(p, v00, v10, v01);
                if (d0 >= 0.0) {
                    centroid = (v00 + v10 + v01) / 3.0;
                    edge_d = d0;
                    facet_h = hash21(ic + vec2<f32>(0.2, 0.8));
                    found = true;
                    break;
                }
                let d1 = fp_tri_hit(p, v10, v11, v01);
                if (d1 >= 0.0) {
                    centroid = (v10 + v11 + v01) / 3.0;
                    edge_d = d1;
                    facet_h = hash21(ic + vec2<f32>(0.9, 0.5));
                    found = true;
                    break;
                }
            }
        }
        if (found) {
            break;
        }
    }

    var col = fp_seen(k, centroid, cell, t);
    if (pic_has(k - 1)) {
        col = mix(fp_seen(k - 1, centroid, cell, t), col, pic_crossfade(t));
    } else {
        col = col * pic_crossfade(t);
    }

    let n_lamps = clamp(round(aspect() / 1.15), 1.0, 3.0);
    let pool = min(FP_POOL, aspect() * 0.36);
    var light = FP_AMBIENT;
    for (var i = 0; i < 3; i = i + 1) {
        let fi = f32(i);
        if (fi >= n_lamps) {
            break;
        }
        let d = length(centroid - fp_lamp(fi, t));
        light = light + 0.96 * exp(-(d * d) / (pool * pool));
    }
    let tilt = 0.84 + 0.32 * facet_h;
    let lead = smoothstep(0.0012, 0.0042, edge_d);
    return col * min(light, 1.0) * tilt * lead;
}
