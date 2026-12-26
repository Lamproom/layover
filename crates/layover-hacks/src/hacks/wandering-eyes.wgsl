// Wandering Eyes: floating spheres shaded with detailed irises, pupils,
// sclera, corneal glint and smooth blinking eyelids, gliding and glancing
// across the dark.
// After Peepers by Jamie Zawinski.
//
// Tier M: draw 0 is 10 spheres shaded by `mesh_surface`.

const WE_CAM_DIST: f32 = 11.2;
const WE_FOV_Y: f32 = 0.44;
const WE_COUNT: u32 = 10u;

fn we_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn we_center(i: u32, t: f32) -> vec3<f32> {
    let fi = f32(i);
    let h = hash22(vec2<f32>(fi * 5.13, g.seed * 29.0));
    let half_h = WE_CAM_DIST * tan(WE_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 0.65, 0.0);
    let ry = max(half_h - 0.65, 0.0);
    let wx = we_walk(t * (0.072 + 0.011 * h.x) / max(rx, 0.25) + h.x * 2.7 + fi * 0.31) * 2.0 - 1.0;
    let wy = we_walk(t * (0.056 + 0.009 * h.y) / max(ry, 0.25) + h.y * 4.3 + fi * 0.53) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, mix(-1.4, 0.9, h.x));
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, WE_CAM_DIST), vec3<f32>(0.0), WE_FOV_Y, 2.0, 26.0);
    cam.ambient = vec3<f32>(0.05, 0.05, 0.06);
    let a = t * 0.14 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.65 * sin(a), 0.72, 0.8 + 0.2 * cos(a)));
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(_draw: u32, inst: u32, t: f32) -> MeshInstance {
    if (inst >= WE_COUNT) {
        return mesh_instance_none();
    }
    let fi = f32(inst);
    let h = hash22(vec2<f32>(fi * 2.31, g.seed * 17.0));
    let sc = min(1.0, aspect() * 0.85);
    let size = mix(0.62, 0.98, h.x) * sc;
    let c = we_center(inst, t);
    // Gentle glancing toward changing directions.
    let yaw = 0.45 * sin(t * (0.45 + 0.22 * h.x) + fi * 1.9);
    let pitch = 0.35 * cos(t * (0.38 + 0.19 * h.y) + fi * 2.7);
    let m = mesh_translate(c) * mesh_rot_y(yaw) * mesh_rot_x(pitch) * mesh_scale(vec3<f32>(size));
    let hue = h.y + g.seed;
    let iris = 0.38 + 0.32 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
    // Carry blink factor in emissive.x and eye id in emissive.y.
    let bp = fract(t * (0.14 + 0.05 * h.x) + h.y * 7.0);
    let blink = smoothstep(0.92, 0.96, bp) * smoothstep(1.0, 0.96, bp);
    return mesh_material(mesh_instance_mat(m, iris), 0.16, 0.0, 0.45, vec3<f32>(blink, fi, 0.0));
}

fn mesh_surface(in: MeshVsOut, cam: MeshCamera, _front_facing: bool) -> vec4<f32> {
    // Reconstruct local gaze coordinates from the sphere UV (north pole +Y, front +Z).
    let theta = in.uv.x * TAU;
    let phi = in.uv.y * PI;
    let sp = sin(phi);
    let local_n = vec3<f32>(sp * cos(theta), cos(phi), -sp * sin(theta));
    // Local front is +Z.
    let r = length(local_n.xy);
    let front = step(0.0, local_n.z);
    let iris_r = 0.42;
    let pupil_r = 0.19;
    let ang = atan2(local_n.y, local_n.x);
    let fiber = 0.72 + 0.28 * sin(ang * 24.0 + in.emissive_metal.y * 3.1) * sin(r * 22.0);
    let iris_col = in.color_rough.rgb * fiber;
    let sclera = vec3<f32>(0.76, 0.75, 0.72) * (0.75 + 0.25 * (1.0 - r));
    let limbal = smoothstep(iris_r + 0.04, iris_r - 0.01, r);
    var col = mix(sclera, iris_col, limbal * front);
    // Dark limbal ring
    let q = (r - iris_r) / 0.032;
    let ring = exp(-q * q) * front;
    col = mix(col, vec3<f32>(0.04, 0.05, 0.06), ring * 0.75);
    // Pupil
    let pupil = smoothstep(pupil_r + 0.02, pupil_r - 0.02, r) * front;
    col = mix(col, vec3<f32>(0.015), pupil);
    // Smooth blinking eyelid (fully shut cleanly with no horizontal seam slit).
    let blink = in.emissive_metal.x;
    let open_h = max(1.0 - blink * 1.18, 0.0);
    let lid = smoothstep(0.03, -0.02, abs(local_n.y) - open_h) * (1.0 - smoothstep(0.78, 0.90, blink));
    col = mix(vec3<f32>(0.09, 0.08, 0.11), col, lid);

    var lit_in = in;
    lit_in.color_rough = vec4<f32>(col, in.color_rough.w);
    lit_in.emissive_metal = vec4<f32>(col * 0.04, 0.0);
    return mesh_fragment(lit_in, cam, true);
}
