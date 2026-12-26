// Block Stack: a stateless conveyor of colorful cubes rising into a rotating
// staggered tower and tumbling away smoothly from the top across the dark.
// After CubeStack by Jamie Zawinski.
//
// Tier M: draw 0 is 72 instanced cubes cycling seamlessly through base drop,
// stacked rise, and top dispersal.

const BS_CAM_DIST: f32 = 11.5;
const BS_FOV_Y: f32 = 0.42;
const BS_COUNT: u32 = 72u;
const BS_LAYERS: f32 = 18.0;

fn bs_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn bs_scale() -> f32 {
    return min(1.0, aspect() * 0.85);
}

fn bs_drift(t: f32) -> vec3<f32> {
    let s = g.seed;
    let sc = bs_scale();
    let half_h = BS_CAM_DIST * tan(BS_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 1.15 * sc, 0.0);
    let ry = max(half_h - 1.35 * sc, 0.0);
    let wx = bs_walk(t * 0.067 / max(rx, 0.25) + s * 2.3) * 2.0 - 1.0;
    let wy = bs_walk(t * 0.049 / max(ry, 0.25) + s * 6.1) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, 0.0);
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, BS_CAM_DIST), vec3<f32>(0.0), BS_FOV_Y, 2.0, 26.0);
    cam.ambient = vec3<f32>(0.04, 0.04, 0.05);
    let a = t * 0.14 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.75 * sin(a), 0.72, 0.75 * cos(a) + 0.35));
    cam.fill_dir = normalize(vec3<f32>(-0.65, -0.35, -0.6));
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(_draw: u32, inst: u32, t: f32) -> MeshInstance {
    if (inst >= BS_COUNT) {
        return mesh_instance_none();
    }
    let slot = inst % 4u;
    let fi = f32(inst);
    let layer_idx = f32(inst / 4u);
    let sc = bs_scale();

    // Normalized age in [0, 1) as cubes enter at the bottom, climb, and peel off.
    let cycle = 26.0;
    let raw = t / cycle + layer_idx / BS_LAYERS + g.seed * 0.37;
    let u = fract(raw);
    let round_id = floor(raw);
    let h = hash22(vec2<f32>(round_id * 3.1 + fi * 0.73, g.seed * 29.0));

    let enter = smoothstep(0.0, 0.14, u);
    let leave = smoothstep(0.78, 1.0, u);
    let env = enter * (1.0 - leave);
    if (env <= 0.005) {
        return mesh_instance_none();
    }

    let y = mix(-1.45, 1.45, u) * sc;
    let quad_ang = f32(slot) * PI * 0.5 + layer_idx * 0.35 + sin(t * 0.19 + u * 2.5) * 0.25;
    let base_r = (0.34 + 0.16 * (1.0 - u * 0.35)) * sc;
    let scatter_r = leave * leave * (0.95 + 0.45 * h.x) * sc;
    let drop_in = (1.0 - enter) * (1.0 - enter) * 0.85 * sc;
    let r = base_r + scatter_r + drop_in;

    let pos = vec3<f32>(cos(quad_ang) * r, y + leave * 0.4 * sc * (h.y - 0.3), sin(quad_ang) * r);
    let spin = vec3<f32>(
        leave * 2.4 * (h.x - 0.5) + (1.0 - enter) * 1.2,
        quad_ang + leave * 1.8,
        leave * 2.2 * (h.y - 0.5),
    );
    let size = vec3<f32>(0.34, 0.15, 0.24) * sc * env;

    let world_m = mesh_translate(bs_drift(t))
        * mesh_rot_y(t * 0.23 + g.seed * TAU)
        * mesh_rot_x(0.42 + 0.28 * sin(t * 0.11));
    let model = world_m * mesh_trs(pos, spin, size);

    let hue = fi * 0.055 + round_id * 0.17 + t * 0.012;
    let col = 0.44 + 0.34 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
    return mesh_material(mesh_instance_mat(model, col * env), 0.32, 0.28, 0.48, col * 0.04 * env);
}
