// Crown Spore: four sculptural spiky corona-virion spheres drifting and
// tumbling through deep microscopic fog across the dark.
// After Covid19 by Jamie Zawinski.
//
// Tier M: draw 0 is 4 virion core spheres, draw 1 is 120 stalks (30 per spore),
// draw 2 is 120 crown tip spheres.

const CSP_CAM_DIST: f32 = 11.4;
const CSP_FOV_Y: f32 = 0.44;
const CSP_SPORES: u32 = 4u;
const CSP_SPIKES: u32 = 30u;

fn csp_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn csp_scale() -> f32 {
    return min(1.0, aspect() * 0.85);
}

fn csp_dir(i: u32) -> vec3<f32> {
    let fi = f32(i) + 0.5;
    let y = 1.0 - 2.0 * fi / f32(CSP_SPIKES);
    let r = sqrt(max(1.0 - y * y, 0.0));
    let phi = 2.3999632 * fi;
    return vec3<f32>(cos(phi) * r, y, sin(phi) * r);
}

fn csp_frame(s_id: u32, t: f32) -> mat4x4<f32> {
    let fs = f32(s_id);
    let h = hash22(vec2<f32>(fs * 3.71, g.seed * 31.0));
    let sc = csp_scale();
    let half_h = CSP_CAM_DIST * tan(CSP_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 0.9 * sc, 0.0);
    let ry = max(half_h - 0.9 * sc, 0.0);
    let wx = csp_walk(t * (0.068 + 0.01 * h.x) / max(rx, 0.25) + h.x * 2.9 + fs * 0.29) * 2.0 - 1.0;
    let wy = csp_walk(t * (0.052 + 0.008 * h.y) / max(ry, 0.25) + h.y * 4.7 + fs * 0.53) * 2.0 - 1.0;
    let pos = vec3<f32>(rx * wx, ry * wy, mix(-1.2, 0.8, h.x));
    let size = mix(0.68, 0.98, h.y) * sc;
    return mesh_translate(pos)
        * mesh_rot_y(t * (0.24 + 0.08 * h.x) + fs * 1.4)
        * mesh_rot_x(t * (0.18 + 0.06 * h.y) + fs * 0.9)
        * mesh_scale(vec3<f32>(size));
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, CSP_CAM_DIST), vec3<f32>(0.0), CSP_FOV_Y, 2.0, 26.0);
    cam.ambient = vec3<f32>(0.04, 0.04, 0.05);
    let a = t * 0.13 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.7 * sin(a), 0.72, 0.7 * cos(a) + 0.35));
    cam.fog_density = 0.0015;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    if (draw == 0u) {
        if (inst >= CSP_SPORES) {
            return mesh_instance_none();
        }
        let hue = f32(inst) * 0.19 + t * 0.015 + g.seed;
        let col = 0.34 + 0.24 * cos(TAU * (hue + vec3<f32>(0.0, 0.25, 0.55)));
        return mesh_material(mesh_instance_mat(csp_frame(inst, t), col), 0.58, 0.05, 0.62, col * 0.04);
    }
    if (inst >= CSP_SPORES * CSP_SPIKES) {
        return mesh_instance_none();
    }
    let s_id = inst / CSP_SPIKES;
    let sp = inst % CSP_SPIKES;
    let d = csp_dir(sp);
    let fm = csp_frame(s_id, t);
    let flex = 0.04 * sin(t * 1.4 + f32(sp) * 1.3 + f32(s_id));
    let tip_pos = d * (0.76 + flex);
    let hue = f32(s_id) * 0.19 + 0.45 + t * 0.015 + g.seed;
    let tip_col = 0.52 + 0.30 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
    if (draw == 1u) {
        let m = fm * mesh_from_to(d * 0.46, tip_pos, 0.032);
        return mesh_material(mesh_instance_mat(m, tip_col * 0.72), 0.48, 0.08, 0.55, tip_col * 0.03);
    }
    let m = fm * mesh_translate(tip_pos) * mesh_scale(vec3<f32>(0.15, 0.15, 0.15));
    return mesh_material(mesh_instance_mat(m, tip_col), 0.38, 0.08, 0.68, tip_col * 0.08);
}
