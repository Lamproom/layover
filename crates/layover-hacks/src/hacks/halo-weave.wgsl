// Halo Weave: concentric precessing gyroscopic hoops carrying softly chasing
// luminous bead nodes gliding across the dark.
// After Raverhoop by Jamie Zawinski.
//
// Tier M: draw 0 is 12 tori (hoops), draw 1 is 96 spheres (8 chasing beads per hoop).

const HWV_CAM_DIST: f32 = 10.6;
const HWV_FOV_Y: f32 = 0.42;
const HWV_HOOPS: u32 = 12u;
const HWV_BEADS: u32 = 8u;

fn hwv_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn hwv_scale() -> f32 {
    return min(1.0, aspect() * 0.85);
}

fn hwv_drift(t: f32) -> vec3<f32> {
    let s = g.seed;
    let sc = hwv_scale();
    let half_h = HWV_CAM_DIST * tan(HWV_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 1.35 * sc, 0.0);
    let ry = max(half_h - 1.35 * sc, 0.0);
    let wx = hwv_walk(t * 0.074 / max(rx, 0.25) + s * 4.3) * 2.0 - 1.0;
    let wy = hwv_walk(t * 0.056 / max(ry, 0.25) + s * 2.5) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, 0.0);
}

fn hwv_hoop_frame(h: u32, t: f32) -> mat4x4<f32> {
    let fh = f32(h);
    let s = g.seed * TAU;
    return mesh_translate(hwv_drift(t))
        * mesh_rot_y(t * (0.24 + 0.06 * fh) + fh * 0.52 + s)
        * mesh_rot_x(t * (0.19 - 0.04 * fh) + fh * 0.78)
        * mesh_rot_z(t * (0.12 + 0.03 * fh));
}

fn hwv_hoop_radius(h: u32) -> f32 {
    return (0.42 + f32(h) * 0.125) * hwv_scale();
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, HWV_CAM_DIST), vec3<f32>(0.0), HWV_FOV_Y, 2.0, 26.0);
    cam.ambient = vec3<f32>(0.035, 0.035, 0.045);
    let a = t * 0.13 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.7 * sin(a), 0.75, 0.7 * cos(a) + 0.35));
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    if (draw == 0u) {
        if (inst >= HWV_HOOPS) {
            return mesh_instance_none();
        }
        let r = hwv_hoop_radius(inst);
        // halo_weave_ring has major_r = 0.46, so scale uniformly by r / 0.46.
        let s = r / 0.46;
        let m = hwv_hoop_frame(inst, t) * mesh_scale(vec3<f32>(s));
        let hue = f32(inst) / f32(HWV_HOOPS) + t * 0.025 + g.seed;
        let col = 0.44 + 0.36 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
        return mesh_material(mesh_instance_mat(m, col * 0.75), 0.26, 0.4, 0.65, col * 0.08);
    }

    if (inst >= HWV_HOOPS * HWV_BEADS) {
        return mesh_instance_none();
    }
    let h = inst / HWV_BEADS;
    let b = inst % HWV_BEADS;
    let r = hwv_hoop_radius(h);
    let tube_r = 0.022 * (r / 0.46);
    let bead_d = max(0.085 * hwv_scale(), tube_r * 3.0);
    let ang = f32(b) / f32(HWV_BEADS) * TAU + t * (1.1 + 0.18 * f32(h)) * select(-1.0, 1.0, (h & 1u) == 0u);
    let local = vec3<f32>(cos(ang) * r, sin(ang) * r, 0.0);
    let m = hwv_hoop_frame(h, t) * mesh_translate(local) * mesh_scale(vec3<f32>(bead_d));
    let hue = f32(h) / f32(HWV_HOOPS) + f32(b) * 0.06 + t * 0.04 + g.seed;
    let col = 0.52 + 0.38 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
    let chase = 0.35 + 0.65 * (0.5 + 0.5 * sin(t * 2.2 - f32(b) * 0.78 + f32(h) * 0.9));
    return mesh_material(mesh_instance_mat(m, col), 0.18, 0.2, 0.65, col * 0.35 * chase);
}
