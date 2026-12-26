// Torus Coil: an articulated segmented torus writhing along a knotted spine
// with a travelling peristaltic wave and poloidal roll across the dark.
// After Squirtorus by Jamie Zawinski.
//
// Tier M: draw 0 is 40 instanced tori threaded along a closed trefoil loop.

const TC_CAM_DIST: f32 = 11.4;
const TC_FOV_Y: f32 = 0.42;
const TC_RINGS: u32 = 40u;

fn tc_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn tc_scale() -> f32 {
    return min(1.0, aspect() * 0.85);
}

fn tc_drift(t: f32) -> vec3<f32> {
    let s = g.seed;
    let sc = tc_scale();
    let half_h = TC_CAM_DIST * tan(TC_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 1.35 * sc, 0.0);
    let ry = max(half_h - 1.35 * sc, 0.0);
    let wx = tc_walk(t * 0.071 / max(rx, 0.25) + s * 3.3) * 2.0 - 1.0;
    let wy = tc_walk(t * 0.055 / max(ry, 0.25) + s * 5.9) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, 0.0);
}

fn tc_spine(u: f32, t: f32) -> vec3<f32> {
    let a = u * TAU;
    let r = 0.88 + 0.30 * cos(3.0 * a + t * 0.55);
    let x = r * cos(2.0 * a + t * 0.16);
    let y = r * sin(2.0 * a + t * 0.16);
    let z = 0.42 * sin(3.0 * a + t * 0.55);
    return vec3<f32>(x, y, z);
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, TC_CAM_DIST), vec3<f32>(0.0), TC_FOV_Y, 2.0, 26.0);
    cam.ambient = vec3<f32>(0.04, 0.045, 0.055);
    let a = t * 0.13 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.7 * sin(a), 0.72, 0.7 * cos(a) + 0.35));
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(_draw: u32, inst: u32, t: f32) -> MeshInstance {
    if (inst >= TC_RINGS) {
        return mesh_instance_none();
    }
    let sc = tc_scale();
    let u = f32(inst) / f32(TC_RINGS);
    let p0 = tc_spine(u, t);
    let p1 = tc_spine(u + 0.01, t);
    let tangent = normalize(p1 - p0);
    let ref_v = select(vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(1.0, 0.0, 0.0), abs(tangent.y) > 0.9);
    let right = normalize(cross(ref_v, tangent));
    let up = cross(tangent, right);
    let basis = mat4x4<f32>(
        vec4<f32>(right, 0.0),
        vec4<f32>(up, 0.0),
        vec4<f32>(tangent, 0.0),
        vec4<f32>(p0, 1.0),
    );
    let wave = 0.5 + 0.5 * sin(u * TAU * 3.0 - t * 2.1);
    let s_ring = mix(0.55, 1.05, wave);
    let world_m = mesh_translate(tc_drift(t))
        * mesh_rot_y(t * 0.22 + g.seed * TAU)
        * mesh_rot_x(t * 0.15 + 0.35 * sin(t * 0.08))
        * mesh_scale(vec3<f32>(sc));
    let m = world_m * basis * mesh_rot_z(t * 0.9 + u * TAU) * mesh_scale(vec3<f32>(s_ring, s_ring, 0.55));
    let hue = u * 2.0 + t * 0.04 + g.seed;
    let col = 0.42 + 0.36 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
    return mesh_material(mesh_instance_mat(m, col), 0.24, 0.32, 0.62, col * (0.04 + 0.14 * wave));
}
