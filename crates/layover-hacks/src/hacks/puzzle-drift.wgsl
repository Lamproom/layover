// Puzzle Drift: your pictures cut into 12 interlocking jigsaw pieces that
// assemble, drift apart tumbling in 3D, and rejoin smoothly across the dark.
// After Jigsaw by Jamie Zawinski.
//
// Tier M + Tier I: draw 0 is 12 `mesh::quad` pieces with complementary
// tab/blank SDF cutouts in `mesh_surface`.

const PZ_CAM_DIST: f32 = 9.2;
const PZ_FOV_Y: f32 = 0.46;
const PZ_COLS: i32 = 4;
const PZ_ROWS: i32 = 3;
const PZ_PAD: f32 = 0.32;
const PZ_CYCLE: f32 = 20.0;

fn pz_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn pz_edge_v(col: i32, row: i32) -> f32 {
    if (col < 0 || col >= PZ_COLS - 1) {
        return 0.0;
    }
    return select(-1.0, 1.0, hash21(vec2<f32>(f32(col) + 1.3, f32(row) * 3.7 + g.seed * 19.0)) > 0.5);
}

fn pz_edge_h(col: i32, row: i32) -> f32 {
    if (row < 0 || row >= PZ_ROWS - 1) {
        return 0.0;
    }
    return select(-1.0, 1.0, hash21(vec2<f32>(f32(col) * 2.9 + g.seed * 23.0, f32(row) + 5.1)) > 0.5);
}

// Signed distance to a single tab protruding toward +p_out (negative inside).
fn pz_knob_sdf(p_along: f32, p_out: f32) -> f32 {
    let head = length(vec2<f32>(p_along - 0.5, p_out - 0.145)) - 0.132;
    let dx = abs(p_along - 0.5) - 0.068;
    let dy = max(-0.02 - p_out, p_out - 0.125);
    let neck = max(dx, dy);
    return min(head, neck);
}

fn pz_edge_sdf(p_along: f32, p_out: f32, pol: f32) -> f32 {
    if (pol > 0.5) {
        return min(p_out, pz_knob_sdf(p_along, p_out));
    }
    if (pol < -0.5) {
        return max(p_out, -pz_knob_sdf(p_along, -p_out));
    }
    return p_out;
}

fn pz_piece_sdf(lc: vec2<f32>, col: i32, row: i32) -> f32 {
    let p_l = -pz_edge_v(col - 1, row);
    let p_r = pz_edge_v(col, row);
    let p_b = -pz_edge_h(col, row - 1);
    let p_t = pz_edge_h(col, row);
    let dl = pz_edge_sdf(lc.y, -lc.x, p_l);
    let dr = pz_edge_sdf(lc.y, lc.x - 1.0, p_r);
    let db = pz_edge_sdf(lc.x, -lc.y, p_b);
    let dt = pz_edge_sdf(lc.x, lc.y - 1.0, p_t);
    return max(max(dl, dr), max(db, dt));
}

fn pz_drift(t: f32) -> vec3<f32> {
    let half_h = PZ_CAM_DIST * tan(PZ_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 1.65, 0.0);
    let ry = max(half_h - 1.15, 0.0);
    let wx = pz_walk(t * 0.14 / max(rx, 0.4) + g.seed * 3.1) * 2.0 - 1.0;
    let wy = pz_walk(t * 0.10 / max(ry, 0.4) + g.seed * 5.7) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, 0.0);
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, PZ_CAM_DIST), vec3<f32>(0.0), PZ_FOV_Y, 1.5, 24.0);
    cam.ambient = vec3<f32>(0.07, 0.07, 0.08);
    let a = t * 0.18 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.55 * sin(a), 0.72, 0.85));
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(_draw: u32, inst: u32, t: f32) -> MeshInstance {
    if (inst >= u32(PZ_COLS * PZ_ROWS)) {
        return mesh_instance_none();
    }
    let col = i32(inst) % PZ_COLS;
    let row = i32(inst) / PZ_COLS;
    let k = pic_newest();
    var img_a = clamp(select(1.33, pic_aspect(k), k >= 0), 0.85, 1.75);
    if (k >= 0 && pic_has(k - 1)) {
        img_a = mix(clamp(pic_aspect(k - 1), 0.85, 1.75), img_a, pic_crossfade(t));
    }
    let puz_h = min(1.85, 1.55 * aspect() / max(img_a, 0.85));
    let puz_w = puz_h * img_a;
    let cell_w = puz_w / f32(PZ_COLS);
    let cell_h = puz_h / f32(PZ_ROWS);

    let ph = fract(t / PZ_CYCLE + g.seed);
    let scatter = smoothstep(0.24, 0.48, ph) * (1.0 - smoothstep(0.72, 0.96, ph));
    let h = hash22(vec2<f32>(f32(inst) * 3.13, g.seed * 41.0));
    let base_p = vec3<f32>(
        (f32(col) + 0.5 - f32(PZ_COLS) * 0.5) * cell_w,
        (f32(row) + 0.5 - f32(PZ_ROWS) * 0.5) * cell_h,
        0.0,
    );
    let radial = normalize(base_p + vec3<f32>(h.x - 0.5, h.y - 0.5, (h.x - 0.5) * 1.6) * 0.45);
    let off = radial * (scatter * mix(0.50, 1.15, h.y));
    let piece_rot = mesh_rot_y(scatter * (h.x - 0.5) * 3.4)
        * mesh_rot_x(scatter * (h.y - 0.5) * 2.8)
        * mesh_rot_z(scatter * sin(t * 0.55 + f32(inst)) * 1.1);

    let world_m = mesh_translate(pz_drift(t))
        * mesh_rot_y(0.28 * sin(t * 0.21 + g.seed * TAU))
        * mesh_rot_x(0.20 * cos(t * 0.17));
    let over = 1.0 + 2.0 * PZ_PAD;
    let model = world_m
        * mesh_translate(base_p + off)
        * piece_rot
        * mesh_scale(vec3<f32>(cell_w * over, cell_h * over, 1.0));
    return mesh_material(
        mesh_instance_mat(model, vec3<f32>(f32(col), f32(row), img_a)),
        0.45,
        0.0,
        0.25,
        vec3<f32>(0.0),
    );
}

fn pz_photo(k: i32, puv: vec2<f32>, puz_a: f32) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.0);
    }
    let a = max(pic_aspect(k), 0.2);
    let ratio = puz_a / a;
    let scale = select(vec2<f32>(1.0, 1.0 / max(ratio, 0.2)), vec2<f32>(ratio, 1.0), ratio <= 1.0);
    let fuv = (puv - vec2<f32>(0.5)) * scale + vec2<f32>(0.5);
    return pic(k, fuv, 0.55);
}

fn mesh_surface(in: MeshVsOut, cam: MeshCamera, front_facing: bool) -> vec4<f32> {
    let col_i = i32(in.color_rough.x + 0.5);
    let row_i = i32(in.color_rough.y + 0.5);
    let lc = in.uv * (1.0 + 2.0 * PZ_PAD) - vec2<f32>(PZ_PAD);
    let d = pz_piece_sdf(lc, col_i, row_i);
    if (d > -0.008) {
        discard;
    }

    let n = select(-normalize(in.world_normal), normalize(in.world_normal), front_facing);
    let l_dir = normalize(cam.light_dir);
    let lit = 0.42 + 0.54 * max(dot(n, l_dir), 0.0);
    if (!front_facing) {
        return vec4<f32>(vec3<f32>(0.15, 0.13, 0.105) * lit, 1.0);
    }

    let k = pic_newest();
    if (k < 0) {
        return vec4<f32>(vec3<f32>(0.04, 0.045, 0.055), 1.0);
    }
    let puz_a = max(in.color_rough.z, 0.5);
    let puv = (vec2<f32>(f32(col_i), f32(row_i)) + lc) / vec2<f32>(f32(PZ_COLS), f32(PZ_ROWS));
    let cur = pz_photo(k, puv, puz_a);
    var photo = cur;
    if (pic_has(k - 1)) {
        photo = mix(pz_photo(k - 1, puv, puz_a), cur, pic_crossfade(g.time));
    } else {
        photo = cur * pic_crossfade(g.time);
    }
    let bevel = smoothstep(-0.045, -0.008, d);
    let col = mix(photo, photo * 0.72 + vec3<f32>(0.12), bevel * 0.55);
    return vec4<f32>(col * lit, 1.0);
}
