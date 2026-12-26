// Deep Pod: a pod of articulated sea creatures swimming smoothly along
// undulating 3D currents across dark water.
// After Atlantis by Mark J. Kilgard.
//
// Tier M: draw 0 is 72 spheres (6 creatures x 12 tapered body segments),
// draw 1 is 36 cones (6 creatures x 6 fins and tail flukes).

const DP_CAM_DIST: f32 = 12.0;
const DP_FOV_Y: f32 = 0.44;
const DP_CREATURES: u32 = 6u;
const DP_SEGS: u32 = 12u;

fn dp_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn dp_half_w() -> f32 {
    // Size horizontal wrap from the farthest swimming depth plus full whale length.
    let far_half_h = (DP_CAM_DIST + 2.7) * tan(DP_FOV_Y * 0.5);
    return far_half_h * aspect() + 2.8;
}

fn dp_unwrapped(cid: u32, t: f32) -> vec3<f32> {
    let fc = f32(cid);
    let s = g.seed;
    let h = hash22(vec2<f32>(fc * 4.7, s * 23.0));
    let half_h = DP_CAM_DIST * tan(DP_FOV_Y * 0.5);
    let speed = mix(0.65, 1.05, h.x);
    let dir = select(-1.0, 1.0, (cid & 1u) == 0u);
    let x = dir * (t * speed + (h.y + fc * 0.17) * dp_half_w() * 2.0);
    let y_base = mix(-half_h * 0.68, half_h * 0.68, dp_walk(t * 0.045 / max(half_h, 0.5) + h.x * 3.0 + fc * 0.37));
    let y = y_base + 0.25 * sin(t * 0.55 + fc * 1.9);
    let z = mix(-2.2, 1.2, h.y) + 0.45 * cos(t * 0.31 + fc * 2.3);
    return vec3<f32>(x, y, z);
}

fn dp_center(cid: u32, t: f32) -> vec3<f32> {
    let p = dp_unwrapped(cid, t);
    let hw = dp_half_w();
    let span = hw * 2.0;
    let x = fract((p.x + hw) / span) * span - hw;
    return vec3<f32>(x, p.y, p.z);
}

fn dp_basis(cid: u32, t: f32) -> mat3x3<f32> {
    // Finite difference along the unwrapped path so heading never reverses across wrap.
    let p0 = dp_unwrapped(cid, t - 0.12);
    let p1 = dp_unwrapped(cid, t + 0.12);
    let fwd = normalize(select(vec3<f32>(1.0, 0.0, 0.0), p1 - p0, length(p1 - p0) > 1e-4));
    let right = normalize(cross(fwd, vec3<f32>(0.0, 1.0, 0.0)));
    let up = cross(right, fwd);
    return mat3x3<f32>(fwd, up, right);
}

fn dp_body_color(cid: u32, u: f32) -> vec3<f32> {
    let kind = cid % 3u;
    if (kind == 0u) {
        return mix(vec3<f32>(0.32, 0.56, 0.80), vec3<f32>(0.18, 0.30, 0.50), u);
    }
    if (kind == 1u) {
        return mix(vec3<f32>(0.36, 0.68, 0.74), vec3<f32>(0.22, 0.40, 0.52), u);
    }
    return mix(vec3<f32>(0.42, 0.60, 0.54), vec3<f32>(0.24, 0.36, 0.40), u);
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, DP_CAM_DIST), vec3<f32>(0.0), DP_FOV_Y, 2.0, 28.0);
    cam.ambient = vec3<f32>(0.07, 0.09, 0.12);
    let a = t * 0.11 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.35 * sin(a), 0.92, 0.35 * cos(a) + 0.25));
    cam.fill_dir = normalize(vec3<f32>(0.0, -0.8, 0.4));
    cam.fill_col = vec3<f32>(0.14, 0.22, 0.30);
    cam.fog_density = 0.0015;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let sc = min(1.0, aspect() * 0.9);
    if (draw == 0u) {
        if (inst >= DP_CREATURES * DP_SEGS) {
            return mesh_instance_none();
        }
        let cid = inst / DP_SEGS;
        let seg = inst % DP_SEGS;
        let u = f32(seg) / f32(DP_SEGS - 1u);
        let fc = f32(cid);
        let is_whale = (cid % 3u) == 0u;
        let len = select(1.6, 2.35, is_whale) * sc;
        let c = dp_center(cid, t);
        let b = dp_basis(cid, t);
        let wag = sin(t * select(4.2, 2.8, is_whale) - u * 4.5 + fc * 1.3) * (0.04 + 0.19 * u * u) * sc;
        // Whale swims with vertical fluke beat, dolphin/shark with lateral/vertical wave.
        let wave_vec = select(b[2] * wag, b[1] * wag, is_whale);
        let pos = c - b[0] * ((u - 0.35) * len) + wave_vec;
        let girth = sin(clamp(u * 0.92 + 0.08, 0.0, 1.0) * PI);
        let r = select(0.19, 0.31, is_whale) * (0.28 + 0.82 * girth * (1.0 - 0.42 * u)) * sc;
        let bm = mat4x4<f32>(
            vec4<f32>(b[0], 0.0),
            vec4<f32>(b[1], 0.0),
            vec4<f32>(b[2], 0.0),
            vec4<f32>(pos, 1.0),
        );
        let m = bm * mesh_scale(vec3<f32>(r * 1.85, r * 1.25, r * 1.15));
        let col = dp_body_color(cid, u);
        return mesh_material(mesh_instance_mat(m, col), 0.34, 0.15, 0.55, col * 0.05);
    }
    if (inst >= DP_CREATURES * 6u) {
        return mesh_instance_none();
    }
    let cid = inst / 6u;
    let fin = inst % 6u;
    let fc = f32(cid);
    let is_whale = (cid % 3u) == 0u;
    let len = select(1.6, 2.35, is_whale) * sc;
    let c = dp_center(cid, t);
    let b = dp_basis(cid, t);
    let beat = sin(t * select(4.2, 2.8, is_whale) - 3.9 + fc * 1.3) * 0.18 * sc;
    let wave_vec = select(b[2] * beat, b[1] * beat, is_whale);
    var a = c;
    var tip = c;
    var r = 0.09 * sc;
    if (fin == 0u) {
        // Dorsal fin
        a = c + b[0] * (len * 0.05) + b[1] * (select(0.08, 0.12, is_whale) * sc);
        tip = a - b[0] * (0.22 * sc) + b[1] * (select(0.28, 0.36, is_whale) * sc);
        r = 0.08 * sc;
    } else if (fin == 1u || fin == 2u) {
        // Pectoral fins
        let sgn = select(-1.0, 1.0, fin == 1u);
        a = c + b[0] * (len * 0.16) + b[2] * (sgn * 0.10 * sc) - b[1] * (0.04 * sc);
        tip = a - b[0] * (0.24 * sc) + b[2] * (sgn * select(0.32, 0.48, is_whale) * sc) - b[1] * (0.14 * sc);
        r = 0.085 * sc;
    } else if (fin == 3u || fin == 4u) {
        // Tail flukes
        let sgn = select(-1.0, 1.0, fin == 3u);
        a = c - b[0] * (len * 0.62) + wave_vec;
        let spread = select(b[1] * (sgn * 0.28 * sc), b[2] * (sgn * 0.38 * sc), is_whale);
        tip = a - b[0] * (0.24 * sc) + spread;
        r = 0.085 * sc;
    } else {
        // Nose fairing cone
        a = c + b[0] * (len * 0.30);
        tip = a + b[0] * (0.34 * sc);
        r = select(0.11, 0.18, is_whale) * sc;
    }
    let col = dp_body_color(cid, 0.25) * 1.15;
    return mesh_material(mesh_instance_mat(mesh_from_to(a, tip, r), col), 0.32, 0.18, 0.55, col * 0.06);
}
