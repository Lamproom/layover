// Capsule Tower: a modernist twin-core capsule tower with modular pods
// sliding gently in and out and warm dim porthole windows rotating across
// the dark.
// After Nakagin by Jamie Zawinski.
//
// Tier M: draw 0 is 2 core shafts + 44 porthole cylinders, draw 1 is 44 pod cubes.

const CT_CAM_DIST: f32 = 12.2;
const CT_FOV_Y: f32 = 0.42;
const CT_PODS: u32 = 44u;

fn ct_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn ct_scale() -> f32 {
    return min(1.0, aspect() * 0.84);
}

fn ct_drift(t: f32) -> vec3<f32> {
    let s = g.seed;
    let sc = ct_scale();
    let half_h = CT_CAM_DIST * tan(CT_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 1.15 * sc, 0.0);
    let ry = max(half_h - 1.45 * sc, 0.0);
    let wx = ct_walk(t * 0.068 / max(rx, 0.25) + s * 3.9) * 2.0 - 1.0;
    let wy = ct_walk(t * 0.048 / max(ry, 0.25) + s * 6.5) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, 0.0);
}

fn ct_pod_pose(i: u32, t: f32) -> mat4x4<f32> {
    let shaft = i % 2u;
    let level = i / 4u;
    let side = (i / 2u) % 2u;
    let sx = select(-0.48, 0.48, shaft == 1u);
    // Stagger shaft 1 vertically by half a floor and face each shaft's pods outward
    // away from the twin shaft so pods never intersect or z-fight.
    let y = (f32(level) - 5.0 + select(0.0, 0.5, shaft == 1u)) * 0.29;
    let jitter = (f32(level % 3u) - 1.0) * 0.22;
    let base_ang = select(
        select(PI * 0.68, PI * 1.32, side == 1u),
        select(-PI * 0.32, PI * 0.32, side == 1u),
        shaft == 1u,
    );
    let ang = base_ang + jitter;
    let slide = 0.08 * sin(t * 0.34 + f32(i) * 1.17 + g.seed * TAU);
    let r = 0.43 + slide;
    return mesh_translate(vec3<f32>(sx, y, 0.0)) * mesh_rot_y(ang) * mesh_translate(vec3<f32>(r, 0.0, 0.0));
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, CT_CAM_DIST), vec3<f32>(0.0), CT_FOV_Y, 2.0, 28.0);
    cam.ambient = vec3<f32>(0.07, 0.078, 0.095);
    let a = t * 0.13 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.8 * sin(a), 0.72, 0.7 * cos(a) + 0.35));
    cam.fill_col = vec3<f32>(0.32, 0.36, 0.45);
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let sc = ct_scale();
    let world_m = mesh_translate(ct_drift(t))
        * mesh_rot_y(t * 0.22 + g.seed * TAU)
        * mesh_rot_x(0.24 + 0.18 * sin(t * 0.09))
        * mesh_rot_z(0.14 * cos(t * 0.07))
        * mesh_scale(vec3<f32>(sc));

    if (draw == 0u) {
        if (inst < 2u) {
            let x = select(-0.48, 0.48, inst == 1u);
            let m = world_m * mesh_translate(vec3<f32>(x, 0.0, 0.0)) * mesh_scale(vec3<f32>(0.42, 3.35, 0.42));
            return mesh_material(mesh_instance_mat(m, vec3<f32>(0.24, 0.27, 0.31)), 0.55, 0.25, 0.42, vec3<f32>(0.0));
        }
        let pod = inst - 2u;
        if (pod >= CT_PODS) {
            return mesh_instance_none();
        }
        let pm = world_m * ct_pod_pose(pod, t);
        let win_m = pm * mesh_from_to(vec3<f32>(0.20, 0.0, 0.0), vec3<f32>(0.23, 0.0, 0.0), 0.085);
        let lit = 0.25 + 0.75 * smoothstep(-0.2, 0.6, sin(t * 0.21 + f32(pod) * 2.13 + g.seed * TAU));
        let warm = vec3<f32>(0.92, 0.72, 0.42);
        return mesh_material(mesh_instance_mat(win_m, warm * lit), 0.25, 0.1, 0.35, warm * 0.42 * lit);
    }

    if (inst >= CT_PODS) {
        return mesh_instance_none();
    }
    let pm = world_m * ct_pod_pose(inst, t) * mesh_scale(vec3<f32>(0.40, 0.24, 0.28));
    let shade = 0.64 + 0.18 * hash11(f32(inst) * 3.17 + g.seed * 19.0);
    let col = vec3<f32>(shade * 0.94, shade * 0.96, shade * 1.02);
    return mesh_material(mesh_instance_mat(pm, col), 0.46, 0.12, 0.45, vec3<f32>(0.0));
}
