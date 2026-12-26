// Hinge Snake: 24 alternating colored triangular wedges chained face-to-face
// folding smoothly between five classic 3D shapes across the dark.
// After GLSnake by Jamie Wilkinson, Andrew Bennetts and Peter Aylett.
//
// Tier M: draw 0 is 24 instances of `mesh::wedge`.

const HS_CAM_DIST: f32 = 13.0;
const HS_FOV_Y: f32 = 0.42;
const HS_LEN: u32 = 24u;
const HS_MORPH_SECS: f32 = 14.0;

fn hs_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn hs_scale() -> f32 {
    return min(1.0, aspect() * 0.80);
}

fn hs_drift(t: f32) -> vec3<f32> {
    let s = g.seed;
    let sc = hs_scale();
    let half_h = HS_CAM_DIST * tan(HS_FOV_Y * 0.5);
    let margin = 1.65 * sc;
    let rx = max(half_h * aspect() - margin, 0.0);
    let ry = max(half_h - margin, 0.0);
    let wx = hs_walk(t * 0.068 / max(rx, 0.25) + s * 4.1) * 2.0 - 1.0;
    let wy = hs_walk(t * 0.052 / max(ry, 0.25) + s * 2.7) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, 0.0);
}

// Joint fold angle (in quarter-turns) for wedge `i` in preset shape `shape`.
fn hs_pose_angle(shape: u32, i: u32) -> f32 {
    if (shape == 0u) {
        // Ball / compact folded knot
        return select(1.0, -1.0, (i & 1u) == 0u) * 1.5;
    }
    if (shape == 1u) {
        // Cobra / upright zigzag
        if (i < 4u || i > 18u) { return 0.0; }
        return select(1.0, -1.0, (i % 3u) == 0u) * 1.25;
    }
    if (shape == 2u) {
        // Dog / stepped arch
        if (i == 3u || i == 7u || i == 11u || i == 15u || i == 19u) { return 2.0; }
        return select(0.5, -0.5, (i & 1u) == 0u);
    }
    if (shape == 3u) {
        // Ring / crown loop
        return 0.55 * select(1.0, -1.0, (i & 1u) == 0u) + 0.45;
    }
    // Helix / gentle ribbon spiral
    return 0.85 * sin(f32(i) * 0.65);
}

fn hs_joint_rot(s0: u32, s1: u32, blend: f32, k: u32) -> mat4x4<f32> {
    let ang = mix(hs_pose_angle(s0, k), hs_pose_angle(s1, k), blend) * PI * 0.5;
    // Equal at blend=0 and blend=1 so transitions across chapters are continuous.
    let arch = 0.45 + 0.55 * sin(blend * PI);
    return mesh_rot_y(ang) * mesh_rot_x(select(0.32, -0.32, (k & 1u) == 0u) * arch);
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, HS_CAM_DIST), vec3<f32>(0.0), HS_FOV_Y, 2.0, 28.0);
    cam.ambient = vec3<f32>(0.085, 0.085, 0.10);
    let a = t * 0.14 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.7 * sin(a), 0.78, 0.7 * cos(a) + 0.35));
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(_draw: u32, inst: u32, t: f32) -> MeshInstance {
    if (inst >= HS_LEN) {
        return mesh_instance_none();
    }
    let sc = hs_scale();
    let f_idx = t / HS_MORPH_SECS + g.seed * 5.0;
    let s0 = u32(floor(f_idx)) % 5u;
    let s1 = (s0 + 1u) % 5u;
    let blend = smoothstep(0.15, 0.85, fract(f_idx));

    // Walk all 24 wedges once to capture both this wedge's transform and the exact centroid.
    let wsize = 0.26 * sc;
    let step = vec3<f32>(0.0, 0.0, wsize * 0.48);
    var m = mesh_translate(vec3<f32>(0.0));
    var my_m = m;
    var centroid = vec3<f32>(0.0);
    for (var k = 0u; k < HS_LEN; k = k + 1u) {
        let twist = hs_joint_rot(s0, s1, blend, k);
        if (k > 0u) {
            m = m * mesh_translate(step) * twist * mesh_translate(step);
        } else {
            m = m * twist;
        }
        centroid = centroid + (m * vec4<f32>(0.0, 0.0, 0.0, 1.0)).xyz;
        if (k == inst) {
            my_m = m;
        }
    }
    centroid = centroid / f32(HS_LEN);

    let world_m = mesh_translate(hs_drift(t))
        * mesh_rot_y(t * 0.24 + g.seed * TAU)
        * mesh_rot_x(0.35 + 0.3 * sin(t * 0.11))
        * mesh_rot_z(0.18 * cos(t * 0.085))
        * mesh_translate(-centroid);

    let is_even = (inst & 1u) == 0u;
    let model = world_m * my_m * mesh_scale(vec3<f32>(wsize * select(0.94, 1.0, is_even), wsize, wsize));
    let hue = t * 0.015 + g.seed + select(0.55, 0.02, is_even);
    let col = select(
        0.58 + 0.24 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67))),
        0.42 + 0.36 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67))),
        is_even,
    );
    return mesh_material(mesh_instance_mat(model, col), 0.24, 0.18, 0.45, col * 0.04);
}
