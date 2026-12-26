// Cube Waves: nested rippling kinetic cube shells twisting in phase and
// gliding across the dark under a turning key light.
// After Cubenetic by Jamie Zawinski.
//
// Tier M: draw 0 is 64 instanced cubes arranged in nested layers with harmonic
// twist and radial ripple.

const CW_CAM_DIST: f32 = 10.5;
const CW_FOV_Y: f32 = 0.42;

fn cw_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn cw_scale() -> f32 {
    return min(1.0, aspect() * 0.85);
}

fn cw_drift(t: f32) -> vec3<f32> {
    let s = g.seed;
    let sc = cw_scale();
    let half_h = CW_CAM_DIST * tan(CW_FOV_Y * 0.5);
    let r = 1.05 * sc;
    let rx = max(half_h * aspect() - r, 0.0);
    let ry = max(half_h - r, 0.0);
    let wx = cw_walk(t * 0.071 / max(rx, 0.25) + s * 3.1) * 2.0 - 1.0;
    let wy = cw_walk(t * 0.053 / max(ry, 0.25) + s * 5.7) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, 0.0);
}

fn cw_palette(u: f32, t: f32) -> vec3<f32> {
    let h = u + t * 0.015 + g.seed;
    return 0.42 + 0.34 * cos(TAU * (h + vec3<f32>(0.0, 0.33, 0.67)));
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, CW_CAM_DIST), vec3<f32>(0.0), CW_FOV_Y, 2.0, 24.0);
    cam.ambient = vec3<f32>(0.04, 0.045, 0.055);
    let a = t * 0.13 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.8 * sin(a), 0.65 + 0.25 * cos(a * 0.7), 0.8 * cos(a) + 0.3));
    cam.fill_dir = normalize(vec3<f32>(-0.7 * cos(a * 0.8), -0.45, -0.55));
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(_draw: u32, inst: u32, t: f32) -> MeshInstance {
    if (inst >= 64u) {
        return mesh_instance_none();
    }
    let layer = inst / 16u;
    let sub = inst % 16u;
    let fi = f32(sub);
    let fl = f32(layer);
    let sc = cw_scale();
    let s = g.seed * TAU;

    // Arrange 16 cubes per shell on a 4x4 grid around the local origin.
    let gx = f32(sub % 4u) - 1.5;
    let gy = f32(sub / 4u) - 1.5;
    let shell_r = (0.34 + fl * 0.19) * sc;
    let wave = sin(t * 0.52 + fl * 0.95 + (gx * gx + gy * gy) * 0.45);
    let twist = t * (0.28 - fl * 0.045) + fl * 0.42 + wave * 0.38;

    let local_p = vec3<f32>(
        gx * shell_r * 0.52,
        gy * shell_r * 0.52,
        (fl - 1.5) * 0.30 * sc + 0.16 * sc * wave,
    );
    let world_m = mesh_translate(cw_drift(t))
        * mesh_rot_y(t * 0.22 + s)
        * mesh_rot_x(t * 0.17 + 0.4 * sin(t * 0.09))
        * mesh_rot_z(t * 0.11);
    let cell_m = mesh_rot_z(twist)
        * mesh_translate(local_p)
        * mesh_rot_x(wave * 0.8 + fi * 0.12)
        * mesh_rot_y(t * 0.31 + fl * 0.6)
        * mesh_scale(vec3<f32>((0.16 + 0.06 * sin(t * 0.4 + fl + fi * 0.2)) * sc));

    let col = cw_palette(fl * 0.18 + fi * 0.025, t);
    let rim_col = col * (0.06 + 0.04 * (0.5 + 0.5 * wave));
    return mesh_material(mesh_instance_mat(world_m * cell_m, col), 0.28, 0.38, 0.52, rim_col);
}
