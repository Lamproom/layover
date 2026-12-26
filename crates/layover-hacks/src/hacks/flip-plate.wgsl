// Flip Plate: double-sided 3D picture slabs tumbling slowly in staggered
// depth lanes across the dark, crossfading one slab at a time. After
// FlipScreen3D by Ben Buxton and Jamie Zawinski.
//
// Tier M + Tier I: draw 0 is up to 3 `MeshSource::Cube` slabs shaded by
// `mesh_surface` across 6 picture slots.

const FP_CAM_DIST: f32 = 8.4;
const FP_FOV_Y: f32 = 0.48;
const FP_SLAB_ASPECT: f32 = 1.32;

fn fp_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn fp_slab_count() -> u32 {
    return u32(clamp(round(aspect() / 1.35), 1.0, 3.0));
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, FP_CAM_DIST), vec3<f32>(0.0), FP_FOV_Y, 1.5, 24.0);
    cam.ambient = vec3<f32>(0.06, 0.06, 0.07);
    let a = t * 0.16 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.6 * sin(a), 0.72, 0.85));
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(_draw: u32, inst: u32, t: f32) -> MeshInstance {
    let n = fp_slab_count();
    if (inst >= n) {
        return mesh_instance_none();
    }
    let fi = f32(inst);
    let fn_s = f32(n);
    let h = hash22(vec2<f32>(fi * 4.7, g.seed * 31.0));
    let half_h = FP_CAM_DIST * tan(FP_FOV_Y * 0.5);
    let half_w = half_h * aspect();
    let lane_w = (2.0 * half_w) / fn_s;
    let lane_x0 = -half_w + fi * lane_w;
    let slab_h = min(1.85, min(half_h * 1.15, lane_w * 0.92 / FP_SLAB_ASPECT));
    let slab_w = slab_h * FP_SLAB_ASPECT;
    let mx = min(slab_w * 0.42, lane_w * 0.30);
    let my = min(slab_h * 0.42, half_h * 0.38);
    let sx = max(lane_w - 2.0 * mx, 0.1);
    let sy = max(2.0 * half_h - 2.0 * my, 0.1);
    let wx = fp_walk(t * (0.28 + 0.04 * fi) / max(sx, 0.5) + h.x * 2.1 + fi * 0.7);
    let wy = fp_walk(t * (0.22 - 0.03 * fi) / max(sy, 0.5) + h.y * 3.7 + fi * 1.1);
    let cx = lane_x0 + mx + sx * wx;
    let cy = -half_h + my + sy * wy;
    let cz = (fi - (fn_s - 1.0) * 0.5) * 0.65 + 0.25 * sin(t * 0.21 + fi * 1.8);

    let dir = select(-1.0, 1.0, (inst & 1u) == 0u);
    let rot_m = mesh_rot_y(t * (0.27 + 0.04 * h.x) * dir + h.x * TAU)
        * mesh_rot_x(0.32 * sin(t * (0.23 + 0.05 * h.y) + fi * 1.9))
        * mesh_rot_z(0.14 * cos(t * 0.17 + fi * 2.3));
    let model = mesh_translate(vec3<f32>(cx, cy, cz))
        * rot_m
        * mesh_scale(vec3<f32>(slab_w, slab_h, 0.075));
    // Pack the slab's world +Z axis in color and bay metadata in emissive.
    let z_axis = normalize((rot_m * vec4<f32>(0.0, 0.0, 1.0, 0.0)).xyz);
    return mesh_material(mesh_instance_mat(model, z_axis), 0.30, 0.55, 0.35, vec3<f32>(fi, fn_s, 0.0));
}

fn fp_cover_uv(k: i32, uv: vec2<f32>) -> vec2<f32> {
    let a = max(pic_aspect(k), 0.2);
    let ratio = FP_SLAB_ASPECT / a;
    let scale = select(vec2<f32>(1.0, 1.0 / max(ratio, 0.2)), vec2<f32>(ratio, 1.0), ratio <= 1.0);
    return (uv - vec2<f32>(0.5)) * scale + vec2<f32>(0.5);
}

fn fp_pic_color(k: i32, uv: vec2<f32>) -> vec3<f32> {
    if (!pic_has(k)) {
        return vec3<f32>(0.03, 0.035, 0.045);
    }
    let fuv = fp_cover_uv(k, uv);
    return pic(k, fuv, 0.52) * pic_inside(k, fuv, 0.015);
}

fn mesh_surface(in: MeshVsOut, cam: MeshCamera, front_facing: bool) -> vec4<f32> {
    let n = normalize(in.world_normal);
    let z_axis = normalize(in.color_rough.rgb);
    let nz = dot(n, z_axis);
    if (abs(nz) <= 0.7) {
        var edge_in = in;
        edge_in.color_rough = vec4<f32>(0.24, 0.26, 0.30, 0.32);
        edge_in.emissive_metal = vec4<f32>(0.01, 0.01, 0.015, 0.65);
        return mesh_fragment(edge_in, cam, front_facing);
    }

    // Cube faces store uv.y = 1 at the bottom and 0 at the top; flip before pic().
    let uv = vec2<f32>(in.uv.x, 1.0 - in.uv.y);
    let newest = pic_newest();
    if (newest < 0) {
        return vec4<f32>(0.02, 0.025, 0.035, 1.0);
    }
    let bay = i32(in.emissive_metal.x + 0.5);
    let n_bays = max(i32(in.emissive_metal.y + 0.5), 1);
    let rem = ((newest - bay) % n_bays + n_bays) % n_bays;
    let k = newest - rem;
    let prev = k - n_bays;

    var col = vec3<f32>(0.0);
    if (nz > 0.7) {
        let cur = fp_pic_color(k, uv);
        if (pic_has(prev) && pics.fade > 0.0) {
            let mix_t = smoothstep(0.0, 1.0, pic_age(k, g.time) / pics.fade);
            col = mix(fp_pic_color(prev, uv), cur, mix_t);
        } else {
            col = cur;
        }
    } else {
        let back_k = select(k, k - 1, pic_has(k - 1));
        let back_prev = prev - 1;
        let back_cur = fp_pic_color(back_k, uv);
        if (pic_has(back_prev) && pics.fade > 0.0) {
            let mix_t = smoothstep(0.0, 1.0, pic_age(k, g.time) / pics.fade);
            col = mix(fp_pic_color(back_prev, uv), back_cur, mix_t);
        } else {
            col = back_cur;
        }
    }

    // Subtle matte frame edge and gentle directional shading so tumbling reads in 3D.
    let border = min(min(uv.x, 1.0 - uv.x) * FP_SLAB_ASPECT, min(uv.y, 1.0 - uv.y));
    let frame = smoothstep(0.018, 0.032, border);
    col = mix(vec3<f32>(0.10, 0.11, 0.13), col, frame);
    let lit = 0.50 + 0.42 * max(abs(dot(n, normalize(cam.light_dir))), 0.0);
    return vec4<f32>(col * lit, 1.0);
}
