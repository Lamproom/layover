// Block Tunnel: an endless flight down a gently winding, rolling cylindrical
// tunnel lined with beveled glowing blocks fading out of distance fog.
// After Blocktube by Lars Damerow.
//
// Tier M: draw 0 is 160 instanced cubes (20 rings x 8 blocks per ring).

const BT_RINGS: u32 = 20u;
const BT_SIDES: u32 = 8u;
const BT_SPACING: f32 = 0.92;
const BT_RADIUS: f32 = 1.65;

fn bt_bend(z: f32, t: f32) -> vec2<f32> {
    let s = g.seed * TAU;
    return vec2<f32>(
        0.55 * sin(z * 0.16 + t * 0.25 + s),
        0.42 * cos(z * 0.14 - t * 0.21 + s * 1.3),
    );
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    let eye = vec3<f32>(bt_bend(0.0, t) * 0.35, 0.6);
    let look = vec3<f32>(bt_bend(-4.5, t) * 0.75, -5.0);
    var cam = mesh_camera_persp(eye, look, 0.62, 0.4, 24.0);
    cam.ambient = vec3<f32>(0.03, 0.035, 0.045);
    let a = t * 0.17 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(sin(a) * 0.6, cos(a) * 0.6, 0.8));
    cam.fog_density = 0.020;
    return cam;
}

fn mesh_instance(_draw: u32, inst: u32, t: f32) -> MeshInstance {
    if (inst >= BT_RINGS * BT_SIDES) {
        return mesh_instance_none();
    }
    let ring = inst / BT_SIDES;
    let side = inst % BT_SIDES;
    let span = f32(BT_RINGS) * BT_SPACING;
    let raw = f32(ring) * BT_SPACING + t * 1.15 + g.seed * span;
    let z = -span + fract(raw / span) * span + 0.6;
    let wave_id = floor(raw / span);
    let rnd = hash21(vec2<f32>(f32(side) * 2.13, f32(ring) * 1.7 + wave_id * 5.3 + g.seed * 31.0));

    let twist = t * 0.28 + z * 0.12;
    let ang = f32(side) / f32(BT_SIDES) * TAU + twist;
    let r = BT_RADIUS + 0.18 * sin(t * 0.55 + f32(side) * 1.4 + z * 0.35);
    let center = bt_bend(z, t);
    let pos = vec3<f32>(center.x + cos(ang) * r, center.y + sin(ang) * r, z);
    let fade = smoothstep(-span, -span + 5.0, z) * smoothstep(0.4, -2.4, z);
    if (fade <= 0.01) {
        return mesh_instance_none();
    }

    let size = vec3<f32>(0.28 + 0.16 * rnd, 0.56, 0.72 * BT_SPACING) * fade;
    let m = mesh_translate(pos) * mesh_rot_z(ang) * mesh_scale(size);
    let hue = f32(side) / f32(BT_SIDES) + z * 0.04 + t * 0.025 + g.seed;
    let col = 0.44 + 0.34 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67)));
    return mesh_material(mesh_instance_mat(m, col * fade), 0.28, 0.35, 0.55, col * 0.08 * fade);
}
