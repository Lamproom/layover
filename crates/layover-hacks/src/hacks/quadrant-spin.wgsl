// Quadrant Spin: framed prints rotating 90 degrees at a time through four
// recursive quadrant-swap orbits until every tile snaps cleanly into its
// turned frame. After BlitSpin by Jamie Zawinski.
//
// Tier I, two slots, crossfading.

const QS_CYCLE: f32 = 12.0;

fn qs_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn qs_rot_cw(v: vec2<f32>, a: f32) -> vec2<f32> {
    let c = cos(a);
    let s = sin(a);
    return vec2<f32>(c * v.x + s * v.y, -s * v.x + c * v.y);
}

fn qs_rot_ccw(v: vec2<f32>, a: f32) -> vec2<f32> {
    let c = cos(a);
    let s = sin(a);
    return vec2<f32>(c * v.x - s * v.y, s * v.x + c * v.y);
}

fn qs_center(i: f32, n: f32, half_s: f32, t: f32) -> vec2<f32> {
    let s = hash11(g.seed * 47.0 + i * 23.1);
    let bay_w = aspect() / n;
    let x0 = i * bay_w;
    let m = min(half_s * 0.65 + 0.04, bay_w * 0.35);
    let sx = max(bay_w - 2.0 * m, 0.05);
    let sy = max(1.0 - 2.0 * min(half_s * 0.72 + 0.04, 0.36), 0.05);
    let wx = qs_walk(t * (0.095 + 0.015 * i) / max(sx, 0.2) + s * 2.1 + i * 0.7);
    let wy = qs_walk(t * (0.073 - 0.011 * i) / max(sy, 0.2) + s * 4.7 + i * 1.1);
    return vec2<f32>(x0 + m + sx * wx, min(half_s * 0.72 + 0.04, 0.36) + sy * wy);
}

fn qs_sample_turn(k: i32, src_uv: vec2<f32>, turn_count: f32, size: f32) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let q_idx = ((i32(turn_count) % 4) + 4) % 4;
    let ang = f32(q_idx) * PI * 0.5;
    let rel = qs_rot_ccw(src_uv - vec2<f32>(0.5), ang);
    let a = pic_aspect(k);
    // Cover-fit inside the square frame so rotating tiles always fill their square.
    let fit = select(vec2<f32>(1.0, a), vec2<f32>(1.0 / a, 1.0), a >= 1.0);
    let uv = rel * fit + vec2<f32>(0.5);
    let h_eff = size * select(1.0 / max(a, 0.2), 1.0, a >= 1.0);
    return pic(k, uv, h_eff) * pic_inside(k, uv, 0.01);
}

fn qs_draw_print(p: vec2<f32>, center: vec2<f32>, size: f32, t: f32, off: f32) -> vec3<f32> {
    let local = (p - center) / size;
    if (abs(local.x) > 0.52 || abs(local.y) > 0.52) {
        return vec3<f32>(0.0);
    }
    let cyc = t / QS_CYCLE + off;
    let turn_count = floor(cyc);
    let phase = fract(cyc);
    var loc = local;
    var ok = abs(loc.x) <= 0.5 && abs(loc.y) <= 0.5;

    // Levels 0..3 each orbit their 4 child quadrants 90 degrees clockwise.
    var orig = vec2<f32>(0.0);
    var span = 0.5;
    for (var lv = 0; lv < 4; lv = lv + 1) {
        if (!ok) {
            break;
        }
        let start = f32(lv) * 0.20;
        let u = smoothstep(0.05, 0.95, clamp((phase - start) / 0.20, 0.0, 1.0));
        if (u <= 0.0) {
            let cx = select(-0.25, 0.25, loc.x >= 0.0);
            let cy = select(-0.25, 0.25, loc.y >= 0.0);
            let base_c = vec2<f32>(cx, cy);
            orig = orig + base_c * (span * 2.0);
            loc = (loc - base_c) * 2.0;
            span = span * 0.5;
        } else if (u >= 1.0) {
            let cx = select(-0.25, 0.25, loc.x >= 0.0);
            let cy = select(-0.25, 0.25, loc.y >= 0.0);
            let base_c = vec2<f32>(-cy, cx);
            orig = orig + base_c * (span * 2.0);
            loc = (loc - vec2<f32>(cx, cy)) * 2.0;
            span = span * 0.5;
        } else {
            let ang = u * PI * 0.5;
            let sub_half = 0.25 * mix(1.0, 0.96, sin(2.0 * ang)) * max(cos(ang), sin(ang));
            var hit = false;
            var next_loc = vec2<f32>(0.0);
            for (var q = 0; q < 4; q = q + 1) {
                let bx = select(-0.25, 0.25, (q & 1) == 1);
                let by = select(-0.25, 0.25, q >= 2);
                let base_c = vec2<f32>(bx, by);
                let cur_c = qs_rot_cw(base_c, ang);
                let d = loc - cur_c;
                if (abs(d.x) <= sub_half && abs(d.y) <= sub_half) {
                    orig = orig + base_c * (span * 2.0);
                    next_loc = (d / max(sub_half, 1e-4)) * 0.5;
                    span = span * 0.5;
                    hit = true;
                    break;
                }
            }
            if (!hit) {
                ok = false;
            } else {
                loc = next_loc;
            }
        }
    }

    if (!ok) {
        return vec3<f32>(0.0);
    }

    // Final slice (0.80..1.00) turns each 1/16 tile upright into the exact 90-degree frame.
    let u_final = smoothstep(0.05, 0.95, clamp((phase - 0.80) / 0.20, 0.0, 1.0));
    let src_in_tile = qs_rot_ccw(loc, u_final * PI * 0.5);
    if (abs(src_in_tile.x) > 0.5 || abs(src_in_tile.y) > 0.5) {
        return vec3<f32>(0.0);
    }
    let src_uv = vec2<f32>(0.5) + orig + src_in_tile * (1.0 / 16.0);

    let k = pic_newest();
    let now = qs_sample_turn(k, src_uv, turn_count, size);
    var col = now;
    if (pic_has(k - 1)) {
        col = mix(qs_sample_turn(k - 1, src_uv, turn_count, size), now, pic_crossfade(t));
    } else {
        col = now * pic_crossfade(t);
    }
    let edge_fade = smoothstep(0.50, 0.44, max(abs(local.x), abs(local.y)));
    return col * edge_fade * 0.85;
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    if (pic_newest() < 0) {
        return vec3<f32>(0.0);
    }
    let n = clamp(round(aspect() / 1.65), 1.0, 2.0);
    let size = min(0.68, aspect() * select(0.76, 0.42, n > 1.5));
    var col = vec3<f32>(0.0);
    for (var i = 0; i < 2; i = i + 1) {
        let fi = f32(i);
        if (fi >= n) {
            break;
        }
        let c = qs_center(fi, n, size * 0.5, t);
        col = max(col, qs_draw_print(p, c, size, t, g.seed * 4.0 + fi * 0.42));
    }
    return col;
}
