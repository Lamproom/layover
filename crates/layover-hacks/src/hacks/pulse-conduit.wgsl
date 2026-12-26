// Pulse Conduit: four braided curving 3D spline conduits with luminous
// energy pulses racing along them through the dark.
// After Energystream by Eugene Sandulenko and Konrad "Yoghurt" Zagorowicz.
//
// Tier M: draw 0 is 120 cylinders (4 conduits x 30 segments), draw 1 is 48
// glowing pulse spheres riding along the conduits.

const PC_STRANDS: u32 = 4u;
const PC_SEGS: u32 = 30u;
const PC_PULSES: u32 = 48u;

fn pc_curve(strand: u32, u: f32, t: f32) -> vec3<f32> {
    let fs = f32(strand);
    let s = g.seed * TAU;
    let span_x = max(aspect() * 2.8, 3.8);
    let x = (u - 0.5) * span_x;
    let twist = u * TAU * 1.45 + fs * TAU / f32(PC_STRANDS) + t * 0.45 + s;
    let r = 0.34 + 0.26 * sin(u * PI * 2.0 + t * 0.31 + fs * 1.1);
    let spine_y = 0.72 * sin(u * PI * 1.8 - t * 0.24 + s * 0.7) + 0.28 * sin(t * 0.17 + s);
    let spine_z = 0.52 * cos(u * PI * 1.4 + t * 0.19 - s * 0.4);
    return vec3<f32>(x, spine_y + sin(twist) * r, spine_z + cos(twist) * r);
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    let eye = vec3<f32>(0.45 * sin(t * 0.08), 0.38 * cos(t * 0.07), 6.2);
    var cam = mesh_camera_persp(eye, vec3<f32>(0.0), 0.56, 1.0, 22.0);
    cam.ambient = vec3<f32>(0.035, 0.04, 0.05);
    let a = t * 0.13 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.7 * sin(a), 0.72, 0.7 * cos(a) + 0.35));
    cam.fog_density = 0.004;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    if (draw == 0u) {
        if (inst >= PC_STRANDS * PC_SEGS) {
            return mesh_instance_none();
        }
        let strand = inst / PC_SEGS;
        let seg = inst % PC_SEGS;
        let u0 = f32(seg) / f32(PC_SEGS);
        let u1 = f32(seg + 1u) / f32(PC_SEGS);
        let p0 = pc_curve(strand, u0, t);
        let p1 = pc_curve(strand, u1, t);
        let env = smoothstep(0.0, 0.14, u0) * smoothstep(1.0, 0.86, u1);
        let wave = pow(0.5 + 0.5 * sin(u0 * 18.0 - t * 2.4 + f32(strand) * 1.57), 5.0);
        let r = (0.045 + 0.028 * wave) * env;
        let hue = f32(strand) * 0.23 + u0 * 0.18 + t * 0.015 + g.seed;
        let col = 0.38 + 0.38 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
        let emis = col * (0.04 + 0.30 * wave) * env;
        return mesh_material(mesh_instance_mat(mesh_from_to(p0, p1, r), col * env), 0.26, 0.4, 0.6, emis);
    }

    if (inst >= PC_PULSES) {
        return mesh_instance_none();
    }
    let strand = inst % PC_STRANDS;
    let slot = f32(inst / PC_STRANDS);
    let u = fract(slot / 12.0 + t * (0.14 + 0.02 * f32(strand)) + g.seed * 0.73);
    let env = smoothstep(0.0, 0.12, u) * smoothstep(1.0, 0.88, u);
    let pos = pc_curve(strand, u, t);
    let r = (0.09 + 0.05 * sin(t * 1.8 + slot)) * env;
    let hue = f32(strand) * 0.23 + u * 0.2 + t * 0.02 + g.seed;
    let col = 0.55 + 0.35 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
    let m = mesh_translate(pos) * mesh_scale(vec3<f32>(r * 2.0));
    return mesh_material(mesh_instance_mat(m, col * env), 0.15, 0.1, 0.7, col * 0.34 * env);
}
