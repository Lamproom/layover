// Poly Bit: a tumbling crystalline Bit morphing smoothly between its nested
// idle core, a glowing amber Yes octahedron and a spiky scarlet No stellation.
// After Tronbit by Jamie Zawinski.
//
// Tier M: draw 0 is 2 icosahedra (outer shell and inner core), draw 1 is 12
// octahedra (Yes facets), draw 2 is 20 cones (No spikes).

const PB_CAM_DIST: f32 = 10.6;
const PB_FOV_Y: f32 = 0.42;

fn pb_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn pb_scale() -> f32 {
    return min(1.0, aspect() * 0.84);
}

fn pb_drift(t: f32) -> vec3<f32> {
    let s = g.seed;
    let sc = pb_scale();
    let half_h = PB_CAM_DIST * tan(PB_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 1.25 * sc, 0.0);
    let ry = max(half_h - 1.25 * sc, 0.0);
    let wx = pb_walk(t * 0.072 / max(rx, 0.25) + s * 2.9) * 2.0 - 1.0;
    let wy = pb_walk(t * 0.056 / max(ry, 0.25) + s * 4.7) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, 0.0);
}

fn pb_fib_dir(i: u32, n: u32) -> vec3<f32> {
    let fi = f32(i) + 0.5;
    let y = 1.0 - 2.0 * fi / f32(n);
    let r = sqrt(max(1.0 - y * y, 0.0));
    let phi = 2.3999632 * fi;
    return vec3<f32>(cos(phi) * r, y, sin(phi) * r);
}

fn pb_state_weights(t: f32) -> vec3<f32> {
    // Cycle slowly: Idle -> Yes -> Idle -> No.
    let phase = fract(t / 28.0 + g.seed);
    let yes = smoothstep(0.18, 0.28, phase) * smoothstep(0.46, 0.36, phase);
    let no = smoothstep(0.68, 0.78, phase) * smoothstep(0.96, 0.86, phase);
    let idle = clamp(1.0 - yes - no, 0.0, 1.0);
    return vec3<f32>(idle, yes, no);
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, PB_CAM_DIST), vec3<f32>(0.0), PB_FOV_Y, 2.0, 26.0);
    cam.ambient = vec3<f32>(0.04, 0.04, 0.055);
    let a = t * 0.14 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.75 * sin(a), 0.7, 0.75 * cos(a) + 0.35));
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let sc = pb_scale();
    let w = pb_state_weights(t);
    let s = g.seed * TAU;
    let world_m = mesh_translate(pb_drift(t))
        * mesh_rot_y(t * 0.34 + s)
        * mesh_rot_x(t * 0.21 + 0.3 * sin(t * 0.13))
        * mesh_rot_z(t * 0.12)
        * mesh_scale(vec3<f32>(sc));

    let idle_col = vec3<f32>(0.24, 0.56, 0.88);
    let yes_col = vec3<f32>(0.92, 0.68, 0.18);
    let no_col = vec3<f32>(0.88, 0.20, 0.18);
    let core_col = idle_col * w.x + yes_col * w.y + no_col * w.z;

    if (draw == 0u) {
        if (inst >= 2u) {
            return mesh_instance_none();
        }
        let breathe = 1.0 + 0.08 * sin(t * 2.1);
        let size = select(0.68, 1.05, inst == 0u) * breathe * (0.45 + 0.55 * w.x);
        if (size <= 0.04) {
            return mesh_instance_none();
        }
        let rot = select(vec3<f32>(t * 0.5, -t * 0.7, 0.0), vec3<f32>(-t * 0.3, t * 0.4, 0.2), inst == 0u);
        let m = world_m * mesh_trs(vec3<f32>(0.0), rot, vec3<f32>(size));
        return mesh_material(mesh_instance_mat(m, core_col), 0.22, 0.55, 0.68, core_col * (0.08 + 0.12 * f32(inst)));
    }

    if (draw == 1u) {
        if (inst >= 12u || w.y <= 0.01) {
            return mesh_instance_none();
        }
        let d = pb_fib_dir(inst, 12u);
        let spread = mix(0.18, 0.66, w.y);
        let m = world_m * mesh_trs(d * spread, vec3<f32>(t * 0.6 + f32(inst), t * 0.4, 0.0), vec3<f32>(0.52 * w.y));
        return mesh_material(mesh_instance_mat(m, yes_col), 0.24, 0.45, 0.65, yes_col * 0.18 * w.y);
    }

    if (inst >= 20u || w.z <= 0.01) {
        return mesh_instance_none();
    }
    let d = pb_fib_dir(inst, 20u);
    let a = d * 0.15;
    let b = d * (0.4 + 0.85 * w.z);
    let m = world_m * mesh_from_to(a, b, 0.18 * w.z);
    return mesh_material(mesh_instance_mat(m, no_col), 0.22, 0.5, 0.62, no_col * 0.20 * w.z);
}
