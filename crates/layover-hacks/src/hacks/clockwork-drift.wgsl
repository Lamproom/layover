// Clockwork Drift: two parallel counter-scrolling ribbons of meshing involute
// spur gears gliding across a tilted dark watchmaker's plane under light fog.
// After Pinion by Jamie Zawinski.
//
// Tier M: draws 0..2 are Involute spur gears (10, 16, 24 teeth), draw 3 is
// 48 axle cylinders. Each four-gear unit (24-10-16-10) meshes tooth-to-tooth
// in one plane with exact periodic spacing (60 modules per unit, 6 units per
// strip across 2 strips).

const CD_CAM_DIST: f32 = 12.0;
const CD_FOV_Y: f32 = 0.46;
const CD_MOD: f32 = 0.088;
const CD_UNITS: u32 = 6u;
const CD_UNIT_LEN: f32 = 60.0 * CD_MOD;
const CD_SPAN: f32 = f32(CD_UNITS) * CD_UNIT_LEN;

fn cd_plane(t: f32) -> mat4x4<f32> {
    return mesh_rot_x(-0.52 + 0.14 * sin(t * 0.08))
        * mesh_rot_y(0.18 * sin(t * 0.06))
        * mesh_rot_z(0.14 * cos(t * 0.05) + 0.12);
}

// Wrapped x coordinate along a strip of exact length CD_SPAN, plus global unit id.
fn cd_strip_x(strip: u32, unit: u32, local_x: f32, t: f32) -> vec2<f32> {
    let dir = select(1.0, -1.0, strip == 1u);
    let scroll = t * 0.42 * dir + g.seed * CD_SPAN + f32(strip) * (CD_UNIT_LEN * 0.5);
    let raw = f32(unit) * CD_UNIT_LEN + local_x - scroll;
    let k = floor(raw / CD_SPAN + 0.5);
    let wrapped = raw - k * CD_SPAN;
    let world_unit = f32(unit) - k * f32(CD_UNITS);
    return vec2<f32>(wrapped, world_unit);
}

fn cd_strip_y(strip: u32) -> f32 {
    return select(-1.55, 1.55, strip == 1u);
}

fn cd_color(strip: u32, slot: u32, world_unit: f32, edge: f32, t: f32) -> vec3<f32> {
    let hue = world_unit * 0.11 + f32(slot) * 0.09 + f32(strip) * 0.37 + t * 0.015 + g.seed;
    return (0.48 + 0.28 * cos(TAU * (hue + vec3<f32>(0.0, 0.14, 0.34)))) * edge;
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    let eye = vec3<f32>(0.5 * sin(t * 0.09), 0.4 * cos(t * 0.07), CD_CAM_DIST);
    var cam = mesh_camera_persp(eye, vec3<f32>(0.0), CD_FOV_Y, 2.0, 32.0);
    cam.ambient = vec3<f32>(0.045, 0.05, 0.06);
    let a = t * 0.12 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.8 * sin(a), 0.72, 0.65 * cos(a) + 0.35));
    cam.fog_density = 0.0015;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let plane = cd_plane(t);
    // Common angular rate in teeth-per-second so every adjacent pair rolls without slip.
    let tooth_spin = t * 6.4;

    if (draw == 0u) {
        // 10-tooth pinions: 2 per unit (at +17 and +43 modules) x 6 units x 2 strips = 24.
        if (inst >= 24u) {
            return mesh_instance_none();
        }
        let strip = inst / 12u;
        let rem = inst % 12u;
        let unit = rem / 2u;
        let which = rem % 2u;
        let local_x = select(17.0, 43.0, which == 1u) * CD_MOD;
        let sx = cd_strip_x(strip, unit, local_x, t);
        let edge = smoothstep(CD_SPAN * 0.5, CD_SPAN * 0.38, abs(sx.x));
        if (edge <= 0.01) {
            return mesh_instance_none();
        }
        let dir = select(1.0, -1.0, strip == 1u);
        let ang = PI / 10.0 - dir * tooth_spin / 10.0;
        let pos = vec3<f32>(sx.x, cd_strip_y(strip), 0.0);
        let m = plane * mesh_translate(pos) * mesh_rot_z(ang) * mesh_scale(vec3<f32>(CD_MOD));
        let col = cd_color(strip, select(1u, 3u, which == 1u), sx.y, edge, t);
        return mesh_material(mesh_instance_mat(m, col), 0.28, 0.72, 0.52, col * 0.04);
    }

    if (draw == 1u) {
        // 16-tooth spur gears: 1 per unit (at +30 modules) x 6 units x 2 strips = 12.
        if (inst >= 12u) {
            return mesh_instance_none();
        }
        let strip = inst / 6u;
        let unit = inst % 6u;
        let local_x = 30.0 * CD_MOD;
        let sx = cd_strip_x(strip, unit, local_x, t);
        let edge = smoothstep(CD_SPAN * 0.5, CD_SPAN * 0.38, abs(sx.x));
        if (edge <= 0.01) {
            return mesh_instance_none();
        }
        let dir = select(1.0, -1.0, strip == 1u);
        let ang = dir * tooth_spin / 16.0;
        let pos = vec3<f32>(sx.x, cd_strip_y(strip), 0.0);
        let m = plane * mesh_translate(pos) * mesh_rot_z(ang) * mesh_scale(vec3<f32>(CD_MOD));
        let col = cd_color(strip, 2u, sx.y, edge, t);
        return mesh_material(mesh_instance_mat(m, col), 0.28, 0.72, 0.52, col * 0.04);
    }

    if (draw == 2u) {
        // 24-tooth spur gears: 1 per unit (at +0 modules) x 6 units x 2 strips = 12.
        if (inst >= 12u) {
            return mesh_instance_none();
        }
        let strip = inst / 6u;
        let unit = inst % 6u;
        let sx = cd_strip_x(strip, unit, 0.0, t);
        let edge = smoothstep(CD_SPAN * 0.5, CD_SPAN * 0.38, abs(sx.x));
        if (edge <= 0.01) {
            return mesh_instance_none();
        }
        let dir = select(1.0, -1.0, strip == 1u);
        let ang = dir * tooth_spin / 24.0;
        let pos = vec3<f32>(sx.x, cd_strip_y(strip), 0.0);
        let m = plane * mesh_translate(pos) * mesh_rot_z(ang) * mesh_scale(vec3<f32>(CD_MOD));
        let col = cd_color(strip, 0u, sx.y, edge, t);
        return mesh_material(mesh_instance_mat(m, col), 0.28, 0.72, 0.52, col * 0.04);
    }

    // Axles: 4 per unit x 6 units x 2 strips = 48.
    if (inst >= 48u) {
        return mesh_instance_none();
    }
    let strip = inst / 24u;
    let rem = inst % 24u;
    let unit = rem / 4u;
    let slot = rem % 4u;
    var local_x = 0.0;
    var teeth = 24.0;
    if (slot == 1u) {
        local_x = 17.0 * CD_MOD;
        teeth = 10.0;
    } else if (slot == 2u) {
        local_x = 30.0 * CD_MOD;
        teeth = 16.0;
    } else if (slot == 3u) {
        local_x = 43.0 * CD_MOD;
        teeth = 10.0;
    }
    let sx = cd_strip_x(strip, unit, local_x, t);
    let edge = smoothstep(CD_SPAN * 0.5, CD_SPAN * 0.38, abs(sx.x));
    if (edge <= 0.01) {
        return mesh_instance_none();
    }
    let bore = max(teeth * 0.09, 0.7) * CD_MOD;
    let pos = vec3<f32>(sx.x, cd_strip_y(strip), 0.0);
    let m = plane * mesh_from_to(pos + vec3<f32>(0.0, 0.0, -0.26), pos + vec3<f32>(0.0, 0.0, 0.26), bore);
    return mesh_material(mesh_instance_mat(m, vec3<f32>(0.44, 0.47, 0.52) * edge), 0.25, 0.85, 0.45, vec3<f32>(0.0));
}
