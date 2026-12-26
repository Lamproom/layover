// Mirror Sphere: a spinning faceted mirror ball gliding across the dark while
// soft reflected light motes sweep over the background behind it.
// After Discoball by Jamie Zawinski.
//
// Tier M: draw 0 is 1 dark core sphere, draw 1 is 120 angled mirror tile cubes.

const MS_CAM_DIST: f32 = 10.6;
const MS_FOV_Y: f32 = 0.42;
const MS_TILES: u32 = 120u;

fn ms_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn ms_scale() -> f32 {
    return min(1.0, aspect() * 0.85);
}

fn ms_drift(t: f32) -> vec3<f32> {
    let s = g.seed;
    let sc = ms_scale();
    let half_h = MS_CAM_DIST * tan(MS_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 1.15 * sc, 0.0);
    let ry = max(half_h - 1.15 * sc, 0.0);
    let wx = ms_walk(t * 0.071 / max(rx, 0.25) + s * 3.5) * 2.0 - 1.0;
    let wy = ms_walk(t * 0.055 / max(ry, 0.25) + s * 5.1) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, 0.0);
}

fn ms_tile_dir(i: u32) -> vec3<f32> {
    let fi = f32(i) + 0.5;
    let y = 1.0 - 2.0 * fi / f32(MS_TILES);
    let r = sqrt(max(1.0 - y * y, 0.0));
    let phi = 2.3999632 * fi;
    return vec3<f32>(cos(phi) * r, y, sin(phi) * r);
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    // Soft dim reflected motes drifting gently behind the mirror ball.
    var acc = vec3<f32>(0.0);
    let a = aspect();
    for (var i = 0u; i < 14u; i = i + 1u) {
        let fi = f32(i);
        let h = hash22(vec2<f32>(fi * 2.71, g.seed * 19.0));
        let cx = a * fract(h.x + t * (0.045 + 0.025 * h.y) * select(-1.0, 1.0, (i & 1u) == 0u));
        let cy = fract(h.y + 0.25 * sin(t * 0.23 + fi * 1.3));
        let d = length(p - vec2<f32>(cx, cy));
        let glow = exp(-d * d / 0.0022);
        let hue = fi / 14.0 + t * 0.04 + g.seed;
        let col = 0.5 + 0.45 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
        acc = acc + col * glow * 0.14;
    }
    return min(acc, vec3<f32>(0.45));
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, MS_CAM_DIST), vec3<f32>(0.0), MS_FOV_Y, 2.0, 26.0);
    cam.ambient = vec3<f32>(0.03, 0.03, 0.04);
    let a = t * 0.15 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.8 * sin(a), 0.72, 0.7 * cos(a) + 0.4));
    cam.fill_dir = normalize(vec3<f32>(-0.75 * cos(a), -0.45, -0.5));
    cam.fill_col = vec3<f32>(0.34, 0.22, 0.48);
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let sc = ms_scale();
    let s = g.seed * TAU;
    let world_m = mesh_translate(ms_drift(t))
        * mesh_rot_y(t * 0.36 + s)
        * mesh_rot_x(0.32 + 0.22 * sin(t * 0.12))
        * mesh_rot_z(0.2 * cos(t * 0.09))
        * mesh_scale(vec3<f32>(sc));

    if (draw == 0u) {
        if (inst >= 1u) {
            return mesh_instance_none();
        }
        let m = world_m * mesh_scale(vec3<f32>(1.72));
        return mesh_material(mesh_instance_mat(m, vec3<f32>(0.04, 0.045, 0.06)), 0.7, 0.2, 0.2, vec3<f32>(0.0));
    }
    if (inst >= MS_TILES) {
        return mesh_instance_none();
    }
    let n = ms_tile_dir(inst);
    let ref_v = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(n.y) > 0.9);
    let side = normalize(cross(ref_v, n));
    let up = cross(n, side);
    let pos = n * 0.89;
    let basis = mat4x4<f32>(
        vec4<f32>(side * 0.19, 0.0),
        vec4<f32>(up * 0.19, 0.0),
        vec4<f32>(n * 0.04, 0.0),
        vec4<f32>(pos, 1.0),
    );
    let hue = f32(inst) * 0.047 + t * 0.025 + g.seed;
    let tint = 0.62 + 0.34 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
    let glint = pow(0.5 + 0.5 * sin(t * 1.1 + f32(inst) * 2.13), 6.0);
    return mesh_material(mesh_instance_mat(world_m * basis, tint), 0.10, 0.92, 0.65, tint * (0.04 + 0.16 * glint));
}
