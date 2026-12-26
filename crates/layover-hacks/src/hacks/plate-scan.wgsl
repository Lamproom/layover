// Plate Scan: drifting optical inspection windows zoom smoothly into your
// pictures over a dim table with fine reticles, calibration ticks and soft
// phosphor scan lines. After Esper by Jamie Zawinski.
//
// Tier I, two slots, crossfading.

const PS_AMBIENT: f32 = 0.025;

fn ps_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn ps_win_center(i: f32, n: f32, half_sz: vec2<f32>, t: f32) -> vec2<f32> {
    let s = hash11(g.seed * 73.0 + i * 29.3);
    let bay_w = aspect() / n;
    let x0 = i * bay_w;
    let mx = min(half_sz.x * 0.65 + 0.02, bay_w * 0.24);
    let my = min(half_sz.y * 0.65 + 0.02, 0.24);
    let sx = max(bay_w - 2.0 * mx, 0.05);
    let sy = max(1.0 - 2.0 * my, 0.05);
    let wx = ps_walk(t * (0.14 + 0.02 * i) / max(sx, 0.2) + s * 2.1 + i * 0.9);
    let wy = ps_walk(t * (0.105 - 0.015 * i) / max(sy, 0.2) + s * 4.7 + i * 1.3);
    return vec2<f32>(x0 + mx + sx * wx, my + sy * wy);
}

fn ps_photo(k: i32, q: vec2<f32>, mip_zoom: f32, t: f32) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let h = pic_cover(k) * 1.12;
    let drift = 0.025 * vec2<f32>(sin(t * 0.021 + f32(k)), cos(t * 0.026 + f32(k)));
    let uv = pic_uv(k, q, vec2<f32>(aspect() * 0.5, 0.5) + drift, h);
    return pic(k, uv, h * mip_zoom);
}

fn ps_mix_photo(q: vec2<f32>, mip_zoom: f32, t: f32) -> vec3<f32> {
    let k = pic_newest();
    let now = ps_photo(k, q, mip_zoom, t);
    if (!pic_has(k - 1)) {
        return now * pic_crossfade(t);
    }
    return mix(ps_photo(k - 1, q, mip_zoom, t), now, pic_crossfade(t));
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let k = pic_newest();
    if (k < 0) {
        return vec3<f32>(0.0);
    }
    var col = ps_mix_photo(p, 1.0, t) * PS_AMBIENT;

    let n = clamp(round(aspect() / 1.7), 1.0, 2.0);
    let win_h = min(0.40, aspect() * select(0.46, 0.30, n > 1.5));
    let win_w = win_h * 1.32;
    let half_sz = vec2<f32>(win_w * 0.5, win_h * 0.5);
    let px = 1.5 / max(g.target_size.y, 1.0);

    for (var i = 0; i < 2; i = i + 1) {
        let fi = f32(i);
        if (fi >= n) {
            break;
        }
        let c = ps_win_center(fi, n, half_sz, t);
        let q = p - c;
        let d_box = max(abs(q.x) - half_sz.x, abs(q.y) - half_sz.y);
        if (d_box > 0.015) {
            continue;
        }
        let zoom = 1.95 + 0.65 * sin(t * 0.24 + fi * 2.3 + g.seed * TAU);
        let focus_raw = c + vec2<f32>(0.10 * sin(t * 0.14 + fi * 1.7), 0.08 * cos(t * 0.12 + fi * 2.9));
        let pad = half_sz / zoom;
        let focus_pt = clamp(focus_raw, pad, vec2<f32>(aspect(), 1.0) - pad);
        let inner = ps_mix_photo(focus_pt + q / zoom, zoom, t);
        let detail_aa = smoothstep(140.0, 320.0, win_h * g.target_size.y);
        let scan_lines = mix(1.0, 0.92 + 0.08 * sin(q.y * g.target_size.y * 1.6), detail_aa);
        let scan_y = (fract(t * 0.28 + fi * 0.45) - 0.5) * (win_h + 0.14);
        let scan_bar = exp(-((q.y - scan_y) * (q.y - scan_y)) / (0.018 * 0.018)) * 0.18;
        let tint = vec3<f32>(0.78, 0.96, 1.00);
        let mask = 1.0 - smoothstep(-px, px, d_box);
        var win_col = inner * tint * scan_lines * 0.80 + vec3<f32>(0.10, 0.26, 0.30) * scan_bar;

        // Corner brackets and calibration ticks.
        let aq = abs(q);
        let border = abs(d_box) < 0.0045;
        let in_corner = (half_sz.x - aq.x < 0.065) || (half_sz.y - aq.y < 0.065);
        let bracket = select(0.0, 0.55, border && in_corner);
        let tick_x = select(0.0, 0.30, abs(aq.y - half_sz.y + 0.010) < 0.008 && fract(q.x * 26.0) < 0.10);
        let tick_y = select(0.0, 0.30, abs(aq.x - half_sz.x + 0.010) < 0.008 && fract(q.y * 26.0) < 0.10);
        let cross_h = (1.0 - smoothstep(0.0, 0.0022, abs(q.y))) * step(0.025, aq.x) * step(aq.x, 0.095) * 0.35;
        let cross_v = (1.0 - smoothstep(0.0, 0.0022, abs(q.x))) * step(0.025, aq.y) * step(aq.y, 0.095) * 0.35;
        let hud = (bracket + tick_x + tick_y + cross_h + cross_v) * vec3<f32>(0.38, 0.86, 0.92);
        win_col = win_col * mask + hud * (1.0 - smoothstep(0.004, 0.012, d_box));
        col = max(col, win_col);
    }
    return clamp(col, vec3<f32>(0.0), vec3<f32>(1.0));
}
