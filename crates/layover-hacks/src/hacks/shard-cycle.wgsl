// Shard Cycle: a faceted crystal that cracks apart into swirling tumbling
// shards and smoothly reassembles in endless cycles across the dark.
// After Crumbler by Jamie Zawinski.
//
// Tier M: draw 0 is 36 cube shards, draw 1 is 36 octahedron shards.

const SC_CAM_DIST: f32 = 11.2;
const SC_FOV_Y: f32 = 0.42;
const SC_PER_DRAW: u32 = 36u;

fn sc_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn sc_scale() -> f32 {
    return min(1.0, aspect() * 0.84);
}

fn sc_drift(t: f32) -> vec3<f32> {
    let s = g.seed;
    let sc = sc_scale();
    let half_h = SC_CAM_DIST * tan(SC_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 1.35 * sc, 0.0);
    let ry = max(half_h - 1.35 * sc, 0.0);
    let wx = sc_walk(t * 0.069 / max(rx, 0.25) + s * 2.1) * 2.0 - 1.0;
    let wy = sc_walk(t * 0.053 / max(ry, 0.25) + s * 6.3) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, 0.0);
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, SC_CAM_DIST), vec3<f32>(0.0), SC_FOV_Y, 2.0, 26.0);
    cam.ambient = vec3<f32>(0.07, 0.075, 0.09);
    let a = t * 0.14 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.75 * sin(a), 0.72, 0.75 * cos(a) + 0.35));
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    if (inst >= SC_PER_DRAW) {
        return mesh_instance_none();
    }
    let sc = sc_scale();
    let id = draw * SC_PER_DRAW + inst;
    let fid = f32(id);
    let cycle = 18.0;
    let raw = t / cycle + g.seed * 1.7;
    let round_id = floor(raw);
    let phase = fract(raw);
    // Smooth burst outward, linger swirling, then reassemble cleanly.
    let burst = smoothstep(0.08, 0.42, phase) * smoothstep(0.94, 0.56, phase);
    let h1 = hash22(vec2<f32>(fid * 1.73, round_id * 3.1 + g.seed * 43.0));
    let h2 = hash22(vec2<f32>(fid * 4.19 + 5.0, round_id * 2.3 + g.seed * 17.0));

    // Pack shards on a shell around the crystal center.
    let fi = f32(inst) + 0.5;
    let y = 1.0 - 2.0 * fi / f32(SC_PER_DRAW);
    let r = sqrt(max(1.0 - y * y, 0.0));
    let phi = 2.3999632 * fi + select(0.0, 1.2, draw == 1u);
    let home = vec3<f32>(cos(phi) * r, y, sin(phi) * r) * select(0.55, 0.72, draw == 1u);
    let dir = normalize(home + (vec3<f32>(h1, h2.x) - 0.5) * 0.45);
    let swirl_ang = burst * (1.2 + 2.0 * h2.y) * select(-1.0, 1.0, (id & 1u) == 0u);
    let offset = home + dir * (burst * (1.15 + 0.85 * h1.x));
    let pos = (mesh_rot_y(swirl_ang) * vec4<f32>(offset, 1.0)).xyz * sc;

    let world_m = mesh_translate(sc_drift(t))
        * mesh_rot_y(t * 0.24 + g.seed * TAU)
        * mesh_rot_x(t * 0.16 + 0.25 * sin(t * 0.09));
    let spin = vec3<f32>(
        burst * 3.8 * (h1.x - 0.5) + t * 0.15,
        burst * 4.2 * (h1.y - 0.5) + fi * 0.4,
        burst * 3.1 * (h2.x - 0.5),
    );
    let size = select(vec3<f32>(0.24, 0.18, 0.22), vec3<f32>(0.30, 0.22, 0.30), draw == 1u) * sc;
    let m = world_m * mesh_trs(pos, spin, size);

    let hue = fid / f32(SC_PER_DRAW * 2u) + t * 0.022 + g.seed;
    let col = 0.50 + 0.38 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
    return mesh_material(mesh_instance_mat(m, col), 0.22, 0.45, 0.6, col * (0.04 + 0.10 * burst));
}
