// Bounded Orbs: a tumbling wireframe cage with colored spheres bouncing
// elastically inside its walls across the dark.
// After Boxed by Sander van Grieken.
//
// Tier M: draw 0 is 12 cage edge cylinders, draw 1 is 32 spheres (8 corners
// plus 24 bouncing orbs).

const BO_CAM_DIST: f32 = 10.8;
const BO_FOV_Y: f32 = 0.42;
const BO_HALF: f32 = 1.05;
const BO_ORB_R: f32 = 0.14;

fn bo_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn bo_tri(x: f32) -> f32 {
    return 1.0 - abs(fract(x * 0.5) * 2.0 - 1.0) * 2.0;
}

fn bo_scale() -> f32 {
    return min(1.0, aspect() * 0.85);
}

fn bo_drift(t: f32) -> vec3<f32> {
    let s = g.seed;
    let sc = bo_scale();
    let half_h = BO_CAM_DIST * tan(BO_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 1.35 * sc, 0.0);
    let ry = max(half_h - 1.35 * sc, 0.0);
    let wx = bo_walk(t * 0.073 / max(rx, 0.25) + s * 4.3) * 2.0 - 1.0;
    let wy = bo_walk(t * 0.059 / max(ry, 0.25) + s * 1.9) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, 0.0);
}

fn bo_corner(i: u32) -> vec3<f32> {
    return vec3<f32>(
        select(-1.0, 1.0, (i & 1u) != 0u),
        select(-1.0, 1.0, (i & 2u) != 0u),
        select(-1.0, 1.0, (i & 4u) != 0u),
    ) * BO_HALF;
}

fn bo_edge(i: u32) -> vec2<u32> {
    switch (i) {
        case 0u: { return vec2<u32>(0u, 1u); }
        case 1u: { return vec2<u32>(2u, 3u); }
        case 2u: { return vec2<u32>(4u, 5u); }
        case 3u: { return vec2<u32>(6u, 7u); }
        case 4u: { return vec2<u32>(0u, 2u); }
        case 5u: { return vec2<u32>(1u, 3u); }
        case 6u: { return vec2<u32>(4u, 6u); }
        case 7u: { return vec2<u32>(5u, 7u); }
        case 8u: { return vec2<u32>(0u, 4u); }
        case 9u: { return vec2<u32>(1u, 5u); }
        case 10u: { return vec2<u32>(2u, 6u); }
        default: { return vec2<u32>(3u, 7u); }
    }
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, BO_CAM_DIST), vec3<f32>(0.0), BO_FOV_Y, 2.0, 26.0);
    cam.ambient = vec3<f32>(0.04, 0.045, 0.055);
    let a = t * 0.12 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.75 * cos(a), 0.78, 0.75 * sin(a) + 0.3));
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let sc = bo_scale();
    let s = g.seed * TAU;
    let world_m = mesh_translate(bo_drift(t))
        * mesh_rot_y(t * 0.21 + s)
        * mesh_rot_x(t * 0.14 + 0.35 * sin(t * 0.08))
        * mesh_rot_z(0.22 * sin(t * 0.095))
        * mesh_scale(vec3<f32>(sc));

    if (draw == 0u) {
        if (inst >= 12u) {
            return mesh_instance_none();
        }
        let e = bo_edge(inst);
        let m = world_m * mesh_from_to(bo_corner(e.x), bo_corner(e.y), 0.032);
        return mesh_material(mesh_instance_mat(m, vec3<f32>(0.38, 0.42, 0.5)), 0.32, 0.65, 0.5, vec3<f32>(0.02));
    }
    if (inst < 8u) {
        let m = world_m * mesh_translate(bo_corner(inst)) * mesh_scale(vec3<f32>(0.095));
        return mesh_material(mesh_instance_mat(m, vec3<f32>(0.45, 0.48, 0.55)), 0.28, 0.7, 0.5, vec3<f32>(0.03));
    }
    let orb = inst - 8u;
    if (orb >= 24u) {
        return mesh_instance_none();
    }
    let fo = f32(orb);
    let h1 = hash22(vec2<f32>(fo * 3.17, g.seed * 41.0));
    let h2 = hash22(vec2<f32>(fo * 7.31 + 2.0, g.seed * 19.0));
    let rad = BO_ORB_R * mix(0.75, 1.25, h2.y);
    let lim = BO_HALF - rad - 0.04;
    let vel = vec3<f32>(
        mix(0.45, 0.85, h1.x),
        mix(0.42, 0.88, h1.y),
        mix(0.39, 0.82, h2.x),
    );
    let ph = vec3<f32>(h1.x * 5.7, h1.y * 8.3, h2.x * 6.9);
    let pos = vec3<f32>(
        bo_tri(t * vel.x + ph.x) * lim,
        bo_tri(t * vel.y + ph.y) * lim,
        bo_tri(t * vel.z + ph.z) * lim,
    );
    let hue = fo / 24.0 + t * 0.02 + g.seed;
    let col = 0.45 + 0.36 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
    let m = world_m * mesh_translate(pos) * mesh_scale(vec3<f32>(rad * 2.0));
    return mesh_material(mesh_instance_mat(m, col), 0.18, 0.35, 0.6, col * 0.08);
}
