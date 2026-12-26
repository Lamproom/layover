// Notched Spire: six counter-rotating toothed tiers of interlocking hex
// blocks meshing and parting as the spire tumbles and drifts across the dark.
// After Chompytower by Jamie Zawinski.
//
// Tier M: draw 0 is 36 hex prisms (6 tiers x 6 teeth), draw 1 is 12 tori
// (inner and outer core collars).

const NS_CAM_DIST: f32 = 11.4;
const NS_FOV_Y: f32 = 0.42;
const NS_TIERS: u32 = 6u;
const NS_TEETH: u32 = 6u;

fn ns_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn ns_scale() -> f32 {
    return min(1.0, aspect() * 0.84);
}

fn ns_drift(t: f32) -> vec3<f32> {
    let s = g.seed;
    let sc = ns_scale();
    let half_h = NS_CAM_DIST * tan(NS_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 1.15 * sc, 0.0);
    let ry = max(half_h - 1.45 * sc, 0.0);
    let wx = ns_walk(t * 0.068 / max(rx, 0.25) + s * 4.7) * 2.0 - 1.0;
    let wy = ns_walk(t * 0.052 / max(ry, 0.25) + s * 2.3) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, 0.0);
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, NS_CAM_DIST), vec3<f32>(0.0), NS_FOV_Y, 2.0, 26.0);
    cam.ambient = vec3<f32>(0.04, 0.042, 0.052);
    let a = t * 0.14 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.75 * sin(a), 0.72, 0.75 * cos(a) + 0.35));
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let sc = ns_scale();
    let world_m = mesh_translate(ns_drift(t))
        * mesh_rot_y(t * 0.22 + g.seed * TAU)
        * mesh_rot_x(0.45 + 0.28 * sin(t * 0.11))
        * mesh_rot_z(0.18 * cos(t * 0.08))
        * mesh_scale(vec3<f32>(sc));

    if (draw == 0u) {
        if (inst >= NS_TIERS * NS_TEETH) {
            return mesh_instance_none();
        }
        let tier = inst / NS_TEETH;
        let tooth = inst % NS_TEETH;
        let ft = f32(tier);
        let dir = select(1.0, -1.0, (tier & 1u) == 1u);
        let spin = t * 0.42 * dir + ft * 0.25;
        let ang = f32(tooth) / f32(NS_TEETH) * TAU + spin;
        let chomp = 0.16 * sin(t * 1.1 + ft * 0.9);
        let y = (ft - 2.5) * 0.46 + chomp * dir;
        let r = 0.56 + 0.12 * cos(t * 0.65 + ft);
        let pos = vec3<f32>(cos(ang) * r, y, sin(ang) * r);
        let m = world_m * mesh_translate(pos) * mesh_rot_y(-ang) * mesh_scale(vec3<f32>(0.42, 0.30, 0.36));
        let hue = ft / f32(NS_TIERS) + t * 0.018 + g.seed;
        let col = 0.42 + 0.34 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
        return mesh_material(mesh_instance_mat(m, col), 0.3, 0.45, 0.56, col * 0.05);
    }

    if (inst >= 12u) {
        return mesh_instance_none();
    }
    let tier = inst / 2u;
    let is_outer = (inst & 1u) != 0u;
    let ft = f32(tier);
    let y = (ft - 2.5) * 0.46;
    let s = select(1.05, 1.85, is_outer);
    let m = world_m * mesh_trs(vec3<f32>(0.0, y, 0.0), vec3<f32>(PI * 0.5, t * 0.2 * select(1.0, -1.0, is_outer), 0.0), vec3<f32>(s, s, 0.28));
    let col = select(vec3<f32>(0.36, 0.40, 0.46), vec3<f32>(0.54, 0.46, 0.36), is_outer);
    return mesh_material(mesh_instance_mat(m, col), 0.28, 0.72, 0.5, vec3<f32>(0.02));
}
