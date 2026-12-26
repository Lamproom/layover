// Night Slides: a framed print gliding across the dark canvas with slow
// Ken Burns pans and zooms, crossfading gently between your pictures.
// After GLSlideshow by Jamie Zawinski.
//
// Tier I, two slots, crossfading.

fn ns_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn ns_slide_size(k: i32, t: f32) -> vec2<f32> {
    let fh = min(0.46, aspect() * 0.44);
    let a_cur = clamp(pic_aspect(k), 0.72, 1.65);
    var a = a_cur;
    if (pic_has(k - 1)) {
        a = mix(clamp(pic_aspect(k - 1), 0.72, 1.65), a_cur, pic_crossfade(t));
    }
    let w = min(fh * a, aspect() * 0.86);
    let h = min(fh, w / max(a, 0.2));
    return vec2<f32>(w, h);
}

fn ns_seen(k: i32, q: vec2<f32>, frame_sz: vec2<f32>, t: f32) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let age = pic_age(k, t);
    let span = max(pics.hold + pics.fade, 1.0);
    // Non-clamped cosine travel keeps the outgoing photo moving across fades and late decodes.
    let travel = 0.5 - 0.5 * cos(PI * (age / span));
    let h_hash = hash22(vec2<f32>(f32(k) * 3.17, g.seed * 41.0));
    let dir_s = select(-1.0, 1.0, h_hash.x > 0.5);
    let zoom = mix(1.08, 1.28, select(1.0 - travel, travel, h_hash.y > 0.5));
    let a = max(pic_aspect(k), 0.2);
    let cover_h = max(frame_sz.y, frame_sz.x / a) * zoom;
    let slack_x = max(cover_h * a - frame_sz.x, 0.0) * 0.42;
    let slack_y = max(cover_h - frame_sz.y, 0.0) * 0.42;
    let pan = vec2<f32>(
        dir_s * mix(-slack_x, slack_x, travel),
        select(-1.0, 1.0, h_hash.y > 0.5) * mix(-slack_y, slack_y, travel) * 0.65,
    );
    let uv = pic_uv(k, q, pan, cover_h);
    return pic(k, uv, cover_h);
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let k = pic_newest();
    if (k < 0) {
        return vec3<f32>(0.0);
    }
    let sz = ns_slide_size(k, t);
    // Keep walk bounds constant so crossfading between portrait and landscape never shifts phase.
    let fh_ref = min(0.46, aspect() * 0.44);
    let mx = min(fh_ref * 0.55, aspect() * 0.24);
    let my = min(fh_ref * 0.45, 0.22);
    let sx = max(aspect() - 2.0 * mx, 0.05);
    let sy = max(1.0 - 2.0 * my, 0.05);
    let c = vec2<f32>(
        mx + sx * ns_walk(t * 0.145 / max(sx, 0.25) + g.seed * 2.7),
        my + sy * ns_walk(t * 0.095 / max(sy, 0.25) + g.seed * 5.3),
    );
    let q = p - c;
    let d_box = max(abs(q.x) - sz.x * 0.5, abs(q.y) - sz.y * 0.5);
    let aa = 1.5 / max(g.target_size.y, 1.0);
    let mask = 1.0 - smoothstep(-0.025, aa, d_box);
    if (mask <= 0.001) {
        return vec3<f32>(0.0);
    }
    let now = ns_seen(k, q, sz, t);
    var col = now;
    if (pic_has(k - 1)) {
        col = mix(ns_seen(k - 1, q, sz, t), now, pic_crossfade(t));
    } else {
        col = now * pic_crossfade(t);
    }
    let rim = (1.0 - smoothstep(0.0, 0.006, abs(d_box + 0.002))) * 0.09;
    return col * mask * 0.78 + vec3<f32>(rim);
}
