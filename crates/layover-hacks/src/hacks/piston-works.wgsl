// Piston Works: a cutaway four-cylinder reciprocating engine with crank-slider
// rods, counterweighted crank journals, reciprocating pistons and soft
// combustion pulses drifting and tumbling across the dark.
// After Engine by Ben Buxton, Ed Beroset and Jamie Zawinski.
//
// Tier M: draw 0 is 32 cylinders (pistons, connecting rods, crank journals,
// shaft and pins), draw 1 is 12 tori (piston rings and flywheels), draw 2 is
// 8 cubes (engine block rails and counterweights).

const PW_CAM_DIST: f32 = 11.2;
const PW_FOV_Y: f32 = 0.42;
const PW_CRANK_R: f32 = 0.40;
const PW_ROD_L: f32 = 1.05;

fn pw_walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

fn pw_scale() -> f32 {
    return min(1.0, aspect() * 0.78);
}

fn pw_drift(t: f32) -> vec3<f32> {
    let s = g.seed;
    let sc = pw_scale();
    let half_h = PW_CAM_DIST * tan(PW_FOV_Y * 0.5);
    let rx = max(half_h * aspect() - 1.55 * sc, 0.0);
    let ry = max(half_h - 1.25 * sc, 0.0);
    let wx = pw_walk(t * 0.064 / max(rx, 0.25) + s * 3.7) * 2.0 - 1.0;
    let wy = pw_walk(t * 0.048 / max(ry, 0.25) + s * 5.2) * 2.0 - 1.0;
    return vec3<f32>(rx * wx, ry * wy, 0.0);
}

fn pw_phase(cyl: u32) -> f32 {
    // Classic inline-4 firing order phase offsets: 0, PI, PI, 0.
    if (cyl == 1u || cyl == 2u) {
        return PI;
    }
    return 0.0;
}

fn pw_piston_y(theta: f32) -> f32 {
    let s = sin(theta);
    let c = cos(theta);
    return PW_CRANK_R * c + sqrt(max(PW_ROD_L * PW_ROD_L - PW_CRANK_R * PW_CRANK_R * s * s, 0.01));
}

fn hack(_p: vec2<f32>, _t: f32) -> vec3<f32> {
    return vec3<f32>(0.0);
}

fn mesh_camera(t: f32) -> MeshCamera {
    var cam = mesh_camera_persp(vec3<f32>(0.0, 0.0, PW_CAM_DIST), vec3<f32>(0.0), PW_FOV_Y, 2.0, 26.0);
    cam.ambient = vec3<f32>(0.08, 0.085, 0.10);
    let a = t * 0.13 + g.seed * TAU;
    cam.light_dir = normalize(vec3<f32>(0.75 * sin(a), 0.72, 0.7 * cos(a) + 0.4));
    cam.fill_col = vec3<f32>(0.34, 0.38, 0.46);
    cam.fog_density = 0.0;
    return cam;
}

fn mesh_instance(draw: u32, inst: u32, t: f32) -> MeshInstance {
    let sc = pw_scale();
    let s = g.seed * TAU;
    let world_m = mesh_translate(pw_drift(t))
        * mesh_rot_y(t * 0.21 + s)
        * mesh_rot_x(0.32 + 0.25 * sin(t * 0.09))
        * mesh_rot_z(0.18 * sin(t * 0.07))
        * mesh_translate(vec3<f32>(0.0, -0.58 * sc, 0.0))
        * mesh_scale(vec3<f32>(sc));
    let rpm = t * 2.1 + s;
    let steel = vec3<f32>(0.62, 0.66, 0.72);
    let brass = vec3<f32>(0.82, 0.64, 0.36);
    let dark_iron = vec3<f32>(0.34, 0.37, 0.42);

    if (draw == 0u) {
        if (inst >= 32u) {
            return mesh_instance_none();
        }
        if (inst < 4u) {
            // Pistons
            let x = (f32(inst) - 1.5) * 0.78;
            let th = rpm + pw_phase(inst);
            let py = pw_piston_y(th);
            let fire = pow(max(cos(th * 0.5), 0.0), 8.0) * 0.25;
            let m = world_m * mesh_translate(vec3<f32>(x, py, 0.0)) * mesh_scale(vec3<f32>(0.52, 0.36, 0.52));
            return mesh_material(mesh_instance_mat(m, steel), 0.28, 0.75, 0.5, vec3<f32>(1.0, 0.45, 0.14) * fire);
        }
        if (inst < 8u) {
            // Connecting rods
            let c = inst - 4u;
            let x = (f32(c) - 1.5) * 0.78;
            let th = rpm + pw_phase(c);
            let pin = vec3<f32>(x, pw_piston_y(th) - 0.1, 0.0);
            let crank = vec3<f32>(x, PW_CRANK_R * cos(th), PW_CRANK_R * sin(th));
            return mesh_material(mesh_instance_mat(world_m * mesh_from_to(crank, pin, 0.065), brass), 0.26, 0.8, 0.5, vec3<f32>(0.0));
        }
        if (inst < 12u) {
            // Crank pins
            let c = inst - 8u;
            let x = (f32(c) - 1.5) * 0.78;
            let th = rpm + pw_phase(c);
            let cy = PW_CRANK_R * cos(th);
            let cz = PW_CRANK_R * sin(th);
            let m = world_m * mesh_from_to(vec3<f32>(x - 0.18, cy, cz), vec3<f32>(x + 0.18, cy, cz), 0.085);
            return mesh_material(mesh_instance_mat(m, steel), 0.22, 0.85, 0.5, vec3<f32>(0.0));
        }
        if (inst < 16u) {
            // Wrist pins
            let c = inst - 12u;
            let x = (f32(c) - 1.5) * 0.78;
            let py = pw_piston_y(rpm + pw_phase(c)) - 0.1;
            let m = world_m * mesh_from_to(vec3<f32>(x - 0.24, py, 0.0), vec3<f32>(x + 0.24, py, 0.0), 0.055);
            return mesh_material(mesh_instance_mat(m, steel), 0.22, 0.85, 0.45, vec3<f32>(0.0));
        }
        if (inst < 24u) {
            // Crank webs linking main shaft to crank pin
            let k = inst - 16u;
            let c = k / 2u;
            let side = select(-0.16, 0.16, (k & 1u) != 0u);
            let x = (f32(c) - 1.5) * 0.78 + side;
            let th = rpm + pw_phase(c);
            let a = vec3<f32>(x, 0.0, 0.0);
            let b = vec3<f32>(x, PW_CRANK_R * cos(th), PW_CRANK_R * sin(th));
            return mesh_material(mesh_instance_mat(world_m * mesh_from_to(a, b, 0.09), dark_iron), 0.35, 0.7, 0.4, vec3<f32>(0.0));
        }
        if (inst == 24u) {
            // Main crankshaft axis
            let m = world_m * mesh_from_to(vec3<f32>(-1.75, 0.0, 0.0), vec3<f32>(1.75, 0.0, 0.0), 0.095);
            return mesh_material(mesh_instance_mat(m, steel), 0.22, 0.85, 0.5, vec3<f32>(0.0));
        }
        if (inst < 29u) {
            // Pushrods/valves moving gently above each piston
            let c = inst - 25u;
            let x = (f32(c) - 1.5) * 0.78;
            let lift = 0.08 * max(sin((rpm + pw_phase(c)) * 0.5), 0.0);
            let a = vec3<f32>(x, 1.55 - lift, 0.14);
            let b = vec3<f32>(x, 2.02 - lift, 0.14);
            return mesh_material(mesh_instance_mat(world_m * mesh_from_to(a, b, 0.035), brass), 0.26, 0.8, 0.45, vec3<f32>(0.0));
        }
        if (inst == 29u) {
            // Overhead camshaft
            let m = world_m * mesh_from_to(vec3<f32>(-1.6, 2.05, 0.0), vec3<f32>(1.6, 2.05, 0.0), 0.075);
            return mesh_material(mesh_instance_mat(m, steel), 0.25, 0.85, 0.5, vec3<f32>(0.0));
        }
        // Twin flywheel hubs
        let side_x = select(-1.68, 1.68, inst == 30u);
        let m = world_m * mesh_from_to(vec3<f32>(side_x - 0.06, 0.0, 0.0), vec3<f32>(side_x + 0.06, 0.0, 0.0), 0.28);
        return mesh_material(mesh_instance_mat(m, dark_iron), 0.35, 0.75, 0.45, vec3<f32>(0.0));
    }

    if (draw == 1u) {
        if (inst >= 12u) {
            return mesh_instance_none();
        }
        if (inst < 8u) {
            // Twin compression rings around each piston
            let c = inst / 2u;
            let ring_y = select(0.06, 0.12, (inst & 1u) != 0u);
            let x = (f32(c) - 1.5) * 0.78;
            let py = pw_piston_y(rpm + pw_phase(c)) + ring_y;
            let m = world_m * mesh_trs(vec3<f32>(x, py, 0.0), vec3<f32>(PI * 0.5, 0.0, 0.0), vec3<f32>(0.76, 0.76, 0.14));
            return mesh_material(mesh_instance_mat(m, brass), 0.22, 0.85, 0.5, vec3<f32>(0.0));
        }
        if (inst < 10u) {
            // Flywheel rims spinning on the crankshaft X axis
            let x = select(-1.68, 1.68, inst == 8u);
            let m = world_m
                * mesh_translate(vec3<f32>(x, 0.0, 0.0))
                * mesh_rot_y(PI * 0.5)
                * mesh_rot_z(rpm)
                * mesh_scale(vec3<f32>(1.55, 1.55, 0.65));
            return mesh_material(mesh_instance_mat(m, vec3<f32>(0.34, 0.37, 0.42)), 0.3, 0.8, 0.5, vec3<f32>(0.0));
        }
        // Camshaft pulleys spinning on the camshaft X axis
        let x = select(-1.58, 1.58, inst == 10u);
        let m = world_m
            * mesh_translate(vec3<f32>(x, 2.05, 0.0))
            * mesh_rot_y(PI * 0.5)
            * mesh_rot_z(rpm * 0.5)
            * mesh_scale(vec3<f32>(0.78, 0.78, 0.38));
        return mesh_material(mesh_instance_mat(m, brass), 0.28, 0.8, 0.5, vec3<f32>(0.0));
    }

    if (inst >= 8u) {
        return mesh_instance_none();
    }
    if (inst < 2u) {
        // Cutaway engine block rails
        let z = select(-0.42, 0.42, inst == 0u);
        let m = world_m * mesh_translate(vec3<f32>(0.0, 1.05, z)) * mesh_scale(vec3<f32>(3.15, 0.12, 0.1));
        return mesh_material(mesh_instance_mat(m, dark_iron), 0.42, 0.6, 0.4, vec3<f32>(0.0));
    }
    if (inst < 4u) {
        // Head deck bars
        let z = select(-0.4, 0.4, inst == 2u);
        let m = world_m * mesh_translate(vec3<f32>(0.0, 1.68, z)) * mesh_scale(vec3<f32>(3.1, 0.12, 0.1));
        return mesh_material(mesh_instance_mat(m, dark_iron), 0.42, 0.6, 0.4, vec3<f32>(0.0));
    }
    // Crankshaft counterweights
    let c = inst - 4u;
    let x = (f32(c) - 1.5) * 0.78;
    let th = rpm + pw_phase(c) + PI;
    let m = world_m * mesh_translate(vec3<f32>(x, 0.22 * cos(th), 0.22 * sin(th)))
        * mesh_rot_x(th)
        * mesh_scale(vec3<f32>(0.18, 0.34, 0.32));
    return mesh_material(mesh_instance_mat(m, vec3<f32>(0.28, 0.31, 0.36)), 0.38, 0.72, 0.45, vec3<f32>(0.0));
}
