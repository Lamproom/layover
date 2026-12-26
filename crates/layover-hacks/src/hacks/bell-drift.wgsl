// Bell Drift: three bioluminescent articulated jellyfish pulsing gently and
// drifting on slow ocean currents through the dark.
// After Hydrostat by Justin Windle and Jamie Zawinski.
//
// Tier M: draw 0 is 36 spheres (bells and inner organs), draw 1 is 18 tori
// (bell ribs and oral collars), draw 2 is 48 cylinders (trailing tentacles).

const BD_CAM_DIST: f32 = 11.4;
const BD_FOV_Y: f32 = 0.44;
const BD_JELLIES: u32 = 3u;

fn bd_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn bd_scale() -> f32 {
    return min(1.0, aspect() * 0.85);
}

fn bd_center(j: u32, t: f32) -> vec3<f32> {
    let fj = f32(j);
    let s = g.seed;
    let sc = bd_scale();
    let half_h = BD_CAM_DIST * tan(BD_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 1.05 * sc, 0.0);
    let ry = max(half_h - 1.15 * sc, 0.0);
    let wx = bd_walk(t * (0.068 + 0.009 * fj) / max(rx, 0.25) + s * 3.1 + fj * 0.37) * 2.0 - 1.0;
    let wy = bd_walk(t * (0.052 + 0.007 * fj) / max(ry, 0.25) + s * 5.3 + fj * 0.61) * 2.0 - 1.0;
    let pulse = 0.14 * sin(t * 1.15 + fj * 2.1);
    return vec3<f32>(rx * wx, ry * wy + pulse * sc, mix(-0.8, 0.7, fj / 2.0));
}

fn bd_color(j: u32, t: f32) -> vec3<f32> {
    let hue = 0.52 + f32(j) * 0.22 + t * 0.015 + g.seed;
    return 0.42 + 0.36 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, BD_CAM_DIST), vec3<f32>(0.0), BD_FOV_Y, 2.0, 26.0);
    cam.ambient = vec3<f32>(0.03, 0.04, 0.055);
    let a = t * 0.12 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.45 * sin(a), 0.85, 0.45 * cos(a) + 0.35));
    cam.fog_density = 0.001;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let sc = bd_scale();
    if (draw == 0u) {
        if (inst >= 36u) {
            return mesh_instance_none();
        }
        let j = inst / 12u;
        let sub = inst % 12u;
        let fj = f32(j);
        let beat = sin(t * 1.15 + fj * 2.1);
        let c = bd_center(j, t);
        let j_m = mesh_translate(c)
            * mesh_rot_z(0.28 * sin(t * 0.31 + fj * 1.7))
            * mesh_rot_x(0.24 * cos(t * 0.27 + fj))
            * mesh_scale(vec3<f32>(sc));
        let col = bd_color(j, t);
        if (sub == 0u) {
            // Main bell cap
            let m = j_m * mesh_translate(vec3<f32>(0.0, 0.18, 0.0)) * mesh_scale(vec3<f32>(0.92 + 0.14 * beat, 0.56 - 0.08 * beat, 0.92 + 0.14 * beat));
            return mesh_material(mesh_instance_mat(m, col * 0.72), 0.26, 0.15, 0.75, col * 0.14);
        }
        if (sub == 1u) {
            // Inner glowing core
            let m = j_m * mesh_translate(vec3<f32>(0.0, 0.10, 0.0)) * mesh_scale(vec3<f32>(0.40, 0.28, 0.40));
            return mesh_material(mesh_instance_mat(m, col * 1.1), 0.2, 0.1, 0.6, col * 0.34);
        }
        // Bell rim beads (10 per jelly)
        let ang = f32(sub - 2u) / 10.0 * TAU + t * 0.2;
        let rr = 0.42 + 0.06 * beat;
        let pos = vec3<f32>(cos(ang) * rr, -0.02, sin(ang) * rr);
        let m = j_m * mesh_translate(pos) * mesh_scale(vec3<f32>(0.11));
        return mesh_material(mesh_instance_mat(m, col), 0.2, 0.1, 0.7, col * 0.28);
    }

    if (draw == 1u) {
        if (inst >= 18u) {
            return mesh_instance_none();
        }
        let j = inst / 6u;
        let ring = inst % 6u;
        let fr = f32(ring);
        let beat = sin(t * 1.15 + f32(j) * 2.1 - fr * 0.35);
        let c = bd_center(j, t);
        let j_m = mesh_translate(c)
            * mesh_rot_z(0.28 * sin(t * 0.31 + f32(j) * 1.7))
            * mesh_rot_x(0.24 * cos(t * 0.27 + f32(j)))
            * mesh_scale(vec3<f32>(sc));
        let y = mix(-0.08, 0.34, fr / 5.0);
        let r = mix(1.06, 0.56, fr / 5.0) * (1.0 + 0.14 * beat);
        let col = bd_color(j, t);
        let m = j_m * mesh_trs(vec3<f32>(0.0, y, 0.0), vec3<f32>(PI * 0.5, 0.0, 0.0), vec3<f32>(r, r, 0.42));
        return mesh_material(mesh_instance_mat(m, col), 0.24, 0.15, 0.75, col * 0.16);
    }

    if (inst >= 48u) {
        return mesh_instance_none();
    }
    let j = inst / 16u;
    let sub = inst % 16u;
    let tent = sub / 2u;
    let seg = sub % 2u;
    let fj = f32(j);
    let ang = f32(tent) / 8.0 * TAU + fj * 0.5;
    let beat = sin(t * 1.15 + fj * 2.1);
    let c = bd_center(j, t);
    let r_top = 0.28 + 0.05 * beat;
    let sway1 = 0.18 * sin(t * 1.3 + f32(tent) * 0.9 + fj);
    let sway2 = 0.34 * sin(t * 1.1 + f32(tent) * 1.1 + fj - 1.2);
    let top = vec3<f32>(cos(ang) * r_top, -0.05, sin(ang) * r_top);
    let mid = vec3<f32>(cos(ang) * (r_top + 0.06) + sway1, -0.62, sin(ang) * (r_top + 0.06) + sway1 * 0.6);
    let tip = vec3<f32>(cos(ang) * (r_top * 0.75) + sway2, -1.25, sin(ang) * (r_top * 0.75) + sway2 * 0.6);
    let a = select(mid, top, seg == 0u);
    let b = select(tip, mid, seg == 0u);
    let col = bd_color(j, t) * mix(1.0, 0.65, f32(seg));
    let m = mesh_translate(c) * mesh_scale(vec3<f32>(sc)) * mesh_from_to(a, b, select(0.018, 0.032, seg == 0u));
    return mesh_material(mesh_instance_mat(m, col), 0.3, 0.1, 0.7, col * 0.22);
}
