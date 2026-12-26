// Picture Wheel: a tilted 3D carousel ring of eight framed picture cards
// orbiting slowly across the dark, updating one card at a time. After
// Carousel by Jamie Zawinski.
//
// Tier M + Tier I: draw 0 is 8 `mesh::quad` cards across 10 picture slots.

const PW_CAM_DIST: f32 = 9.4;
const PW_FOV_Y: f32 = 0.48;
const PW_CARDS: u32 = 8u;
const PW_CARD_ASPECT: f32 = 1.25;

fn pw_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn pw_ring_drift(t: f32) -> vec3<f32> {
    let half_h = PW_CAM_DIST * tan(PW_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 2.6, 0.0);
    let ry = max(half_h - 1.0, 0.0);
    let wx = pw_walk(t * 0.14 / max(rx, 0.5) + g.seed * 3.9) * 2.0 - 1.0;
    let wy = pw_walk(t * 0.09 / max(ry, 0.5) + g.seed * 6.1) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, 0.0);
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.95, PW_CAM_DIST), vec3<f32>(0.0, -0.05, 0.0), PW_FOV_Y, 1.5, 28.0);
    cam.ambient = vec3<f32>(0.05, 0.05, 0.06);
    let a = t * 0.12 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.5 * sin(a), 0.72, 0.85));
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(_draw: u32, inst: u32, t: f32) -> MeshInstance {
    if (inst >= PW_CARDS) {
        return mesh_instance_none();
    }
    let fi = f32(inst);
    let sc = min(1.0, aspect() * 0.78);
    let radius = 2.55 * sc;
    let card_h = 1.28 * sc;
    let card_w = card_h * PW_CARD_ASPECT;
    let ang = fi / f32(PW_CARDS) * TAU + t * 0.22 + g.seed * TAU;
    let bob = 0.16 * sc * sin(t * 0.62 + fi * 1.3);
    let world_m = mesh_translate(pw_ring_drift(t))
        * mesh_rot_x(0.16 + 0.08 * sin(t * 0.19));
    let pos = vec3<f32>(radius * sin(ang), bob, radius * cos(ang));
    let model = world_m
        * mesh_translate(pos)
        * mesh_rot_y(ang)
        * mesh_scale(vec3<f32>(card_w, card_h, 1.0));
    let depth_fade = mix(0.28, 0.95, 0.5 + 0.5 * cos(ang));
    return mesh_material(mesh_instance_mat(model, vec3<f32>(fi, depth_fade, 0.0)), 0.4, 0.0, 0.2, vec3<f32>(0.0));
}

fn pw_cover_uv(k: i32, uv: vec2<f32>) -> vec2<f32> {
    let a = max(pic_aspect(k), 0.2);
    let ratio = PW_CARD_ASPECT / a;
    let scale = select(vec2<f32>(1.0, 1.0 / max(ratio, 0.2)), vec2<f32>(ratio, 1.0), ratio <= 1.0);
    return (uv - vec2<f32>(0.5)) * scale + vec2<f32>(0.5);
}

fn pw_photo(k: i32, uv: vec2<f32>) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.03, 0.035, 0.045);
    }
    let fuv = pw_cover_uv(k, uv);
    return pic(k, fuv, 0.34) * pic_inside(k, fuv, 0.015);
}

fn mesh_surface(in: MeshVsOut, _cam: MeshCamera, front_facing: bool) -> vec4<f32> {
    let depth_fade = in.color_rough.y;
    if (!front_facing) {
        return vec4<f32>(vec3<f32>(0.07, 0.075, 0.09) * depth_fade, 1.0);
    }
    let newest = pic_newest();
    if (newest < 0) {
        return vec4<f32>(vec3<f32>(0.03, 0.035, 0.045) * depth_fade, 1.0);
    }
    let bay = i32(in.color_rough.x + 0.5);
    let n_bays = i32(PW_CARDS);
    let rem = ((newest - bay) % n_bays + n_bays) % n_bays;
    let k = newest - rem;
    let prev = k - n_bays;
    let cur = pw_photo(k, in.uv);
    var col = cur;
    if (pic_has(prev) && pics.fade > 0.0) {
        let mix_t = smoothstep(0.0, 1.0, pic_age(k, g.time) / pics.fade);
        col = mix(pw_photo(prev, in.uv), cur, mix_t);
    }

    let border = min(min(in.uv.x, 1.0 - in.uv.x) * PW_CARD_ASPECT, min(in.uv.y, 1.0 - in.uv.y));
    let frame = smoothstep(0.025, 0.040, border);
    col = mix(vec3<f32>(0.16, 0.17, 0.19), col, frame);
    return vec4<f32>(col * depth_fade, 1.0);
}
