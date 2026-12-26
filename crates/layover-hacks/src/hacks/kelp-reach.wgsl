// Kelp Reach: four undulating 3D tentacles lined with inner domes curling
// and reaching while their roots drift gently across the dark.
// After Skytentacles by Jamie Zawinski.
//
// Tier M: draw 0 is 96 spheres (64 tentacle segments + 32 inner domes),
// draw 1 is 4 curling tip cones.

const KR_CAM_DIST: f32 = 11.4;
const KR_FOV_Y: f32 = 0.44;
const KR_ARMS: u32 = 4u;
const KR_SEGS: u32 = 16u;

fn kr_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn kr_scale() -> f32 {
    return min(1.0, aspect() * 0.86);
}

fn kr_root(arm: u32, t: f32) -> vec3<f32> {
    let fa = f32(arm);
    let s = g.seed;
    let half_h = KR_CAM_DIST * tan(KR_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 0.9, 0.0);
    let ry = max(half_h - 0.9, 0.0);
    let wx = kr_walk(t * (0.068 + 0.011 * fa) / max(rx, 0.25) + s * 3.1 + fa * 0.41) * 2.0 - 1.0;
    let wy = kr_walk(t * (0.049 + 0.008 * fa) / max(ry, 0.25) + s * 5.7 + fa * 0.67) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, mix(-0.8, 0.6, fa / 3.0));
}

fn kr_seg_pos(arm: u32, u: f32, t: f32) -> vec3<f32> {
    let fa = f32(arm);
    let sc = kr_scale();
    let root = kr_root(arm, t);
    let base_ang = t * 0.17 + fa * 1.57 + g.seed * TAU;
    let reach = 2.05 * sc * u;
    let curl = sin(t * 0.65 + fa * 1.9 - u * 4.2) * (0.25 + 0.85 * u * u) * sc;
    let lift = cos(t * 0.51 + fa * 1.3 - u * 3.4) * (0.18 + 0.55 * u) * sc;
    return root + vec3<f32>(cos(base_ang) * reach - sin(base_ang) * curl, sin(base_ang) * reach + cos(base_ang) * curl, lift);
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, KR_CAM_DIST), vec3<f32>(0.0), KR_FOV_Y, 2.0, 26.0);
    cam.ambient = vec3<f32>(0.035, 0.045, 0.05);
    let a = t * 0.12 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.75 * sin(a), 0.72, 0.7 * cos(a) + 0.35));
    cam.fog_density = 0.001;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let sc = kr_scale();
    if (draw == 0u) {
        if (inst >= 96u) {
            return mesh_instance_none();
        }
        if (inst < KR_ARMS * KR_SEGS) {
            let arm = inst / KR_SEGS;
            let seg = inst % KR_SEGS;
            let u = f32(seg) / f32(KR_SEGS - 1u);
            let pos = kr_seg_pos(arm, u, t);
            let r = mix(0.24, 0.07, u) * sc;
            let hue = 0.34 + f32(arm) * 0.14 + u * 0.08 + t * 0.012 + g.seed;
            let col = 0.34 + 0.30 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
            let m = mesh_translate(pos) * mesh_scale(vec3<f32>(r * 2.0));
            return mesh_material(mesh_instance_mat(m, col), 0.42, 0.1, 0.58, col * 0.05);
        }
        // 32 inner sucker domes (8 per arm)
        let k = inst - KR_ARMS * KR_SEGS;
        let arm = k / 8u;
        let slot = k % 8u;
        let u = (f32(slot) + 1.0) / 9.5;
        let p0 = kr_seg_pos(arm, u, t);
        let r = mix(0.24, 0.07, u) * sc;
        let off = vec3<f32>(0.0, 0.0, r * 0.85);
        let m = mesh_translate(p0 + off) * mesh_scale(vec3<f32>(r * 0.72));
        return mesh_material(mesh_instance_mat(m, vec3<f32>(0.55, 0.44, 0.36)), 0.3, 0.05, 0.5, vec3<f32>(0.05, 0.03, 0.02));
    }

    if (inst >= KR_ARMS) {
        return mesh_instance_none();
    }
    let a = kr_seg_pos(inst, 0.94, t);
    let b = kr_seg_pos(inst, 1.08, t);
    let hue = 0.34 + f32(inst) * 0.14 + 0.1 + t * 0.012 + g.seed;
    let col = 0.38 + 0.30 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
    return mesh_material(mesh_instance_mat(mesh_from_to(a, b, 0.065 * sc), col), 0.36, 0.15, 0.6, col * 0.06);
}
