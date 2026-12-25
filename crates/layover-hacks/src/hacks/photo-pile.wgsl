// Photo Pile: prints of your pictures dropped one by one onto a dark
// table under a lamp that drifts across it, the newest on top, each a
// little askew in a white border. After Photopile by Jens Kilian.
//
// Tier I, six slots, filled one per hold: the pile builds up and the oldest
// print leaves as the next lands. Each print settles with a small drop and
// slides slowly while it is on the table.

const PRINTS: i32 = 6;
// A print's height, in canvas heights.
const SIZE: f32 = 0.46;
// The white border, in print heights.
const BORDER: f32 = 0.045;
// Radius of the lamp's pool of light, in canvas heights.
const POOL: f32 = 0.24;
const AMBIENT: f32 = 0.03;

// 0 to 1 and back on a period of 2, at an even pace, with the turns rounded off.
fn walk(x: f32) -> f32 {
    return acos(0.995 * cos(PI * x)) / PI;
}

// Where lamp `i` is at `t`: a constant-speed bouncing walk across the whole table.
fn lamp(i: f32, t: f32) -> vec2<f32> {
    let s = hash11(g.seed * 41.0 + i * 17.3);
    let m = 0.06;
    let span = vec2<f32>(max(aspect() - 2.0 * m, 0.1), 1.0 - 2.0 * m);
    let speed = vec2<f32>(0.163 + 0.029 * i, 0.119 - 0.017 * i);
    let at = vec2<f32>(walk(t * speed.x / span.x + s * 2.0), walk(t * speed.y / span.y + s * 4.7 + i));
    return vec2<f32>(m) + span * at;
}

fn print_size() -> f32 {
    return min(SIZE, aspect() * 0.48);
}

// Where print `k` lies at `t`, and its turn.
fn place(k: i32, t: f32) -> vec3<f32> {
    let s = hash22(vec2<f32>(f32(k) * 3.7, g.seed * 11.0));
    let sz = print_size();
    let margin = vec2<f32>(min(sz * 0.45, aspect() * 0.25), sz * 0.45);
    let span = vec2<f32>(max(aspect() - 2.0 * margin.x, 0.05), max(1.0 - 2.0 * margin.y, 0.05));
    let age = pic_age(k, t);
    // Lands from a little higher and bigger, then slides slowly.
    let slide = 0.012 * age * vec2<f32>(cos(s.x * TAU), sin(s.x * TAU));
    let at = margin + span * s + slide;
    let turn = (s.y - 0.5) * 0.7 + age * 0.006 * select(-1.0, 1.0, s.x > 0.5);
    return vec3<f32>(at, turn);
}

// Print `k` at canvas point `p`: its color and coverage.
fn print(k: i32, p: vec2<f32>, t: f32) -> vec4<f32> {
    if (!pic_has(k)) {
        return vec4<f32>(0.0);
    }
    let pl = place(k, t);
    let age = pic_age(k, t);
    let land = smoothstep(0.0, 1.2, age);
    let scale = print_size() * (1.25 - 0.25 * land);
    let q = rot2(-pl.z) * (p - pl.xy);
    let a = pic_aspect(k);
    let half_print = vec2<f32>(a * 0.5 + BORDER, 0.5 + BORDER) * scale;
    let outside = max(abs(q.x) - half_print.x, abs(q.y) - half_print.y);
    let px = 1.5 / g.target_size.y;
    let cover = (1.0 - smoothstep(-px, px, outside)) * land;
    let uv = vec2<f32>(q.x / (scale * a) + 0.5, q.y / scale + 0.5);
    let photo = pic(k, uv, scale);
    let inside = pic_inside(k, uv, 0.004);
    let paper = vec3<f32>(0.62, 0.6, 0.56);
    let col = mix(paper, photo, inside);
    return vec4<f32>(col, cover);
}

fn hack(p: vec2<f32>, t: f32) -> vec3<f32> {
    let newest = pic_newest();
    let pool = min(POOL, aspect() * 0.34);
    let lamps = clamp(round(aspect() / 1.8), 1.0, 2.0);
    var light = AMBIENT;
    for (var i = 0; i < 2; i = i + 1) {
        let fi = f32(i);
        if (fi >= lamps) {
            break;
        }
        let d = length(p - lamp(fi, t));
        light = light + 0.95 * exp(-(d * d) / (pool * pool));
    }
    light = min(light, 1.0);
    var col = vec3<f32>(0.012, 0.01, 0.009);
    // Oldest first, so the newest lands on top; each casts a soft shadow.
    for (var i = PRINTS - 1; i >= 0; i = i - 1) {
        let k = newest - i;
        if (k < 0) {
            continue;
        }
        let shadow = print(k, p + vec2<f32>(-0.008, 0.012), t).a;
        col = col * (1.0 - 0.6 * shadow);
        let pr = print(k, p, t);
        // The print about to leave fades out before it goes.
        let leaving = select(1.0, 1.0 - pic_crossfade(t), i == PRINTS - 1);
        col = mix(col, pr.rgb, pr.a * leaving);
    }
    return col * light;
}
