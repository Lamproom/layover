// Cathode Set: drifting curved 4:3 CRT screens displaying your pictures with
// scanlines, phosphor grille, soft glass sheen and gentle channel-change roll.
// After AnalogTV by Trevor Blackwell.
//
// Tier I, two slots, crossfading.

fn ct_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn ct_center(i: f32, n: f32, half_sz: vec2<f32>, t: f32) -> vec2<f32> {
    let s = hash11(g.seed * 79.0 + i * 31.1);
    let bay_w = aspect() / n;
    let x0 = i * bay_w;
    let mx = min(half_sz.x * 0.55 + 0.02, bay_w * 0.22);
    let my = min(half_sz.y * 0.55 + 0.02, 0.22);
    let sx = max(bay_w - 2.0 * mx, 0.05);
    let sy = max(1.0 - 2.0 * my, 0.05);
    let wx = ct_walk(t * (0.135 + 0.021 * i) / max(sx, 0.25) + s * 2.3 + i * 0.8);
    let wy = ct_walk(t * (0.098 - 0.014 * i) / max(sy, 0.25) + s * 5.1 + i * 1.4);
    return vec2<f32>(x0 + mx + sx * wx, my + sy * wy);
}

fn ct_cover(k: i32, uv: vec2<f32>, tube_aspect: f32) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let a = max(pic_aspect(k), 0.2);
    let ratio = tube_aspect / a;
    let scale = select(vec2<f32>(1.0, 1.0 / max(ratio, 0.2)), vec2<f32>(ratio, 1.0), ratio <= 1.0);
    let fuv = (uv - vec2<f32>(0.5)) * scale + vec2<f32>(0.5);
    return pic(k, fuv, 0.50);
}

fn ct_signal(uv: vec2<f32>, tube_aspect: f32, t: f32) -> vec3<f32> {
    let k = pic_newest();
    let fade = pic_crossfade(t);
    let roll = sin(PI * fade) * 0.14;
    let ruv = vec2<f32>(uv.x, fract(uv.y + roll));
    let now = ct_cover(k, ruv, tube_aspect);
    if (!pic_has(k - 1)) {
        return now * fade;
    }
    return mix(ct_cover(k - 1, ruv, tube_aspect), now, fade);
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let k = pic_newest();
    if (k < 0) {
        return vec3<f32>(0.0);
    }
    let n = clamp(round(aspect() / 1.6), 1.0, 2.0);
    let tube_aspect = 1.333;
    let tube_h = min(0.44, aspect() * select(0.46, 0.30, n > 1.5));
    let tube_w = tube_h * tube_aspect;
    let half_sz = vec2<f32>(tube_w * 0.5, tube_h * 0.5);
    var col = vec3<f32>(0.0);

    for (var i = 0; i < 2; i = i + 1) {
        let fi = f32(i);
        if (fi >= n) {
            break;
        }
        let c = ct_center(fi, n, half_sz, t);
        let q = (p - c) / half_sz;
        let aq = abs(q);
        // Dark outer bezel frame around the rounded tube.
        if (aq.x > 1.12 || aq.y > 1.14) {
            continue;
        }
        let bezel_d = max(aq.x - 1.08, aq.y - 1.10);
        let bezel_mask = 1.0 - smoothstep(-0.02, 0.02, bezel_d);
        let spill = exp(-dot(q, q) * 1.4) * 0.07;
        var set_col = vec3<f32>(0.03, 0.032, 0.038) * bezel_mask + vec3<f32>(0.04, 0.045, 0.055) * spill;

        // Barrel-distorted superellipse glass face.
        let r2 = dot(q, q);
        let sq = q * (1.0 + 0.14 * r2);
        let qx2 = sq.x * sq.x;
        let qy2 = sq.y * sq.y;
        let super_d = qx2 * qx2 + qy2 * qy2;
        let tube_mask = 1.0 - smoothstep(0.92, 1.02, super_d);
        if (tube_mask > 0.001) {
            let base_uv = clamp(sq * 0.495 + vec2<f32>(0.5), vec2<f32>(0.001), vec2<f32>(0.999));
            let ca = 0.0045;
            let cr = ct_signal(base_uv + vec2<f32>(ca, 0.0), tube_aspect, t).r;
            let cg = ct_signal(base_uv, tube_aspect, t).g;
            let cb = ct_signal(base_uv - vec2<f32>(ca, 0.0), tube_aspect, t).b;
            var img = vec3<f32>(cr, cg, cb);

            // Soft muted snow during channel crossfades (no harsh strobing).
            let snow_amt = sin(PI * pic_crossfade(t)) * 0.18;
            if (snow_amt > 0.005) {
                let s_val = hash21(floor(base_uv * vec2<f32>(180.0, 120.0)) + vec2<f32>(floor(t * 18.0) * 3.1, fi * 7.0));
                img = mix(img, vec3<f32>(s_val * 0.55), snow_amt);
            }

            // Fade scanlines and aperture grille out when the tube is small to prevent Nyquist moire.
            let px_h = tube_h * g.target_size.y;
            let detail_aa = smoothstep(220.0, 480.0, px_h);
            let scan = mix(1.0, 0.84 + 0.16 * sin(base_uv.y * 96.0 * PI), detail_aa);
            let g_ph = fract(base_uv.x * 110.0) * 3.0;
            let grille_raw = vec3<f32>(
                0.88 + 0.12 * step(g_ph, 1.0),
                0.88 + 0.12 * step(1.0, g_ph) * step(g_ph, 2.0),
                0.88 + 0.12 * step(2.0, g_ph),
            );
            let grille = mix(vec3<f32>(1.0), grille_raw, detail_aa);
            let vig = clamp(1.0 - 0.34 * super_d, 0.0, 1.0);
            let glare_q = (sq - vec2<f32>(-0.42, 0.38)) * vec2<f32>(1.6, 2.4);
            let glare = exp(-dot(glare_q, glare_q) * 2.2) * 0.06;
            let screen_col = (img * scan * grille * vig + vec3<f32>(glare)) * 0.82;
            set_col = mix(set_col, screen_col, tube_mask);
        }
        col = max(col, set_col);
    }
    return clamp(col, vec3<f32>(0.0), vec3<f32>(1.0));
}
