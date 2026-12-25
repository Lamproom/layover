// Twisting Puzzle: a cube puzzle of 26 dark cubies tumbling slowly across
// the dark, scrambling itself one quarter turn at a time and then undoing
// every turn in reverse until it is whole again. After Rubik by Vadim
// Konovalov.
//
// Tier M: draw 0 is the 27 cubies (the hidden middle one skipped), draw 1
// the 54 stickers. Nothing is kept between frames: each cubie works out
// where the turns so far have carried it, so a run can start anywhere.

// Seconds per quarter turn, and how many turns scramble it before the
// same turns undo it.
const TURN: f32 = 1.4;
const TURNS: i32 = 9;
// Seconds it rests whole between scrambles.
const REST: f32 = 3.0;
// Cubie pitch and size, in world units.
const PITCH: f32 = 0.56;
const CUBIE: f32 = 0.535;
const CAM_DIST: f32 = 12.0;
const FOV_Y: f32 = 0.36;

fn cycle_len() -> f32 {
    return f32(2 * TURNS) * TURN + REST;
}

// Turn `k` of scramble `c`: axis 0..2 in x, layer -1..1 in y, direction
// in z. The second half undoes the first in reverse.
fn turn(c: f32, k: i32) -> vec3<f32> {
    let j = select(k, 2 * TURNS - 1 - k, k >= TURNS);
    let h = hash22(vec2<f32>(c * 7.13 + g.seed * 31.0, f32(j) * 3.7));
    let h2 = hash11(c * 1.37 + f32(j) * 5.11 + g.seed);
    let axis = floor(h.x * 2.999);
    let layer = floor(h.y * 2.999) - 1.0;
    var dir = select(-1.0, 1.0, h2 > 0.5);
    if (k >= TURNS) {
        dir = -dir;
    }
    return vec3<f32>(axis, layer, dir);
}

fn rot(axis: f32, a: f32) -> mat4x4<f32> {
    if (axis < 0.5) {
        return mesh_rot_x(a);
    }
    if (axis < 1.5) {
        return mesh_rot_y(a);
    }
    return mesh_rot_z(a);
}

fn axis_of(p: vec3<f32>, axis: f32) -> f32 {
    if (axis < 0.5) {
        return p.x;
    }
    if (axis < 1.5) {
        return p.y;
    }
    return p.z;
}

// Where the turns so far carry the cubie that starts at `home` (each part
// -1, 0 or 1): a rotation about the puzzle's middle.
fn carried(home: vec3<f32>, t: f32) -> mat4x4<f32> {
    let len = cycle_len();
    let c = floor(t / len);
    let into = t - c * len;
    var m = mat4x4<f32>(
        vec4<f32>(1.0, 0.0, 0.0, 0.0),
        vec4<f32>(0.0, 1.0, 0.0, 0.0),
        vec4<f32>(0.0, 0.0, 1.0, 0.0),
        vec4<f32>(0.0, 0.0, 0.0, 1.0),
    );
    for (var k = 0; k < 2 * TURNS; k = k + 1) {
        let start = f32(k) * TURN;
        if (into < start) {
            break;
        }
        let tr = turn(c, k);
        let at = (m * vec4<f32>(home, 1.0)).xyz;
        if (abs(round(axis_of(at, tr.x)) - tr.y) < 0.5) {
            // Eased over most of the turn, with a short pause after.
            let f = smoothstep(0.0, 0.8, (into - start) / TURN);
            m = rot(tr.x, tr.z * f * PI * 0.5) * m;
        }
    }
    return m;
}

// The whole puzzle's place and tumble: a slow walk across the canvas.
fn world(t: f32) -> mat4x4<f32> {
    let s = g.seed * TAU;
    let half_h = CAM_DIST * tan(FOV_Y * 0.5);
    let reach = max(half_h * aspect() - 1.4, 0.0);
    let x = reach * sin(t * 0.031 + s);
    let y = (half_h - 1.4) * sin(t * 0.047 + s * 1.7);
    let tumble = mesh_rot_y(t * 0.21 + s) * mesh_rot_x(0.55 + 0.35 * sin(t * 0.083)) * mesh_rot_z(0.2 * sin(t * 0.061));
    return mesh_translate(vec3<f32>(x, y, 0.0)) * tumble;
}

fn sticker_color(face: u32) -> vec3<f32> {
    switch (face) {
        case 0u: { return vec3<f32>(0.85, 0.16, 0.12); }
        case 1u: { return vec3<f32>(0.95, 0.5, 0.1); }
        case 2u: { return vec3<f32>(0.9, 0.9, 0.86); }
        case 3u: { return vec3<f32>(0.95, 0.82, 0.12); }
        case 4u: { return vec3<f32>(0.12, 0.55, 0.25); }
        default: { return vec3<f32>(0.12, 0.3, 0.8); }
    }
}

// Face `f`'s outward normal and the two directions across it.
fn face_axes(f: u32) -> array<vec3<f32>, 3> {
    let sgn = select(1.0, -1.0, (f & 1u) == 1u);
    let a = f / 2u;
    if (a == 0u) {
        return array<vec3<f32>, 3>(vec3<f32>(sgn, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0), vec3<f32>(0.0, 0.0, 1.0));
    }
    if (a == 1u) {
        return array<vec3<f32>, 3>(vec3<f32>(0.0, sgn, 0.0), vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 0.0, 1.0));
    }
    return array<vec3<f32>, 3>(vec3<f32>(0.0, 0.0, sgn), vec3<f32>(1.0, 0.0, 0.0), vec3<f32>(0.0, 1.0, 0.0));
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, CAM_DIST), vec3<f32>(0.0), FOV_Y, 6.0, 20.0);
    cam.ambient = vec3<f32>(0.06, 0.06, 0.07);
    let a = t * 0.11;
    cam.light_dir = normalize(vec3<f32>(0.7 * sin(a), 0.75, 0.7 * cos(a) + 0.4));
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let w = world(t);
    if (draw == 0u) {
        if (inst == 13u || inst >= 27u) {
            return mesh_instance_none();
        }
        let home = vec3<f32>(f32(inst % 3u), f32((inst / 3u) % 3u), f32(inst / 9u)) - 1.0;
        let model = w * carried(home, t) * mesh_translate(home * PITCH) * mesh_scale(vec3<f32>(CUBIE));
        return mesh_material(mesh_instance_mat(model, vec3<f32>(0.035, 0.035, 0.04)), 0.5, 0.0, 0.15, vec3<f32>(0.0));
    }
    if (inst >= 54u) {
        return mesh_instance_none();
    }
    let f = inst / 9u;
    let cell = inst % 9u;
    let ax = face_axes(f);
    let u = f32(cell % 3u) - 1.0;
    let v = f32(cell / 3u) - 1.0;
    let home = ax[0] + ax[1] * u + ax[2] * v;
    // A thin tile just proud of the cubie's face.
    let thin = vec3<f32>(1.0) - abs(ax[0]) * 0.97;
    let size = thin * (CUBIE * 0.84);
    let at = home * PITCH + ax[0] * (CUBIE * 0.5 + 0.004);
    let model = w * carried(home, t) * mesh_translate(at) * mesh_scale(size);
    return mesh_material(mesh_instance_mat(model, sticker_color(f) * 0.8), 0.35, 0.0, 0.1, vec3<f32>(0.0));
}
