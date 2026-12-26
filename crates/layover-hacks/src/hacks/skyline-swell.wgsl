// Skyline Swell: undulating ocean swells of dark architectural towers with
// glowing crowns scrolling smoothly beneath an orbiting camera in fog.
// After CityFlow by Jamie Zawinski.
//
// Tier M: draw 0 is 144 instanced cubes on a scrolling 16x9 modular grid.

const SS_COLS: u32 = 16u;
const SS_ROWS: u32 = 9u;
const SS_PITCH: f32 = 0.72;

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    let sway = sin(t * 0.14 + g.seed * TAU);
    let eye = vec3<f32>(sway * 1.4, 3.3 + 0.55 * cos(t * 0.11), 6.2);
    let look = vec3<f32>(sway * 0.4, 0.3, -1.8);
    var cam = mesh_camera_persp(eye, look, 0.54, 1.0, 24.0);
    cam.ambient = vec3<f32>(0.055, 0.068, 0.088);
    let a = t * 0.13 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.75 * sin(a), 0.8, 0.6 * cos(a) + 0.2));
    cam.fog_density = 0.009;
    return cam;
}

fn mesh_instance(_draw: u32, inst: u32, t: f32) -> MeshInstance {
    if (inst >= SS_COLS * SS_ROWS) {
        return mesh_instance_none();
    }
    let c = inst % SS_COLS;
    let r = inst / SS_COLS;
    let span_x = f32(SS_COLS) * SS_PITCH;
    let span_z = f32(SS_ROWS) * SS_PITCH;
    let speed = 0.58;
    let raw_z = f32(r) * SS_PITCH + t * speed + g.seed * span_z;
    let z = fract(raw_z / span_z) * span_z - span_z * 0.58;
    let tile_z = floor(raw_z / span_z);
    let raw_x = (f32(c) - f32(SS_COLS - 1u) * 0.5) * SS_PITCH + sin(t * 0.09) * 0.8;
    let x = fract((raw_x + span_x * 0.5) / span_x) * span_x - span_x * 0.5;
    let h_rnd = hash21(vec2<f32>(f32(c) * 1.7 + tile_z * 3.1, f32(r) * 2.3 + g.seed * 19.0));

    let swell = 0.5 + 0.5 * sin(x * 0.72 + t * 0.65) * cos(z * 0.62 - t * 0.48);
    let height = mix(0.28, 1.95, h_rnd * 0.55 + swell * 0.45);
    let fade_z = smoothstep(-span_z * 0.58, -span_z * 0.35, z) * smoothstep(span_z * 0.42, span_z * 0.2, z);
    let fade_x = smoothstep(span_x * 0.5, span_x * 0.34, abs(x));
    let env = fade_z * fade_x;
    if (env <= 0.01) {
        return mesh_instance_none();
    }

    let w = mix(0.32, 0.52, h_rnd) * SS_PITCH * 0.95;
    let m = mesh_translate(vec3<f32>(x, height * 0.5 - 0.6, z)) * mesh_scale(vec3<f32>(w, height, w));
    let hue = 0.52 + 0.18 * swell + h_rnd * 0.12 + t * 0.012;
    let col = (0.28 + 0.38 * swell) * (0.65 + 0.35 * cos(TAU * (hue + vec3<f32>(0.0, 0.33, 0.67))));
    let emis = col * (0.06 + 0.16 * smoothstep(0.60, 1.0, swell)) * env;
    return mesh_material(mesh_instance_mat(m, col * env), 0.38, 0.45, 0.58, emis);
}
